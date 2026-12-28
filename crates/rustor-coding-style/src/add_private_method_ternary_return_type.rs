//! Adds a scalar or array return type to a private method whose single return
//! is a ternary with both branches of the same type: literals, casts, string
//! concatenation, native function calls of one return type or nested ternaries,
//! as in `return $flag ? 100 : 500;`. A branch may also read a `self::` constant
//! the enclosing class declares with a literal value. Several returns, each a
//! full ternary, take the one type they share. Requires PHP 7.0+.
//!
//! From PHP 7.1 a short ternary falling back to null, `return $value ?: null;`,
//! is typed too when $value is a call to a method of the enclosing class -
//! directly or through a variable assigned just before the return - declared to
//! return one type besides false and null: `Foo|false` makes `?Foo`.
//!
//! [`AddPrivateMethodTernaryReturnType::public_protected`] types public and
//! protected methods no override or unknown ancestor blocks, and
//! [`AddPrivateMethodTernaryReturnType::function`] types functions.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{ExprClassConstFetch, ExprTernary, Node, StmtClass, StmtClassMethod, StmtReturn};
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope;
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::infer;
use rustor_base::rule::internal::methodreturn::{
    add_types, always_returns, collect_returns, contains_yield, file_registry, public_protected_gate, type_identifier,
    type_text, write_count_in,
};
use rustor_base::rule::internal::nativefunction;
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name, is_boolean_constant, node_id, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::returnscope::variable_name;

#[derive(Default, Clone, Copy, PartialEq)]
enum Mode {
    #[default]
    Private,
    PublicProtected,
    Function,
}

/// Types methods, or functions, returning a ternary of one type.
#[derive(Default)]
pub struct AddPrivateMethodTernaryReturnType {
    php_version: Option<Version>,
    mode: Mode,
    class_registry: Option<Arc<Registry>>,
    signatures: Option<Arc<Collector>>,
}

