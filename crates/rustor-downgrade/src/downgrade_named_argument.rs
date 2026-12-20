//! Downgrades named arguments, which PHP 8.0 added, to positional ones: each named argument moves to its
//! parameter's position and a skipped optional parameter is filled with its default. Only a callee whose signature
//! is known - declared in the project, or one of a few native functions - is rewritten. A method call on an untyped,
//! undocumented parameter, which PHPStan types as mixed, just loses its argument names, as Rector leaves it.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, Argument, IntoNode, Node, Vec};
use php_parser::token::Token;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::{Collector, Method};
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{comment_index, function_leading_token, method_leading_token, parse};
use rustor_base::rule::internal::downgrade::{node_id, source, whitespace};
use rustor_base::rule::internal::funccall::{is_constant, single_name_part};
use rustor_base::rule::internal::localvalue::sole_definition;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::samefile::{self, Declarations};
use rustor_base::rule::internal::scope::{Scope, walk};
use rustor_base::rule::internal::sideeffect::pure;
use rustor_base::rule::internal::snippet::parse_expression;
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::types::Types;

/// What the rewrite needs to know of a callee parameter.
#[derive(Clone)]
struct Parameter {
    name: String,
    variadic: bool,
    /// The default value as written, empty when there is none or it is not a literal.
    default_source: String,
}

/// Native functions' parameters with their defaults.
const NATIVE_PARAMETERS: &[(&str, &[(&str, &str)])] = &[
    (
        "json_decode",
        &[("json", ""), ("associative", "null"), ("depth", "512"), ("flags", "0")],
    ),
    ("json_encode", &[("value", ""), ("flags", "0"), ("depth", "512")]),
    ("class_exists", &[("class", ""), ("autoload", "true")]),
    ("interface_exists", &[("interface", ""), ("autoload", "true")]),
    ("trait_exists", &[("trait", ""), ("autoload", "true")]),
    ("in_array", &[("needle", ""), ("haystack", ""), ("strict", "false")]),
    ("array_search", &[("needle", ""), ("haystack", ""), ("strict", "false")]),
    (
        "str_pad",
        &[
            ("string", ""),
            ("length", ""),
            ("pad_string", "' '"),
            ("pad_type", "STR_PAD_RIGHT"),
        ],
    ),
    (
        "explode",
        &[("separator", ""), ("string", ""), ("limit", "PHP_INT_MAX")],
    ),
    (
        "array_slice",
        &[
            ("array", ""),
            ("offset", ""),
            ("length", "null"),
            ("preserve_keys", "false"),
        ],
    ),
    ("round", &[("num", ""), ("precision", "0")]),
];

/// One argument slot of the rewritten call.
enum Slot<'a> {
    /// The argument at this index of the original call.
    Argument(usize),
    /// A parameter default filling a gap.
    Default(Node<'a>),
}

/// What happens to one call.
enum Change<'a> {
    DropNames,
    Positioned(std::vec::Vec<Slot<'a>>),
}

/// Turns named arguments into positional ones.
pub struct DowngradeNamedArgument {
    registry: Arc<Registry>,
    collector: Arc<Collector>,
}

impl DowngradeNamedArgument {
    pub fn with_registry(registry: Arc<Registry>, collector: Arc<Collector>) -> Self {
        DowngradeNamedArgument { registry, collector }
    }
}

