//! Rewrites a scalar literal a test passes to a `string` or `int` parameter
//! into a literal of that type, so the test holds under strict types.
//!
//! The callee must be declared in the same file - or, for a `new Foo(...)` and
//! a `$foo = new Foo()` variable, in a collected class - and be the exact
//! method that runs: a `new Foo(...)` constructor, a method of a
//! `$foo = new Foo()` variable, or a private or final-class method called on
//! `$this`, `self::` or `static::`. Only literals whose coerced value is the
//! rewritten one are touched, so weak-mode behaviour stays the same.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Argument, ExprNew, IntoNode, Node, ScalarLnumber, ScalarString, StmtClass, StmtClassMethod};
use php_parser::token::TokenId;
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::{self, Collector};
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg;
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodeutil::{
    has_modifier, has_modifier_in, identifier_name, move_leading_trivia, text,
};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, token_text};
use rustor_base::rule::internal::phpunit::TestClasses;
use rustor_base::rule::internal::tokens;

const BEHAT_CONTEXT: &str = "Behat\\Behat\\Context\\Context";

/// Replaces `$setter->setPhone(12345)` with `$setter->setPhone('12345')` when
/// the called method declares `string $phone`, and `'5'` with `5` for an `int`
/// parameter, inside a test case or a Behat context.
#[derive(Default)]
pub struct ScalarArgumentToExpectedParamType {
    signatures: Option<Arc<Collector>>,
    class_registry: Option<Arc<Registry>>,
}

impl ScalarArgumentToExpectedParamType {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads the collected classes, so a callee declared in another file is
    /// typed too.
    pub fn with_collector(signatures: Arc<Collector>) -> Self {
        ScalarArgumentToExpectedParamType {
            signatures: Some(signatures),
            class_registry: None,
        }
    }

    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

/// What a call binds an argument to: its `$name`, its `string` or `int` type
/// (empty for any other), and whether it takes no plain value.
struct Parameter {
    name: String,
    type_name: String,
    skipped: bool,
}

/// A literal to put in place of an argument's expression.
enum Replacement {
    String(String),
    Integer(String),
}

impl Rule for ScalarArgumentToExpectedParamType {
    fn name(&self) -> &'static str {
        "scalar-argument-to-expected-param-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let replacements = self.replacements(root, &test_classes);
        if replacements.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::Argument(argument) = node else {
                return true;
            };
            let Some(replacement) = replacements.get(&(&**argument as *const Argument<'_> as usize)) else {
                return true;
            };
            let Some(old) = argument.expr.take() else {
                return true;
            };
            let mut new = match replacement {
                Replacement::String(text) => {
                    let token = tokens::token(arena, TokenId::T_CONSTANT_ENCAPSED_STRING, &format!("'{text}'"));
                    ScalarString {
                        string_tkn: Some(token),
                        value: token.value,
                        ..Default::default()
                    }
                    .node(arena)
                }
                Replacement::Integer(text) => {
                    let token = tokens::token(arena, TokenId::T_LNUMBER, text);
                    ScalarLnumber {
                        number_tkn: Some(token),
                        value: token.value,
                        ..Default::default()
                    }
                    .node(arena)
                }
            };
            move_leading_trivia(arena, &old, &mut new);
            argument.expr = Some(new);
            changed = true;
            true
        });
        changed
    }
}

impl ScalarArgumentToExpectedParamType {
    /// The literal each converted argument takes, by the argument's address.
    fn replacements(&self, root: &Node<'_>, test_classes: &TestClasses) -> HashMap<usize, Replacement> {
        let mut classes: HashMap<String, &StmtClass<'_>> = HashMap::new();
        let mut caller_classes = Vec::new();
        inspect(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if let Some(name) = attributes_resolved_name(&class.attributes) {
                classes.insert(name.to_lowercase(), class);
            }
            if test_classes.is_test_case(class) || implements(class, BEHAT_CONTEXT) {
                caller_classes.push((&**class, node));
            }
            true
        });