impl AddPrivateMethodTernaryReturnType {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Option<Version>) -> Self {
        AddPrivateMethodTernaryReturnType {
            php_version,
            ..Self::default()
        }
    }

    /// Types public and protected methods, resolving the hierarchy against the
    /// registry so a parent declared in another file is read.
    /// Without a registry only same-file classes are visible.
    pub fn public_protected(php_version: Option<Version>, class_registry: Option<Arc<Registry>>) -> Self {
        AddPrivateMethodTernaryReturnType {
            php_version,
            mode: Mode::PublicProtected,
            class_registry,
            ..Self::default()
        }
    }

    /// Types functions instead of methods.
    pub fn function(php_version: Option<Version>) -> Self {
        AddPrivateMethodTernaryReturnType {
            php_version,
            mode: Mode::Function,
            ..Self::default()
        }
    }

    /// Also types the calls the project's signatures declare, and keeps the
    /// arguments of such calls from looking passed by reference.
    pub fn with_signatures(mut self, signatures: Arc<Collector>) -> Self {
        self.signatures = Some(signatures);
        self
    }

    fn below(&self, major: u64, minor: u64) -> bool {
        self.php_version
            .is_some_and(|version| version.less(&Version::new(major, minor)))
    }

    /// The type of a body whose returns are ternaries, its class names fully
    /// qualified.
    fn resolve<'t, 'a>(
        &self,
        returns: &[&'t StmtReturn<'a>],
        body: Body<'t, 'a>,
        class: Option<&ClassInfo>,
        imports: &Imports,
        inferred: &dyn Fn() -> std::rc::Rc<HashMap<usize, infer::Members>>,
    ) -> Option<String> {
        if body.contains_yield() {
            return None;
        }
        let [return_node] = returns else {
            // several full ternaries take PHPStan's native type of them all
            let mut members = Vec::new();
            for return_node in returns {
                let expr = return_node.expr.as_ref()?;
                if !matches!(expr, Node::ExprTernary(ternary) if ternary.if_true.is_some()) {
                    return None;
                }
                members.extend(inferred().get(&std::ptr::from_ref(expr).addr())?.iter().cloned());
            }
            let type_name = infer::single_type(&members, self.php_version.as_ref())?;
            // as Rector types a fluent method of a class nothing extends
            if type_name == "static" && class.is_some_and(|class| class.is_final) {
                return Some("self".to_string());
            }
            return Some(imports.qualify_type(&type_name));
        };
        let Some(Node::ExprTernary(ternary)) = &return_node.expr else {
            return None;
        };
        // PHPStan's native type of the ternary, when it is no union besides null
        let native = || {
            infer::single_type(
                inferred().get(&std::ptr::from_ref(return_node.expr.as_ref()?).addr())?,
                self.php_version.as_ref(),
            )
        };
        let type_name = if ternary.if_true.is_none() {
            if self.below(7, 1) {
                return None;
            }
            short_ternary_type(class, ternary, return_node, body).or_else(native)?
        } else {
            ternary_type(class, ternary).or_else(native)?
        };
        Some(imports.qualify_type(&type_name))
    }

    fn type_functions<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut types: HashMap<usize, String> = HashMap::new();
        {
            let imports = docclass::collect(root);
            let lazy = std::cell::OnceCell::new();
            let tree: &Node<'a> = root;
            let inferred = || {
                std::rc::Rc::clone(lazy.get_or_init(|| {
                    std::rc::Rc::new(infer::returned_members(tree, context, None, self.signatures.as_deref()))
                }))
            };
            inspect(root, &mut |node| {
                let Node::StmtFunction(function) = node else {
                    return true;
                };
                if function.return_type.is_some() {
                    return true;
                }
                let statements = function.stmts.as_deref().unwrap_or_default();
                let returns: Vec<_> = statements.iter().flat_map(collect_returns).collect();
                if returns.is_empty() || !statements.last().is_some_and(always_returns) {
                    return true;
                }
                // a function has no class scope, even one declared inside a method
                if let Some(type_name) = self.resolve(&returns, Body::Statements(statements), None, &imports, &inferred)
                {
                    types.insert(node_id(node), type_name);
                }
                true
            });
        }
        if types.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            let node_address = node_id(node);
            if let Node::StmtFunction(function) = node
                && let Some(type_name) = types.get(&node_address)
            {
                function.return_type = Some(type_identifier(context.arena, type_name));
            }
            true
        });
        true
    }
}

impl Rule for AddPrivateMethodTernaryReturnType {
    fn name(&self) -> &'static str {
        match self.mode {
            Mode::Function => "add-function-ternary-return-type",
            Mode::PublicProtected => "add-public-protected-method-ternary-return-type",
            Mode::Private => "add-private-method-ternary-return-type",
        }
    }

    fn needles(&self) -> &'static [&'static str] {
        match self.mode {
            Mode::Private => &["private"],
            Mode::Function | Mode::PublicProtected => &[],
        }
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self.below(7, 0) {
            return false;
        }
        if self.mode == Mode::Function {
            return self.type_functions(root, context);
        }

        let types = {
            let imports = docclass::collect(root);
            let own_registry;
            let class_registry = match &self.class_registry {
                Some(class_registry) => class_registry.as_ref(),
                None => {
                    own_registry = file_registry(root);
                    &own_registry
                }
            };
            let accept: Box<dyn Fn(&StmtClassMethod<'a>) -> bool + '_> = match self.mode {
                Mode::PublicProtected => Box::new(public_protected_gate(root, class_registry)),
                _ => Box::new(|method: &StmtClassMethod<'a>| has_modifier(method, "private")),
            };

            // the class each method is declared in, none in a trait, where
            // `self` names the class using it
            let mut classes: HashMap<usize, std::rc::Rc<ClassInfo>> = HashMap::new();
            inspect(root, &mut |node| {
                if let Node::StmtClass(class) = node {
                    let info = std::rc::Rc::new(ClassInfo::collect(class));
                    for statement in class.stmts.iter().flatten() {
                        if matches!(statement, Node::StmtClassMethod(_)) {
                            classes.insert(node_id(statement), std::rc::Rc::clone(&info));
                        }
                    }
                }
                true
            });

            let lazy = std::cell::OnceCell::new();
            let tree: &Node<'a> = root;
            let inferred = || {
                std::rc::Rc::clone(lazy.get_or_init(|| {
                    std::rc::Rc::new(infer::returned_members(
                        tree,
                        context,
                        self.class_registry.as_deref(),
                        self.signatures.as_deref(),
                    ))
                }))
            };
            let mut types = HashMap::new();
            inspect(root, &mut |node| {
                let Node::StmtClassMethod(method) = node else {
                    return true;
                };
                if method.return_type.is_some() || !accept(method) {
                    return true;
                }
                let Some(body) = &method.stmt else {
                    return true;
                };
                let returns = collect_returns(body);
                if returns.is_empty() {
                    return true;
                }
                let class = classes.get(&node_id(node)).map(|info| &**info);
                if let Some(type_name) = self.resolve(&returns, Body::Statement(body), class, &imports, &inferred)
                    && always_returns(body)
                {
                    types.insert(node_id(node), type_name);
                }
                true
            });
            types
        };
        if types.is_empty() {
            return false;
        }
        add_types(context.arena, root, &types);
        true
    }
}

/// A method body, or the statements of a function.
#[derive(Clone, Copy)]
enum Body<'t, 'a> {
    Statement(&'t Node<'a>),
    Statements(&'t [Node<'a>]),
}