impl Rule for DowngradeNamedArgument {
    fn name(&self) -> &'static str {
        "downgrade-named-argument"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changes: HashMap<usize, Change<'a>> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let declarations = samefile::collect(tree);
            let resolver = context.object_types(tree, Some(&*self.registry));
            walk(tree, &mut |node, scope| {
                let Some(arguments) = call_arguments(node) else {
                    return;
                };
                if !has_named_argument(arguments) {
                    return;
                }
                let Some(params) = self.callee(node, scope, declarations.as_ref(), &resolver) else {
                    // Rector drops the names of a call on a value of unknown type, to leave no syntax the older
                    // PHP cannot parse
                    if let Node::ExprMethodCall(call) = node
                        && call.var.as_ref().is_some_and(|var| is_mixed(var, scope, tree))
                    {
                        changes.insert(node_id(node), Change::DropNames);
                    }
                    return;
                };
                if let Some(positioned) = positional_arguments(arena, arguments, &params) {
                    changes.insert(node_id(node), Change::Positioned(positioned));
                }
            });
        }
        if changes.is_empty() {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Some(change) = changes.remove(&node_id(node)) else {
                return true;
            };
            let Some((arguments, separators)) = argument_slots(node) else {
                return true;
            };
            changed = true;
            match change {
                Change::DropNames => drop_names(arena, arguments),
                Change::Positioned(positioned) => set_arguments(arena, arguments, separators, positioned),
            }
            true
        });
        changed
    }
}

impl DowngradeNamedArgument {
    /// Resolves the parameters of the function or method a call reaches.
    fn callee<'t, 'a>(
        &self,
        node: &Node<'_>,
        scope: &Scope<'t, 'a>,
        declarations: Option<&Declarations<'_, '_>>,
        resolver: &Types<'_>,
    ) -> Option<std::vec::Vec<Parameter>> {
        match node {
            Node::ExprFunctionCall(call) => {
                let part = single_name_part(call.function.as_ref())?;
                let name = text(part.value).to_lowercase();
                if let Some(function) = declarations.and_then(|declarations| declarations.functions.get(&name)) {
                    return ast_parameters(function.params.as_deref().unwrap_or_default());
                }
                native_parameters(&name)
            }
            Node::ExprMethodCall(call) => {
                let method_name = identifier_name(call.method.as_ref())?;
                let names = resolver.object_types(call.var.as_ref()?, scope)?;
                let [name] = names.as_slice() else {
                    return None;
                };
                self.overridable_method(name, method_name)
            }
            Node::ExprStaticCall(call) => {
                let method_name = identifier_name(call.call.as_ref())?;
                let (class_name, polymorphic) = static_class(call.class.as_ref()?, scope)?;
                if class_name == "parent" {
                    return self.method(self.collector.parent_method(&scope.class_name, method_name));
                }
                if polymorphic {
                    return self.overridable_method(&class_name, method_name);
                }
                self.method(self.collector.declared_method(&class_name, method_name))
            }
            Node::ExprNew(call) => {
                let (class_name, polymorphic) = static_class(call.class.as_ref()?, scope)?;
                if class_name == "parent" {
                    return None;
                }
                if polymorphic {
                    return self.overridable_method(&class_name, "__construct");
                }
                self.method(self.collector.declared_method(&class_name, "__construct"))
            }
            _ => None,
        }
    }

    /// Resolves a method reached on an instance of the class, only when no subclass can redeclare it with other
    /// parameter names.
    fn overridable_method(&self, class_name: &str, method_name: &str) -> Option<std::vec::Vec<Parameter>> {
        let method = self.collector.declared_method(class_name, method_name)?;
        if method.visibility != "private" && !method.is_final && !self.collector.is_final_class(class_name) {
            let (declared, resolvable) = self.registry.descendant_declares_method(class_name, method_name);
            if declared || !resolvable {
                return None;
            }
        }
        self.method(Some(method))
    }

    fn method(&self, method: Option<&Method>) -> Option<std::vec::Vec<Parameter>> {
        let method = method?;
        if method.reads_arguments {
            return None;
        }
        let params = method
            .params
            .iter()
            .enumerate()
            .map(|(index, declared)| {
                let mut default_source = declared.default_source.clone();
                if default_source.is_empty()
                    && let Some((class_name, constant_name)) = method.default_constants.get(&index)
                    && let Some(constant) = self.collector.class_constant(class_name, constant_name)
                {
                    // Rector fills in the constant's value, as PHPStan reflects the default
                    default_source.clone_from(&constant.value_source);
                }
                Parameter {
                    name: declared.name.clone(),
                    variadic: declared.variadic,
                    default_source,
                }
            })
            .collect();
        Some(params)
    }
}