        let mut replacements = HashMap::new();
        for (class, class_node) in caller_classes {
            let mut functions: Vec<&Node<'_>> = Vec::new();
            inspect(class_node, &mut |node| {
                match node {
                    Node::StmtClass(nested) => return std::ptr::eq(&**nested, class),
                    Node::StmtClassMethod(_) | Node::ExprClosure(_) | Node::ExprArrowFunction(_) => {
                        functions.push(node)
                    }
                    Node::ExprNew(new) => {
                        let class_name = class_name_of(new);
                        let arguments = new.args.as_deref().unwrap_or_default();
                        if let Some(target) = classes.get(&class_name.to_lowercase()) {
                            if let Some(method) = find_method(target, "__construct") {
                                convert_arguments(arguments, &ast_parameters(method), &mut replacements);
                            }
                        } else if let Some(parameters) = self.scanned_parameters(class_name, "__construct") {
                            convert_arguments(arguments, &parameters, &mut replacements);
                        }
                    }
                    Node::ExprMethodCall(call) => {
                        let arguments = call.args.as_deref().unwrap_or_default();
                        let Some(Node::Identifier(name)) = &call.method else {
                            return true;
                        };
                        if callarg::is_first_class_callable(arguments) {
                            return true;
                        }
                        let function = innermost_function(&functions, node);
                        if let Some(parameters) =
                            self.method_on_variable(call.var.as_ref(), text(name.value), class, &classes, function)
                        {
                            convert_arguments(arguments, &parameters, &mut replacements);
                        }
                    }
                    Node::ExprStaticCall(call) => {
                        let arguments = call.args.as_deref().unwrap_or_default();
                        let Some(Node::Identifier(name)) = &call.call else {
                            return true;
                        };
                        if callarg::is_first_class_callable(arguments) {
                            return true;
                        }
                        let Some(reference) = self_reference(call.class.as_ref()) else {
                            return true;
                        };
                        if let Some(method) = find_method(class, text(name.value))
                            && is_exact(class, method, &reference)
                        {
                            convert_arguments(arguments, &ast_parameters(method), &mut replacements);
                        }
                    }
                    _ => {}
                }
                true
            });
        }
        replacements
    }

    /// The parameters of the method an instance of a collected class runs.
    fn scanned_parameters(&self, class_name: &str, method_name: &str) -> Option<Vec<Parameter>> {
        let signatures = self.signatures.as_ref()?;
        if !signatures.is_class(class_name) {
            return None;
        }
        signatures
            .declared_method(class_name, method_name)
            .map(signature_parameters)
    }

    /// Resolves `$this->name()` to a method of the caller class that cannot be
    /// overridden, and `$foo->name()` to a method declared on the class `$foo`
    /// was instantiated from.
    fn method_on_variable(
        &self,
        receiver: Option<&Node<'_>>,
        name: &str,
        caller: &StmtClass<'_>,
        classes: &HashMap<String, &StmtClass<'_>>,
        function: Option<&Node<'_>>,
    ) -> Option<Vec<Parameter>> {
        let receiver = receiver?;
        let variable = variable_name(receiver)?;
        if variable == "$this" {
            let method = find_method(caller, name)?;
            if !is_final(caller) && !has_modifier(method, "private") {
                return None;
            }
            return Some(ast_parameters(method));
        }
        let instantiation = single_instantiation(function?, variable, receiver)?;
        let class_name = class_name_of(instantiation);
        match classes.get(&class_name.to_lowercase()) {
            Some(target) => find_method(target, name).map(ast_parameters),
            None => self.scanned_parameters(class_name, name),
        }
    }
}

fn class_name_of<'a>(new: &ExprNew<'a>) -> &'a str {
    let name = new.class.as_ref().and_then(resolved_name).unwrap_or_default();
    name.strip_prefix('\\').unwrap_or(name)
}