impl<'t, 'a> Body<'t, 'a> {
    fn contains_yield(self) -> bool {
        match self {
            Body::Statement(statement) => contains_yield(statement),
            Body::Statements(statements) => statements.iter().any(contains_yield),
        }
    }
}

/// The type both branches of a full ternary agree on. A short ternary returns
/// its condition, which is left unresolved. The class is the one the code is
/// written in, none outside a class.
fn ternary_type(class: Option<&ClassInfo>, ternary: &ExprTernary<'_>) -> Option<String> {
    let true_type = value_type(class, ternary.if_true.as_ref()?)?;
    let false_type = value_type(class, ternary.if_false.as_ref()?)?;
    (true_type == false_type).then_some(true_type)
}

/// The type of an expression fixed by its syntax alone, or of a `self::`
/// constant the class declares with such a value.
fn value_type(class: Option<&ClassInfo>, expr: &Node<'_>) -> Option<String> {
    let fixed = match expr {
        Node::ScalarString(_) | Node::ScalarEncapsed(_) | Node::ExprBinaryConcat(_) | Node::ExprCastString(_) => {
            "string"
        }
        Node::ScalarLnumber(_) | Node::ExprCastInt(_) => "int",
        Node::ScalarDnumber(_) | Node::ExprCastDouble(_) => "float",
        Node::ExprArray(_) | Node::ExprCastArray(_) => "array",
        Node::ExprCastBool(_) | Node::ExprBooleanNot(_) => "bool",
        Node::ExprConstFetch(fetch) if is_boolean_constant(fetch) => "bool",
        Node::ExprUnaryMinus(minus) => match minus.expr.as_ref()? {
            Node::ScalarLnumber(_) => "int",
            Node::ScalarDnumber(_) => "float",
            _ => return None,
        },
        Node::ExprBrackets(brackets) => return value_type(class, brackets.expr.as_ref()?),
        Node::ExprTernary(ternary) => return ternary_type(class, ternary),
        Node::ExprClassConstFetch(fetch) => return constant_type(class?, fetch),
        Node::ExprFunctionCall(_) => nativefunction::return_type(expr)?,
        _ => return None,
    };
    Some(fixed.to_string())
}

/// One class declaration with its name, the literal type of each constant it
/// declares itself, and the native return type of each of its methods.
struct ClassInfo {
    name: String,
    is_final: bool,
    constant_types: HashMap<String, String>,
    method_return_types: HashMap<String, String>,
}