fn native_parameters(name: &str) -> Option<std::vec::Vec<Parameter>> {
    let (_, params) = NATIVE_PARAMETERS.iter().find(|(function, _)| *function == name)?;
    Some(
        params
            .iter()
            .map(|(name, default_source)| Parameter {
                name: (*name).to_string(),
                variadic: false,
                default_source: (*default_source).to_string(),
            })
            .collect(),
    )
}

/// Whether an expression is an untyped parameter that nothing reassigns and no `@param` tag documents, which
/// PHPStan types as mixed.
fn is_mixed<'t, 'a>(expr: &Node<'_>, scope: &Scope<'t, 'a>, root: &'t Node<'a>) -> bool {
    let Node::ExprVariable(variable) = expr else {
        return false;
    };
    let Some(name) = identifier_name(variable.name.as_ref()) else {
        return false;
    };
    if name == "$this" {
        return false;
    }
    let Some((_, Some(Node::Parameter(parameter)))) = sole_definition(root, name, scope) else {
        return false;
    };
    if parameter.r#type.is_some() {
        return false;
    }
    let doc_token = match scope.function {
        Some(Node::StmtClassMethod(function)) => method_leading_token(function),
        Some(Node::StmtFunction(function)) => function_leading_token(function),
        _ => None,
    };
    let Some(doc_token) = doc_token else {
        return true;
    };
    let free_floating = doc_token.free_floating.unwrap_or_default();
    let Some(doc_index) = comment_index(free_floating) else {
        return true;
    };
    let comment = String::from_utf8_lossy(free_floating[doc_index].bytes());
    !parse(&comment)
        .params
        .iter()
        .any(|param| param.name == name && !param.r#type.is_empty())
}

fn call_arguments<'t, 'a>(node: &'t Node<'a>) -> Option<&'t [Node<'a>]> {
    let arguments = match node {
        Node::ExprFunctionCall(call) => &call.args,
        Node::ExprMethodCall(call) => &call.args,
        Node::ExprStaticCall(call) => &call.args,
        Node::ExprNew(call) => &call.args,
        _ => return None,
    };
    Some(arguments.as_deref().unwrap_or_default())
}

type ArgumentSlots<'s, 'a> = (
    &'s mut Option<Vec<'a, Node<'a>>>,
    &'s mut Option<Vec<'a, &'a Token<'a>>>,
);

fn argument_slots<'s, 'a>(node: &'s mut Node<'a>) -> Option<ArgumentSlots<'s, 'a>> {
    Some(match node {
        Node::ExprFunctionCall(call) => (&mut call.args, &mut call.separator_tkns),
        Node::ExprMethodCall(call) => (&mut call.args, &mut call.separator_tkns),
        Node::ExprStaticCall(call) => (&mut call.args, &mut call.separator_tkns),
        Node::ExprNew(call) => (&mut call.args, &mut call.separator_tkns),
        _ => return None,
    })
}

fn has_named_argument(arguments: &[Node<'_>]) -> bool {
    arguments
        .iter()
        .any(|argument| matches!(argument, Node::Argument(argument) if argument.name.is_some()))
}

/// Resolves the class of a static call or `new`: `self` and a name reach that class, `static` the class or an
/// override in a subclass, and `parent` is reported as such. The flag tells a polymorphic `static`.
fn static_class(class: &Node<'_>, scope: &Scope<'_, '_>) -> Option<(String, bool)> {
    if let Node::Identifier(identifier) = class {
        if text(identifier.value).eq_ignore_ascii_case("static") && !scope.class_name.is_empty() {
            return Some((scope.class_name.clone(), true));
        }
        return None;
    }
    if !matches!(
        class,
        Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)
    ) {
        return None;
    }
    let name = resolved_name(class)?;
    match name.to_lowercase().as_str() {
        "self" => (!scope.class_name.is_empty()).then(|| (scope.class_name.clone(), false)),
        "static" => (!scope.class_name.is_empty()).then(|| (scope.class_name.clone(), true)),
        "parent" => (!scope.class_name.is_empty()).then(|| ("parent".to_string(), false)),
        _ => Some((name.to_string(), false)),
    }
}