fn ast_parameters(method: &StmtClassMethod<'_>) -> Vec<Parameter> {
    method
        .params
        .iter()
        .flatten()
        .map(|declared| match declared {
            Node::Parameter(declared) => Parameter {
                name: declared
                    .var
                    .as_ref()
                    .and_then(variable_name)
                    .unwrap_or_default()
                    .to_string(),
                type_name: parameter_type(declared.r#type.as_ref()),
                skipped: declared.variadic_tkn.is_some() || declared.ampersand_tkn.is_some(),
            },
            _ => Parameter {
                name: String::new(),
                type_name: String::new(),
                skipped: true,
            },
        })
        .collect()
}

fn signature_parameters(method: &classsignature::Method) -> Vec<Parameter> {
    method
        .params
        .iter()
        .map(|declared| {
            let type_name = declared.r#type.text.strip_prefix('?').unwrap_or(&declared.r#type.text);
            Parameter {
                name: format!("${}", declared.name),
                type_name: if type_name == "string" || type_name == "int" {
                    type_name.to_string()
                } else {
                    String::new()
                },
                skipped: declared.variadic || declared.by_reference,
            }
        })
        .collect()
}

/// The one `$variable = new Foo()` that defines a variable before use: no
/// parameter, other write or reference may define it.
fn single_instantiation<'t, 'a>(function: &'t Node<'a>, variable: &str, usage: &Node<'_>) -> Option<&'t ExprNew<'a>> {
    if has_parameter(function, variable) {
        return None;
    }
    let body: &[Node<'_>] = match function {
        Node::StmtClassMethod(method) => method.stmt.as_slice(),
        Node::ExprClosure(closure) => closure.stmts.as_deref().unwrap_or_default(),
        _ => &[],
    };
    let mut instantiation = None;
    let mut writes = 0;
    for statement in body {
        inspect(statement, &mut |node| {
            match node {
                Node::ExprClosure(closure) => {
                    for closure_use in closure.uses.iter().flatten() {
                        if let Node::ExprClosureUse(closure_use) = closure_use
                            && closure_use.ampersand_tkn.is_some()
                            && closure_use.var.as_ref().and_then(variable_name) == Some(variable)
                        {
                            writes += 2;
                        }
                    }
                    return false;
                }
                Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => return false,
                Node::StmtForeach(_) | Node::StmtGlobal(_) | Node::StmtStatic(_) => {
                    if token_text(node).contains(variable) {
                        writes += 2;
                    }
                }
                Node::ExprAssign(assign) => {
                    if let Some(target @ (Node::ExprList(_) | Node::ExprArray(_))) = &assign.var
                        && token_text(target).contains(variable)
                    {
                        writes += 2;
                    }
                    if assign.var.as_ref().and_then(variable_name) == Some(variable) {
                        writes += 1;
                        instantiation = match &assign.expr {
                            Some(Node::ExprNew(new)) => Some(&**new),
                            _ => None,
                        };
                        let written_before = match (assign.position, usage.position()) {
                            (Some(assigned), Some(used)) => assigned.end_pos <= used.start_pos,
                            _ => false,
                        };
                        if !written_before {
                            writes += 1;
                        }
                    }
                }
                Node::ExprAssignReference(assign) if assign.var.as_ref().and_then(variable_name) == Some(variable) => {
                    writes += 2;
                }
                _ => {}
            }
            true
        });
    }
    if writes == 1 { instantiation } else { None }
}

/// Collects the literal each scalar argument binds to a `string` or `int`
/// parameter as.
fn convert_arguments(arguments: &[Node<'_>], parameters: &[Parameter], replacements: &mut HashMap<usize, Replacement>) {
    for (position, argument) in arguments.iter().enumerate() {
        let Node::Argument(argument) = argument else {
            return;
        };
        if argument.variadic_tkn.is_some() || argument.ampersand_tkn.is_some() {
            return;
        }
        let Some(bound) = bound_parameter(parameters, position, argument) else {
            continue;
        };
        let Some(expr) = &argument.expr else {
            continue;
        };
        let replacement = match bound.type_name.as_str() {
            "string" => string_literal(expr).map(Replacement::String),
            "int" => integer_literal(expr).map(Replacement::Integer),
            _ => None,
        };
        if let Some(replacement) = replacement {
            replacements.insert(&**argument as *const Argument<'_> as usize, replacement);
        }
    }
}

/// The non-variadic parameter an argument binds to, by name for a named
/// argument and by position otherwise.
fn bound_parameter<'p>(parameters: &'p [Parameter], position: usize, argument: &Argument<'_>) -> Option<&'p Parameter> {
    if let Some(name) = &argument.name {
        let Node::Identifier(name) = name else {
            return None;
        };
        let name = format!("${}", text(name.value));
        return parameters
            .iter()
            .find(|declared| declared.name == name && !declared.skipped);
    }
    parameters.get(position).filter(|declared| !declared.skipped)
}

/// `string` or `int` for a parameter declared as that type, nullable or not,
/// and empty for anything else.
fn parameter_type(type_node: Option<&Node<'_>>) -> String {
    let type_node = match type_node {
        Some(Node::Nullable(nullable)) => nullable.expr.as_ref(),
        other => other,
    };
    let name = match type_node {
        Some(Node::Identifier(identifier)) => text(identifier.value),
        Some(name @ Node::Name(_)) => match funccall::single_name_part(Some(name)) {
            Some(part) => text(part.value),
            None => return String::new(),
        },
        _ => return String::new(),
    };
    name.to_lowercase()
}

/// The string PHP coerces an int or float literal to, when that string is the
/// literal as written.
fn string_literal(expr: &Node<'_>) -> Option<String> {
    match expr {
        Node::ScalarLnumber(number) => {
            let value = text(number.value);
            is_canonical_integer(value).then(|| value.to_string())
        }
        Node::ScalarDnumber(number) => {
            let value = text(number.value);
            if !is_plain_float(value) || value.len() > 16 {
                return None;
            }
            let parsed: f64 = value.parse().ok()?;
            (parsed.to_string() == value).then(|| value.to_string())
        }
        _ => None,
    }
}

/// The integer a string holding a canonical integer spells.
fn integer_literal(expr: &Node<'_>) -> Option<String> {
    let value = funccall::plain_string(expr)?;
    is_canonical_integer(value).then(|| value.to_string())
}

/// `^(0|[1-9][0-9]{0,17})$`
fn is_canonical_integer(value: &str) -> bool {
    value == "0"
        || (value.len() <= 18
            && value.starts_with(|digit: char| ('1'..='9').contains(&digit))
            && value.bytes().all(|byte| byte.is_ascii_digit()))
}

/// `^(0|[1-9][0-9]*)\.[0-9]+$`
fn is_plain_float(value: &str) -> bool {
    let Some((whole, fraction)) = value.split_once('.') else {
        return false;
    };
    let whole_ok = whole == "0"
        || (whole.starts_with(|digit: char| ('1'..='9').contains(&digit))
            && whole.bytes().all(|byte| byte.is_ascii_digit()));
    whole_ok && !fraction.is_empty() && fraction.bytes().all(|byte| byte.is_ascii_digit())
}

fn implements(class: &StmtClass<'_>, interface_name: &str) -> bool {
    class.implements.iter().flatten().any(|implemented| {
        let name = resolved_name(implemented).unwrap_or_default();
        name.strip_prefix('\\')
            .unwrap_or(name)
            .eq_ignore_ascii_case(interface_name)
    })
}

fn find_method<'t, 'a>(class: &'t StmtClass<'a>, name: &str) -> Option<&'t StmtClassMethod<'a>> {
    class.stmts.iter().flatten().find_map(|statement| match statement {
        Node::StmtClassMethod(method)
            if matches!(&method.name, Some(Node::Identifier(method_name))
                if text(method_name.value).eq_ignore_ascii_case(name)) =>
        {
            Some(&**method)
        }
        _ => None,
    })
}

/// Whether a static call on the caller class runs exactly the method declared
/// there: `self::` always does, `static::` only when nothing can override it.
fn is_exact(class: &StmtClass<'_>, method: &StmtClassMethod<'_>, reference: &str) -> bool {
    reference.eq_ignore_ascii_case("self") || is_final(class) || has_modifier(method, "private")
}

/// `self` or `static` written as a name.
fn self_reference<'a>(reference: Option<&Node<'a>>) -> Option<String> {
    let Some(name @ Node::Name(_)) = reference else {
        return None;
    };
    let part = text(funccall::single_name_part(Some(name))?.value);
    (part.eq_ignore_ascii_case("self") || part.eq_ignore_ascii_case("static")).then(|| part.to_string())
}

fn is_final(class: &StmtClass<'_>) -> bool {
    has_modifier_in(class.modifiers.as_deref(), "final")
}

fn variable_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    match node {
        Node::ExprVariable(variable) => match &variable.name {
            Some(Node::Identifier(_)) => identifier_name(variable.name.as_ref()),
            _ => None,
        },
        _ => None,
    }
}

/// The last collected function-like containing node - the walk visits outer
/// functions first.
fn innermost_function<'t, 'a>(functions: &[&'t Node<'a>], node: &Node<'_>) -> Option<&'t Node<'a>> {
    let node_position = node.position()?;
    functions.iter().rev().copied().find(|function| {
        function.position().is_some_and(|position| {
            position.start_pos <= node_position.start_pos && node_position.end_pos <= position.end_pos
        })
    })
}

fn has_parameter(function: &Node<'_>, name: &str) -> bool {
    let parameters = match function {
        Node::StmtClassMethod(method) => &method.params,
        Node::ExprClosure(closure) => {
            let used = closure.uses.iter().flatten().any(|closure_use| {
                matches!(closure_use, Node::ExprClosureUse(closure_use)
                    if closure_use.var.as_ref().and_then(variable_name) == Some(name))
            });
            if used {
                return true;
            }
            &closure.params
        }
        // an arrow function reads the parent scope, where the definition is unseen
        Node::ExprArrowFunction(_) => return true,
        _ => return false,
    };
    parameters.iter().flatten().any(|parameter| {
        matches!(parameter, Node::Parameter(parameter) if parameter.var.as_ref().and_then(variable_name) == Some(name))
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::visitor::nsresolver::resolve_names;
    use php_parser::{Config, parse};

    use super::ScalarArgumentToExpectedParamType;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::assert_rule;

    #[test]
    fn converts_arguments_of_a_local_private_method_in_a_behat_context() {
        assert_rule(
            &ScalarArgumentToExpectedParamType::new(),
            "<?php\nnamespace App;\n\nuse Behat\\Behat\\Context\\Context;\n\nfinal class LocalCall implements Context\n{\n    public function test()\n    {\n        $result = $this->sumUp('1', '2');\n    }\n\n    private function sumUp(int $a, int $b): int\n    {\n        return $a + $b;\n    }\n}",
            "<?php\nnamespace App;\n\nuse Behat\\Behat\\Context\\Context;\n\nfinal class LocalCall implements Context\n{\n    public function test()\n    {\n        $result = $this->sumUp(1, 2);\n    }\n\n    private function sumUp(int $a, int $b): int\n    {\n        return $a + $b;\n    }\n}",
        );
    }

    #[test]
    fn converts_arguments_of_a_class_instantiated_in_the_test() {
        assert_rule(
            &ScalarArgumentToExpectedParamType::new(),
            "<?php\nnamespace App;\n\nuse PHPUnit\\Framework\\TestCase;\n\nfinal class SimpleMethodCall extends TestCase\n{\n    public function test()\n    {\n        $setter = new NullableSetter(123.456, 123);\n        $setter->setValue(123456, '123456');\n        $setter->setValue(number: '7', letter: 8);\n    }\n}\n\nfinal class NullableSetter\n{\n    public function __construct(string $price, ?string $count)\n    {\n    }\n\n    public function setValue(?string $letter, ?int $number = null)\n    {\n    }\n}",
            "<?php\nnamespace App;\n\nuse PHPUnit\\Framework\\TestCase;\n\nfinal class SimpleMethodCall extends TestCase\n{\n    public function test()\n    {\n        $setter = new NullableSetter('123.456', '123');\n        $setter->setValue('123456', 123456);\n        $setter->setValue(number: 7, letter: '8');\n    }\n}\n\nfinal class NullableSetter\n{\n    public function __construct(string $price, ?string $count)\n    {\n    }\n\n    public function setValue(?string $letter, ?int $number = null)\n    {\n    }\n}",
        );
    }

    #[test]
    fn skips() {
        let sources = [
            "<?php\nfinal class SkipNamed extends TestCase\n{\n    public function testResizeHeight(): void\n    {\n        $this->createImage(width: 20, height: 40);\n        self::assertJsonResponse(contentType: 'text/html');\n        $this->union(1);\n        $this->createImage(width: 'letter');\n    }\n\n    public function createImage(string $content = 'content', int $width = 30, int $height = 50): void\n    {\n    }\n\n    protected static function assertJsonResponse(int $statusCode = 200, string $contentType = 'application/json'): void\n    {\n    }\n\n    private function union(int|string $value): void\n    {\n    }\n}",
            "<?php\nclass SkipOverridable extends TestCase\n{\n    public function test(): void\n    {\n        $this->setPhone(123);\n        $setter = new Setter();\n        $setter = $this->other();\n        $setter->setPhone(123);\n    }\n\n    public function setPhone(string $phone): void\n    {\n    }\n}\n\nfinal class Setter\n{\n    public function setPhone(string $phone): void\n    {\n    }\n}",
            "<?php\nfinal class Service\n{\n    public function run(): void\n    {\n        $this->setPhone(123);\n    }\n\n    private function setPhone(string $phone): void\n    {\n    }\n}",
        ];
        for source in sources {
            assert_rule(&ScalarArgumentToExpectedParamType::new(), source, source);
        }
    }

    #[test]
    fn converts_arguments_of_a_scanned_class() {
        let scanned = "<?php\nnamespace Source;\n\nfinal class Setter\n{\n    public function __construct(?string $letter, ?int $number = null)\n    {\n    }\n\n    public function setItems(string $one, int $two, $three, int|string $four)\n    {\n    }\n}";
        let mut signatures = Collector::new();
        let arena = Arena::new();
        let config = Config {
            version: Some(Version::new(8, 3)),
        };
        let mut scanned_root = parse(&arena, scanned.as_bytes(), config)
            .expect("supported version")
            .root
            .expect("root node");
        resolve_names(&arena, &mut scanned_root);
        signatures.collect(&scanned_root);

        assert_rule(
            &ScalarArgumentToExpectedParamType::with_collector(Arc::new(signatures)),
            "<?php\nnamespace App;\n\nuse PHPUnit\\Framework\\TestCase;\nuse Source\\Setter;\n\nfinal class ScannedTest extends TestCase\n{\n    public function test()\n    {\n        $setter = new Setter(123, '456');\n        $setter->setItems(1, '2', 3, 4);\n    }\n}",
            "<?php\nnamespace App;\n\nuse PHPUnit\\Framework\\TestCase;\nuse Source\\Setter;\n\nfinal class ScannedTest extends TestCase\n{\n    public function test()\n    {\n        $setter = new Setter('123', 456);\n        $setter->setItems('1', 2, 3, 4);\n    }\n}",
        );
    }
}