impl ClassInfo {
    fn collect(class: &StmtClass<'_>) -> Self {
        let mut info = ClassInfo {
            name: identifier_name(class.name.as_ref()).unwrap_or_default().to_string(),
            is_final: classscope::is_final_or_anonymous(class),
            constant_types: HashMap::new(),
            method_return_types: HashMap::new(),
        };
        for statement in class.stmts.iter().flatten() {
            match statement {
                Node::StmtClassMethod(method) => {
                    // keyed lowercased, as PHP method names are case-insensitive
                    if let (Some(return_type), Some(name)) =
                        (&method.return_type, identifier_name(method.name.as_ref()))
                        && let Some(type_name) = type_text(return_type)
                    {
                        info.method_return_types.insert(name.to_lowercase(), type_name);
                    }
                }
                Node::StmtClassConstList(constants) => {
                    for constant in constants.consts.iter().flatten() {
                        let Node::StmtConstant(constant) = constant else {
                            continue;
                        };
                        let Some(name) = identifier_name(constant.name.as_ref()) else {
                            continue;
                        };
                        // read without a class, so a value naming another constant stays unresolved
                        if let Some(type_name) = constant.expr.as_ref().and_then(|expr| value_type(None, expr)) {
                            info.constant_types.insert(name.to_string(), type_name);
                        }
                    }
                }
                _ => {}
            }
        }
        info
    }

    /// Turns a declared type of one type besides false and null into that type
    /// made nullable, as a falsy value falls back to null. `self` is spelled as
    /// the class name, as Rector does.
    fn truthy_or_null_type(&self, declared: &str) -> Option<String> {
        let members: Vec<&str> = match declared.strip_prefix('?') {
            Some(inner) => vec![inner],
            None => declared.split('|').collect(),
        };
        let mut remaining = "";
        for member in members {
            match member.to_lowercase().as_str() {
                "false" | "null" => continue,
                // a static or parent type, or an intersection, is left alone
                "" | "mixed" | "void" | "never" | "true" | "static" | "parent" => return None,
                _ => {}
            }
            if !remaining.is_empty() || member.contains(['(', ')', '&']) {
                return None;
            }
            remaining = member;
        }
        if remaining.is_empty() {
            return None;
        }
        if remaining.eq_ignore_ascii_case("self") && !self.name.is_empty() {
            remaining = &self.name;
        }
        Some(format!("?{remaining}"))
    }
}

/// Types `self::NAME`: `self` always names the class the code is written in,
/// so a constant that class declares holds the value seen here.
fn constant_type(class: &ClassInfo, fetch: &ExprClassConstFetch<'_>) -> Option<String> {
    if !fetch.class.as_ref().is_some_and(is_self) {
        return None;
    }
    let name = identifier_name(fetch.r#const.as_ref())?;
    class.constant_types.get(name).cloned()
}

/// Types `$value ?: null`, whose result is $value when truthy and null
/// otherwise, from the declared return type of the same-class method call
/// $value comes from.
fn short_ternary_type<'t, 'a>(
    class: Option<&ClassInfo>,
    ternary: &'t ExprTernary<'a>,
    return_node: &StmtReturn<'_>,
    body: Body<'t, 'a>,
) -> Option<String> {
    let class = class?;
    if !ternary.if_false.as_ref().is_some_and(is_null) {
        return None;
    }
    let mut call = ternary.cond.as_ref()?;
    if let Some(name) = variable_name(call) {
        call = assigned_just_before(std::ptr::from_ref(return_node).cast(), body, name)?;
    }
    let method_name = self_call_method_name(call)?;
    let declared = class.method_return_types.get(&method_name.to_lowercase())?;
    class.truthy_or_null_type(declared)
}

/// What the variable is assigned in the statement right before the return,
/// both at the top of the body, when that is its only write in the body.
fn assigned_just_before<'t, 'a>(return_node: *const (), body: Body<'t, 'a>, name: &str) -> Option<&'t Node<'a>> {
    let Body::Statement(statement_list @ Node::StmtStmtList(list)) = body else {
        return None;
    };
    if write_count_in(statement_list, name) != 1 {
        return None;
    }
    let statements = list.stmts.as_deref().unwrap_or_default();
    let index = statements.iter().position(
        |statement| matches!(statement, Node::StmtReturn(own) if std::ptr::eq(std::ptr::from_ref(&**own).cast(), return_node)),
    )?;
    let Some(Node::StmtExpression(expression)) = statements.get(index.checked_sub(1)?) else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = &expression.expr else {
        return None;
    };
    if assign.var.as_ref().and_then(variable_name) != Some(name) {
        return None;
    }
    assign.expr.as_ref()
}

/// The method name of `$this->name()`, `self::name()` or `static::name()`,
/// the calls that reach a method of the enclosing class or an override of it.
fn self_call_method_name<'a>(expr: &Node<'a>) -> Option<&'a str> {
    match expr {
        Node::ExprMethodCall(call) => {
            if call.var.as_ref().and_then(variable_name) != Some("$this") {
                return None;
            }
            identifier_name(call.method.as_ref())
        }
        Node::ExprStaticCall(call) => {
            // `self` parses as a Name, `static` as an Identifier
            let class = call.class.as_ref()?;
            let is_static = identifier_name(Some(class)).is_some_and(|name| name.eq_ignore_ascii_case("static"));
            if !is_self(class) && !is_static {
                return None;
            }
            identifier_name(call.call.as_ref())
        }
        _ => None,
    }
}