/// Reads the parameters of a function declared in the file.
fn ast_parameters(params: &[Node<'_>]) -> Option<std::vec::Vec<Parameter>> {
    let mut result = std::vec::Vec::with_capacity(params.len());
    for param in params {
        let Node::Parameter(param) = param else {
            return None;
        };
        let Some(Node::ExprVariable(variable)) = &param.var else {
            return None;
        };
        let name = identifier_name(variable.name.as_ref())?;
        let mut declared = Parameter {
            name: name.strip_prefix('$').unwrap_or(name).to_string(),
            variadic: param.variadic_tkn.is_some(),
            default_source: String::new(),
        };
        if let Some(default) = &param.default_value
            && is_literal(default)
        {
            declared.default_source = source(default);
        }
        result.push(declared);
    }
    Some(result)
}

/// Whether a default value reads the same at any call site.
fn is_literal(expr: &Node<'_>) -> bool {
    match expr {
        Node::ScalarLnumber(_) | Node::ScalarDnumber(_) | Node::ScalarString(_) => true,
        Node::ExprUnaryMinus(typed) => typed.expr.as_ref().is_some_and(is_literal),
        Node::ExprConstFetch(_) => is_constant(expr, "null") || is_constant(expr, "true") || is_constant(expr, "false"),
        Node::ExprArray(typed) => typed.items.as_deref().unwrap_or_default().is_empty(),
        _ => false,
    }
}

/// Maps the call's arguments onto parameter positions, the gaps filled with defaults. It declines a spread or an
/// unknown name, a gap without a literal default, and a reorder that would change when an argument with side
/// effects runs.
fn positional_arguments<'a>(
    arena: &'a Arena,
    arguments: &[Node<'_>],
    params: &[Parameter],
) -> Option<std::vec::Vec<Slot<'a>>> {
    let mut positional_count = 0;
    let mut by_position: HashMap<usize, usize> = HashMap::new();
    let mut written_order: std::vec::Vec<usize> = std::vec::Vec::new();
    for (argument_index, argument) in arguments.iter().enumerate() {
        let Node::Argument(argument) = argument else {
            return None;
        };
        if argument.variadic_tkn.is_some() || argument.placeholder_tkn.is_some() || argument.expr.is_none() {
            return None;
        }
        if argument.name.is_none() {
            if !written_order.is_empty() {
                return None;
            }
            positional_count += 1;
            continue;
        }
        let name = identifier_name(argument.name.as_ref())?;
        let index = params.iter().position(|param| param.name == name)?;
        if index < positional_count || params[index].variadic || by_position.contains_key(&index) {
            return None;
        }
        by_position.insert(index, argument_index);
        written_order.push(index);
    }

    if !written_order.is_sorted() {
        for index in &written_order {
            let Some(Node::Argument(argument)) = by_position.get(index).and_then(|position| arguments.get(*position))
            else {
                return None;
            };
            if !argument.expr.as_ref().is_some_and(is_pure) {
                return None;
            }
        }
    }

    let mut positioned: std::vec::Vec<Slot<'a>> = (0..positional_count).map(Slot::Argument).collect();
    let last = *written_order.iter().max()?;
    for (index, param) in params.iter().enumerate().take(last + 1).skip(positional_count) {
        if let Some(argument_index) = by_position.get(&index) {
            positioned.push(Slot::Argument(*argument_index));
            continue;
        }
        if param.variadic || param.default_source.is_empty() {
            return None;
        }
        positioned.push(Slot::Default(parse_expression(arena, &param.default_source)?));
    }
    Some(positioned)
}