fn is_null(expr: &Node<'_>) -> bool {
    let Node::ExprConstFetch(fetch) = expr else {
        return false;
    };
    let Some(Node::Name(name)) = &fetch.r#const else {
        return false;
    };
    matches!(name.parts.as_deref(), Some([Node::NamePart(part)]) if text(part.value).eq_ignore_ascii_case("null"))
}

fn is_self(node: &Node<'_>) -> bool {
    let Node::Name(name) = node else {
        return false;
    };
    matches!(name.parts.as_deref(), Some([Node::NamePart(part)]) if text(part.value).eq_ignore_ascii_case("self"))
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use std::sync::Arc;

    use super::AddPrivateMethodTernaryReturnType;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::{assert_rule, with_root};

    /// A class with a private getValue() method.
    fn get_value(return_type: &str, body: &str) -> String {
        format!(
            "<?php\nfinal class SomeClass\n{{\n    private function getValue($number, $other){return_type}\n    {{\n        {body}\n    }}\n}}"
        )
    }

    /// Declares FIRST and SECOND as strings, and OTHER as a reference.
    fn with_constants(source: &str) -> String {
        source.replacen(
            "{\n",
            "{\n    const FIRST = 'hey';\n    const SECOND = 'hou';\n    const OTHER = self::FIRST;\n\n",
            1,
        )
    }

    fn check(source: &str, expected: &str) {
        assert_rule(&AddPrivateMethodTernaryReturnType::new(), source, expected);
    }

    #[test]
    fn apply() {
        let typed: [(&str, &str); 12] = [
            ("return $number ? 100 : 500;", ": int"),
            ("return $number ? 'yes' : 'no ' . $number;", ": string"),
            ("return $number ? -1.5 : 2.0;", ": float"),
            ("return $number ? true : !$other;", ": bool"),
            ("return $number ? [] : (array) $number;", ": array"),
            ("return $number ? 1 : ($other ? 2 : 3);", ": int"),
            (
                "$other = $number * 2; return $other > 10 ? 'big' : 'small';",
                ": string",
            ),
            // PHPStan's native type of the ternary, int or null
            ("return $number ? 100 : null;", ": ?int"),
            // a truthy native call or null
            ("return rtrim($number) ?: null;", ": ?string"),
            ("return strpos($number, 'x') ?: null;", ": ?int"),
            // several ternaries of one type
            (
                "if ($other) { return $number ? 1 : 2; } return $number ? 3 : 4;",
                ": int",
            ),
            // a property narrowed by the check
            (
                "return $number->zone instanceof \\DateTimeZone ? $number->zone : new \\DateTimeZone('UTC');",
                ": \\DateTimeZone",
            ),
        ];
        for (body, return_type) in typed {
            check(&get_value("", body), &get_value(return_type, body));
        }

        let untouched = [
            "return $number ? 100 : 'none';",
            "return $number ? 1 : 1.5;",
            "return $number ? 100 : $number;",
            "return $number ?: 100;",
            "if ($other) { return 1; } return $number ? 1 : 2;",
            "if ($other) { return $number ? 1 : 2; }",
            "if ($other) { return $number ? 1 : 2; } return $number ? 'a' : 'b';",
        ];
        for body in untouched {
            check(&get_value("", body), &get_value("", body));
        }
    }

    #[test]
    fn types_a_ternary_of_a_php84_native_static_method() {
        let body = "return $number ? new \\PDO($other) : \\PDO::connect($other);";
        check(&get_value("", body), &get_value(": \\PDO", body));
    }

    #[test]
    fn types_a_ternary_of_self_constants() {
        for body in [
            "return $number ? self::FIRST : self::SECOND;",
            "return $number ? self::FIRST : self::OTHER;",
        ] {
            check(
                &with_constants(&get_value("", body)),
                &with_constants(&get_value(": string", body)),
            );
        }
    }

    #[test]
    fn leaves_constants_it_cannot_prove_untouched() {
        for body in [
            "return $number ? self::FIRST : self::THIRD;",
            "return $number ? static::FIRST : self::SECOND;",
        ] {
            let source = with_constants(&get_value("", body));
            check(&source, &source);
        }
    }

    #[test]
    fn leaves_a_self_constant_in_a_trait_untouched() {
        let source = "<?php\ntrait SomeTrait\n{\n    private function getValue($number)\n    {\n        return $number ? self::FIRST : self::SECOND;\n    }\n}";
        check(source, source);
    }

    #[test]
    fn leaves_a_public_method_untouched() {
        let source = "<?php\nfinal class SomeClass\n{\n    public function getValue($number)\n    {\n        return $number ? 100 : 500;\n    }\n}";
        check(source, source);
    }

    #[test]
    fn skips_below_php_70() {
        let source = get_value("", "return $number ? 100 : 500;");
        assert_rule(
            &AddPrivateMethodTernaryReturnType::with_version(Some(Version::new(5, 6))),
            &source,
            &source,
        );
    }

    fn check_public_protected(source: &str, expected: &str) {
        assert_rule(
            &AddPrivateMethodTernaryReturnType::public_protected(None, None),
            source,
            expected,
        );
    }

    #[test]
    fn types_a_value_checked_as_an_instance_of_static_as_static() {
        let source = |return_type: &str| {
            format!(
                "<?php\nclass SomeClass\n{{\n    private static function wrap($value){return_type}\n    {{\n        return $value instanceof static ? $value : new static();\n    }}\n}}"
            )
        };
        check(&source(""), &source(": static"));
    }

    #[test]
    fn public_protected_types_a_public_method_of_a_final_class() {
        check_public_protected(
            "<?php\nfinal class SomeClass\n{\n    public function getValue($number)\n    {\n        return $number ? 100.1 : 500.1;\n    }\n}",
            "<?php\nfinal class SomeClass\n{\n    public function getValue($number): float\n    {\n        return $number ? 100.1 : 500.1;\n    }\n}",
        );
    }

    #[test]
    fn public_protected_types_a_protected_method_no_subclass_overrides() {
        check_public_protected(
            "<?php\nclass SomeClass\n{\n    protected function getValue($number)\n    {\n        return $number ? 'a' : 'b';\n    }\n}",
            "<?php\nclass SomeClass\n{\n    protected function getValue($number): string\n    {\n        return $number ? 'a' : 'b';\n    }\n}",
        );
    }

    #[test]
    fn public_protected_types_a_method_a_subclass_overrides() {
        let source = "<?php\nclass SomeClass\n{\n    public function getValue($number)\n    {\n        return $number ? 100 : 500;\n    }\n}\n\nfinal class ChildClass extends SomeClass\n{\n    public function getValue($number)\n    {\n        return 'none';\n    }\n}";
        check_public_protected(
            source,
            &source.replacen("getValue($number)", "getValue($number): int", 1),
        );
    }

    #[test]
    fn public_protected_types_a_method_every_override_returns_alike() {
        let source = |return_type: &str| {
            format!(
                "<?php\nclass SomeClass\n{{\n    protected function escape($value){return_type}\n    {{\n        return $value ? '1' : '0';\n    }}\n}}\n\nfinal class ChildClass extends SomeClass\n{{\n    protected function escape($value){return_type}\n    {{\n        return $value ? 'true' : 'false';\n    }}\n}}"
            )
        };
        check_public_protected(&source(""), &source(": string"));
    }

    #[test]
    fn public_protected_leaves_a_method_of_a_class_with_an_unknown_parent_untouched() {
        let source = "<?php\nfinal class SomeClass extends VendorClass\n{\n    public function getValue($number)\n    {\n        return $number ? 100 : 500;\n    }\n}";
        check_public_protected(source, source);
    }

    #[test]
    fn public_protected_types_a_method_of_an_anonymous_class_implementing_an_interface() {
        let source = |return_type: &str| {
            format!(
                "<?php\ninterface Caster\n{{\n    public function get($value);\n}}\n\n$caster = new class implements Caster\n{{\n    public function get($value){return_type}\n    {{\n        return $value ? 1.5 : 2.5;\n    }}\n}};"
            )
        };
        check_public_protected(&source(""), &source(": float"));
    }

    #[test]
    fn public_protected_types_several_fluent_ternaries() {
        let source = |class: &str, return_type: &str| {
            format!(
                "<?php\n{class} SomeClass\n{{\n    public function check($status){return_type}\n    {{\n        if (is_callable($status)) {{\n            return $status() ? $this : throw new \\RuntimeException();\n        }}\n\n        return $status === 200 ? $this : throw new \\RuntimeException();\n    }}\n}}"
            )
        };
        check_public_protected(&source("class", ""), &source("class", ": static"));
        // as Rector types a fluent method of a class nothing extends
        check_public_protected(&source("final class", ""), &source("final class", ": self"));
    }

    #[test]
    fn public_protected_reads_the_signatures_of_the_calls() {
        let source = |return_type: &str| {
            format!(
                "<?php\nfinal class Text\n{{\n    public static function quoted(string $value): bool\n    {{\n        return $value !== '';\n    }}\n}}\n\nfinal class SomeClass\n{{\n    public function strip(string $value){return_type}\n    {{\n        return Text::quoted($value) ? substr($value, 1, -1) : $value;\n    }}\n}}"
            )
        };
        // a call of unknown signature may take $value by reference
        check_public_protected(&source(""), &source(""));
        let mut signatures = Collector::new();
        with_root(&source(""), |_, root| signatures.collect(root));
        assert_rule(
            &AddPrivateMethodTernaryReturnType::public_protected(None, None).with_signatures(Arc::new(signatures)),
            &source(""),
            &source(": string"),
        );
    }

    #[test]
    fn public_protected_leaves_a_private_method_to_the_private_sibling() {
        let source = get_value("", "return $number ? 100 : 500;");
        check_public_protected(&source, &source);
    }

    fn check_function(source: &str, expected: &str) {
        assert_rule(&AddPrivateMethodTernaryReturnType::function(None), source, expected);
    }

    #[test]
    fn function_types_a_function() {
        check_function(
            "<?php\nfunction getValue($number)\n{\n    return $number ? 'a' : 'b';\n}",
            "<?php\nfunction getValue($number): string\n{\n    return $number ? 'a' : 'b';\n}",
        );
    }

    #[test]
    fn function_types_a_function_of_a_bool_and_a_cast() {
        check_function(
            "<?php\nfunction check($number, $other)\n{\n    return $number ? false : (bool) $other;\n}",
            "<?php\nfunction check($number, $other): bool\n{\n    return $number ? false : (bool) $other;\n}",
        );
    }

    #[test]
    fn function_types_a_function_of_a_literal_and_a_native_call() {
        check_function(
            "<?php\nfunction cacti_sizeof($array)\n{\n    return ($array === false || !is_array($array)) ? 0 : sizeof($array);\n}",
            "<?php\nfunction cacti_sizeof($array): int\n{\n    return ($array === false || !is_array($array)) ? 0 : sizeof($array);\n}",
        );
    }

    #[test]
    fn function_leaves_a_namespaced_call_untouched() {
        let source = "<?php\nfunction count_items($items)\n{\n    return $items ? 0 : Helper\\sizeof($items);\n}";
        check_function(source, source);
    }

    #[test]
    fn function_types_a_function_declared_inside_a_method() {
        check_function(
            "<?php\nfinal class SomeClass\n{\n    public function run($number)\n    {\n        function inner($number)\n        {\n            return $number ? 1 : 2;\n        }\n    }\n}",
            "<?php\nfinal class SomeClass\n{\n    public function run($number)\n    {\n        function inner($number): int\n        {\n            return $number ? 1 : 2;\n        }\n    }\n}",
        );
    }

    #[test]
    fn function_leaves_self_constants_in_a_function_declared_inside_a_method_untouched() {
        let source = "<?php\nfinal class SomeClass\n{\n    const FIRST = 'a';\n\n    public function run($number)\n    {\n        function inner($number)\n        {\n            return $number ? self::FIRST : self::FIRST;\n        }\n    }\n}";
        check_function(source, source);
    }

    #[test]
    fn function_leaves_a_function_that_may_fall_through_untouched() {
        let source =
            "<?php\nfunction getValue($number)\n{\n    if ($number) {\n        return $number ? 1 : 2;\n    }\n}";
        check_function(source, source);
    }

    #[test]
    fn function_leaves_a_generator_function_untouched() {
        let source = "<?php\nfunction getValue($number)\n{\n    yield 1;\n    return $number ? 1 : 2;\n}";
        check_function(source, source);
    }

    #[test]
    fn function_leaves_a_method_to_the_method_siblings() {
        let source = get_value("", "return $number ? 100 : 500;");
        check_function(&source, &source);
    }

    /// A class with a private getValue() method next to typed and untyped
    /// methods it may call.
    fn repository(return_type: &str, body: &str) -> String {
        format!(
            "<?php\nclass Repository\n{{\n    public function find(): Item|false {{}}\n    public function findSelf(): ?self {{}}\n    public static function count(): ?int {{}}\n    public function findEither(): Item|Other|false {{}}\n    public function findStatic(): static|false {{}}\n    public function findMixed(): mixed {{}}\n    public function untyped() {{}}\n\n    private function getValue($other){return_type}\n    {{\n        {body}\n    }}\n}}"
        )
    }

    #[test]
    fn short_ternary_falling_back_to_null() {
        let cases: [(&str, &str); 14] = [
            ("return $this->find() ?: null;", ": ?\\Item"),
            ("$item = $this->find();\n        return $item ?: null;", ": ?\\Item"),
            ("return $this->findSelf() ?: null;", ": ?\\Repository"),
            ("return static::count() ?: null;", ": ?int"),
            ("return $this->find() ?: false;", ""),
            ("return $this->untyped() ?: null;", ""),
            ("return $this->missing() ?: null;", ""),
            ("return $other->find() ?: null;", ""),
            ("return $this->findEither() ?: null;", ""),
            ("return $this->findStatic() ?: null;", ""),
            ("return $this->findMixed() ?: null;", ""),
            (
                "$item = $this->find();\n        if ($other) {\n            $item = $other;\n        }\n        return $item ?: null;",
                "",
            ),
            (
                "$item = $this->find();\n        $this->touch($item);\n        return $item ?: null;",
                "",
            ),
            ("return $other ?: null;", ""),
        ];
        for (body, return_type) in cases {
            check(&repository("", body), &repository(return_type, body));
        }
    }

    #[test]
    fn short_ternary_needs_php_71() {
        let source = repository("", "return $this->find() ?: null;");
        assert_rule(
            &AddPrivateMethodTernaryReturnType::with_version(Some(Version::new(7, 0))),
            &source,
            &source,
        );
    }

    #[test]
    fn short_ternary_in_trait_is_untouched() {
        let source = "<?php\ntrait SomeTrait\n{\n    public function find(): Item|false {}\n\n    private function getValue()\n    {\n        return $this->find() ?: null;\n    }\n}";
        check(source, source);
    }
}