/// [`pure`] extended with creating an arrow function or a closure without by-reference uses.
fn is_pure(expr: &Node<'_>) -> bool {
    match expr {
        Node::ExprArrowFunction(_) => true,
        Node::ExprClosure(function) => function
            .uses
            .iter()
            .flatten()
            .all(|use_node| matches!(use_node, Node::ExprClosureUse(use_node) if use_node.ampersand_tkn.is_none())),
        _ => pure(Some(expr)),
    }
}

/// Turns every named argument into a positional one in place.
fn drop_names<'a>(arena: &'a Arena, arguments: &mut Option<Vec<'a, Node<'a>>>) {
    for argument in arguments.iter_mut().flatten() {
        let Node::Argument(argument) = argument else {
            continue;
        };
        let Some(name) = argument.name.take() else {
            continue;
        };
        let trivia = leading_token(&name).and_then(|leading| leading.free_floating);
        argument.colon_tkn = None;
        if let Some(expr) = argument.expr.as_mut() {
            set_leading_trivia(arena, expr, trivia);
        }
    }
}

/// Writes the positioned arguments into the call. Each slot keeps the leading trivia of the argument written there
/// before, a new slot gets a space, and a trailing comma stays.
fn set_arguments<'a>(
    arena: &'a Arena,
    arguments: &mut Option<Vec<'a, Node<'a>>>,
    separators: &mut Option<Vec<'a, &'a Token<'a>>>,
    positioned: std::vec::Vec<Slot<'a>>,
) {
    let original = arguments.take().unwrap_or_else(|| Vec::new_in(arena));
    let argument_count = original.len();
    let slot_trivia: std::vec::Vec<_> = original
        .iter()
        .map(|argument| leading_token(argument).and_then(|leading| leading.free_floating))
        .collect();
    let mut original: std::vec::Vec<Option<Node<'a>>> = original.into_iter().map(Some).collect();

    let mut rewritten = Vec::new_in(arena);
    for (index, slot) in positioned.into_iter().enumerate() {
        let mut argument = match slot {
            Slot::Argument(argument_index) => match original.get_mut(argument_index).and_then(Option::take) {
                Some(argument) => argument,
                None => continue,
            },
            Slot::Default(value) => Argument {
                expr: Some(value),
                ..Default::default()
            }
            .node(arena),
        };
        if let Node::Argument(typed) = &mut argument {
            typed.name = None;
            typed.colon_tkn = None;
        }
        let trivia = match slot_trivia.get(index) {
            Some(trivia) => *trivia,
            None => whitespace(arena, " "),
        };
        set_leading_trivia(arena, &mut argument, trivia);
        rewritten.push(argument);
    }

    let old_separators = separators.take().unwrap_or_else(|| Vec::new_in(arena));
    let trailing = old_separators.len() == argument_count && argument_count > 0;
    let mut new_separators = Vec::new_in(arena);
    for index in 0..rewritten.len() {
        if index == rewritten.len() - 1 && !trailing {
            break;
        }
        match old_separators.get(index) {
            Some(separator) => new_separators.push(*separator),
            None => new_separators.push(tokens::char_token(arena, b',')),
        }
    }
    *arguments = Some(rewritten);
    *separators = Some(new_separators);
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::version::Version;

    use super::DowngradeNamedArgument;
    use rustor_base::classresolver::Registry;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::{assert_rule_as, with_root};

    fn check(source: &str, expected: &str) {
        let mut registry = Registry::new();
        let mut collector = Collector::new();
        with_root(source, |_, root| {
            registry.collect(root);
            collector.collect(root);
        });
        assert_rule_as(
            &DowngradeNamedArgument::with_registry(Arc::new(registry), Arc::new(collector)),
            Version::new(8, 0),
            source,
            expected,
        );
    }

    #[test]
    fn drops_the_name_of_the_first_parameter() {
        check(
            "<?php class Fixture { private function execute(?array $a = null, ?array $b = null) {} public function run() { $this->execute(a: [1]); } }",
            "<?php class Fixture { private function execute(?array $a = null, ?array $b = null) {} public function run() { $this->execute([1]); } }",
        );
    }

    #[test]
    fn fills_a_skipped_parameter_with_its_default() {
        check(
            "<?php class Fixture { private function execute(?array $a = null, ?array $b = null) {} public function run() { $this->execute(b: [1]); } }",
            "<?php class Fixture { private function execute(?array $a = null, ?array $b = null) {} public function run() { $this->execute(null, [1]); } }",
        );
    }

    #[test]
    fn puts_the_arguments_in_parameter_order() {
        check(
            "<?php class Fixture { private function execute(?array $a = null, ?array $b = null) {} public function run() { $this->execute(b: [1], a: []); } }",
            "<?php class Fixture { private function execute(?array $a = null, ?array $b = null) {} public function run() { $this->execute([], [1]); } }",
        );
    }

    #[test]
    fn rewrites_a_native_function() {
        check(
            "<?php json_decode('{}', flags: JSON_THROW_ON_ERROR); json_encode([], depth: 10); class_exists(class: 'stdClass');",
            "<?php json_decode('{}', null, 512, JSON_THROW_ON_ERROR); json_encode([], 0, 10); class_exists('stdClass');",
        );
    }

    #[test]
    fn rewrites_a_constructor_call() {
        check(
            "<?php class OnNew { public function __construct(string $name) {} public function run() { new self(name: 'test'); new OnNew(name: 'test'); } }",
            "<?php class OnNew { public function __construct(string $name) {} public function run() { new self('test'); new OnNew('test'); } }",
        );
    }

    #[test]
    fn rewrites_a_parent_constructor_call() {
        check(
            "<?php class Base { public function __construct(array $tags) {} } final class Child extends Base { public function __construct() { parent::__construct(tags: ['a']); } }",
            "<?php class Base { public function __construct(array $tags) {} } final class Child extends Base { public function __construct() { parent::__construct(['a']); } }",
        );
    }

    #[test]
    fn skips_a_reorder_of_arguments_with_side_effects() {
        let source = "<?php class Fixture { private function execute($a = null, $b = null) {} public function run() { $this->execute(b: next($items), a: next($items)); } }";
        check(source, source);
    }

    #[test]
    fn skips_a_gap_without_a_literal_default() {
        let source = "<?php class Fixture { private function execute($a = self::DEFAULT, $b = null) {} public function run() { $this->execute(b: 1); } }";
        check(source, source);
    }

    #[test]
    fn fills_a_gap_with_the_value_of_another_class_s_constant() {
        check(
            "<?php class Formatter { public const NAME = 'console'; } final class Config { public function __construct(string $format = Formatter::NAME, int $limit = 0) {} } new Config(limit: 1);",
            "<?php class Formatter { public const NAME = 'console'; } final class Config { public function __construct(string $format = Formatter::NAME, int $limit = 0) {} } new Config('console', 1);",
        );
    }

    #[test]
    fn skips_a_gap_fetching_a_constant_without_a_literal_value() {
        let source = "<?php class Formatter { public const NAME = PHP_EOL; } final class Config { public function __construct(string $format = Formatter::NAME, int $limit = 0) {} } new Config(limit: 1);";
        check(source, source);
    }

    #[test]
    fn drops_the_names_of_a_call_on_an_untyped_parameter_as_rector_does() {
        check(
            "<?php function someMethod($container) { return $container->resolve($abstract, raiseEvents: true); }",
            "<?php function someMethod($container) { return $container->resolve($abstract, true); }",
        );
    }

    #[test]
    fn skips_a_call_on_a_documented_parameter_of_unknown_class() {
        let source = "<?php\n/** @param Container $container */\nfunction someMethod($container) { return $container->resolve($abstract, raiseEvents: true); }";
        check(source, source);
    }
}
