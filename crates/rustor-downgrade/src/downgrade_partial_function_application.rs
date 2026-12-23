//! Rewrites a PHP 8.6 partial function application, `foo(1, ?)`, into the arrow function older versions run.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{
    Arena, Argument, ExprArrowFunction, ExprVariable, IntoNode, Node, Parameter, StmtClass, Vec as ArenaVec,
};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::walk::for_each_child;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::variable;
use rustor_base::rule::internal::funccall::single_name_part;
use rustor_base::rule::internal::nodeutil::node_id;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect, leading_token, replace, set_leading_trivia};
use rustor_base::rule::internal::samefile::{self, Declarations};
use rustor_base::rule::internal::{nativefunction, precedence, tokens};

/// Replaces `str_replace('a', 'b', ?)` with `fn($subject) => str_replace('a', 'b', $subject)`.
pub struct DowngradePartialFunctionApplication;

impl Rule for DowngradePartialFunctionApplication {
    fn name(&self) -> &'static str {
        "downgrade-partial-function-application"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["?", "..."]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut plans = plans(root);
        if plans.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        replace(root, &mut |node| {
            // the call stays inside its arrow function, where the walk meets it again
            let plan = plans.remove(&node_id(node))?;
            changed = true;
            Some(arrow_function(arena, node, &plan))
        });
        changed
    }
}

/// A callee parameter as the arrow function needs it.
struct CalleeParameter {
    name: String,
    by_reference: bool,
    variadic: bool,
}

/// One placeholder of a call: its argument position, the variable that takes its place and whether that one is
/// passed by reference.
struct Placeholder {
    position: usize,
    name: String,
    by_reference: bool,
}

struct Plan {
    placeholders: Vec<Placeholder>,
    /// Set for a call assigned to a variable, which Rector prints in parentheses.
    wrap: bool,
}

/// The rewrites of the partial function applications in a file, by call address.
fn plans(root: &Node<'_>) -> HashMap<usize, Plan> {
    let mut assigned = HashSet::new();
    inspect(root, &mut |node| {
        if let Node::ExprAssign(assign) = node
            && let Some(expr) = assign.expr.as_ref()
        {
            assigned.insert(node_id(expr));
        }
        true
    });
    let declarations = samefile::collect(root);
    let mut plans = HashMap::new();
    collect(root, None, declarations.as_ref(), &assigned, &mut plans);
    plans
}

fn collect<'t, 'a>(
    node: &'t Node<'a>,
    class: Option<&'t StmtClass<'a>>,
    declarations: Option<&Declarations<'t, 'a>>,
    assigned: &HashSet<usize>,
    plans: &mut HashMap<usize, Plan>,
) {
    let class = match node {
        Node::StmtClass(own) => Some(&**own),
        _ => class,
    };
    if let Some(arguments) = call_arguments(node)
        && is_partial_application(arguments)
    {
        let parameters = callee_parameters(node, class, declarations).unwrap_or_default();
        plans.insert(
            node_id(node),
            Plan {
                placeholders: placeholders(node, arguments, &parameters),
                wrap: assigned.contains(&node_id(node)),
            },
        );
    }
    for_each_child(node, &mut |child| collect(child, class, declarations, assigned, plans));
}

fn call_arguments<'t, 'a>(node: &'t Node<'a>) -> Option<&'t [Node<'a>]> {
    match node {
        Node::ExprFunctionCall(call) => call.args.as_deref(),
        Node::ExprMethodCall(call) => call.args.as_deref(),
        Node::ExprStaticCall(call) => call.args.as_deref(),
        _ => None,
    }
}

fn is_placeholder(argument: &Argument<'_>) -> bool {
    argument.placeholder_tkn.is_some() || argument.variadic_tkn.is_some() && argument.expr.is_none()
}

/// Whether a call has a placeholder argument and is not a first-class callable, `foo(...)`.
fn is_partial_application(arguments: &[Node<'_>]) -> bool {
    let has_placeholder = arguments
        .iter()
        .any(|argument| matches!(argument, Node::Argument(argument) if is_placeholder(argument)));
    let first_class_callable = matches!(
        arguments,
        [Node::Argument(argument)] if argument.placeholder_tkn.is_none() && argument.variadic_tkn.is_some()
            && argument.expr.is_none() && argument.name.is_none()
    );
    has_placeholder && !first_class_callable
}

/// Names a variable for each placeholder, after the callee parameter it stands for, unique in the call.
fn placeholders(call: &Node<'_>, arguments: &[Node<'_>], parameters: &[CalleeParameter]) -> Vec<Placeholder> {
    let mut used = used_names(call);
    let mut placeholders = Vec::new();
    let mut has_unpack = false;
    for (position, argument) in arguments.iter().enumerate() {
        let Node::Argument(argument) = argument else {
            continue;
        };
        let argument_name = identifier_name(argument.name.as_ref());
        if !is_placeholder(argument) {
            if argument_name.is_none() && argument.variadic_tkn.is_some() {
                has_unpack = true;
            }
            continue;
        }
        if argument.placeholder_tkn.is_none() {
            let name = unique_name("args", &used);
            used.insert(name.clone());
            placeholders.push(Placeholder {
                position,
                name,
                by_reference: false,
            });
            continue;
        }
        let parameter = match argument_name {
            Some(name) => parameters.iter().find(|parameter| parameter.name == name),
            None if has_unpack => None,
            None => parameters.get(position),
        };
        let preferred = match (argument_name, parameter) {
            (Some(name), _) => name.to_string(),
            (None, Some(parameter)) if !parameter.variadic => parameter.name.clone(),
            _ => format!("arg{}", placeholders.len() + 1),
        };
        let name = unique_name(&preferred, &used);
        used.insert(name.clone());
        placeholders.push(Placeholder {
            position,
            name,
            by_reference: parameter.is_some_and(|parameter| parameter.by_reference),
        });
    }
    placeholders
}

/// The names of the variables a call reads, `this` included.
fn used_names(call: &Node<'_>) -> HashSet<String> {
    let mut used = HashSet::from(["this".to_string()]);
    inspect(call, &mut |node| {
        if let Node::ExprVariable(variable) = node
            && let Some(name) = identifier_name(variable.name.as_ref())
        {
            used.insert(name.strip_prefix('$').unwrap_or(name).to_string());
        }
        true
    });
    used
}

fn unique_name(name: &str, used: &HashSet<String>) -> String {
    let mut unique = name.to_string();
    let mut suffix = 2;
    while used.contains(&unique) {
        unique = format!("{name}{suffix}");
        suffix += 1;
    }
    unique
}

/// The parameters of the function or method a call reaches: a same-file function or class method, or a native
/// function.
fn callee_parameters<'t, 'a>(
    call: &Node<'a>,
    class: Option<&'t StmtClass<'a>>,
    declarations: Option<&Declarations<'t, 'a>>,
) -> Option<Vec<CalleeParameter>> {
    match call {
        Node::ExprFunctionCall(call) => {
            let function = call.function.as_ref();
            if let Some(name) = samefile::unqualified_name(function)
                && let Some(declared) = declarations.and_then(|found| found.functions.get(&name.to_lowercase()))
            {
                return declared_parameters(declared.params.as_deref().unwrap_or_default());
            }
            let part = single_name_part(function)?;
            let parameters = nativefunction::parameters(text(part.value))?;
            Some(
                parameters
                    .into_iter()
                    .map(|parameter| CalleeParameter {
                        name: parameter.name.to_string(),
                        by_reference: parameter.by_reference,
                        variadic: parameter.variadic,
                    })
                    .collect(),
            )
        }
        Node::ExprMethodCall(call) => {
            if !samefile::is_this(call.var.as_ref()) {
                return None;
            }
            let method = samefile::find_method(class, identifier_name(call.method.as_ref())?)?;
            declared_parameters(method.params.as_deref().unwrap_or_default())
        }
        Node::ExprStaticCall(call) => {
            let class_name = samefile::unqualified_name(call.class.as_ref()).or_else(|| match &call.class {
                Some(Node::Identifier(identifier)) => Some(text(identifier.value)),
                _ => None,
            })?;
            let target = match class_name.to_lowercase().as_str() {
                "self" | "static" => class,
                "parent" => None,
                lowercase => declarations.and_then(|found| found.classes.get(lowercase).copied()),
            };
            let method = samefile::find_method(target, identifier_name(call.call.as_ref())?)?;
            declared_parameters(method.params.as_deref().unwrap_or_default())
        }
        _ => None,
    }
}

fn declared_parameters(params: &[Node<'_>]) -> Option<Vec<CalleeParameter>> {
    params
        .iter()
        .map(|param| {
            let Node::Parameter(param) = param else {
                return None;
            };
            let Some(Node::ExprVariable(variable)) = &param.var else {
                return None;
            };
            let name = identifier_name(variable.name.as_ref())?;
            Some(CalleeParameter {
                name: name.strip_prefix('$').unwrap_or(name).to_string(),
                by_reference: param.ampersand_tkn.is_some(),
                variadic: param.variadic_tkn.is_some(),
            })
        })
        .collect()
}

fn call_arguments_mut<'s, 'a>(node: &'s mut Node<'a>) -> Option<&'s mut ArenaVec<'a, Node<'a>>> {
    match node {
        Node::ExprFunctionCall(call) => call.args.as_mut(),
        Node::ExprMethodCall(call) => call.args.as_mut(),
        Node::ExprStaticCall(call) => call.args.as_mut(),
        _ => None,
    }
}

/// Fills the placeholders of the call with variables, positional arguments before named ones, and wraps the call
/// in an arrow function taking those variables.
fn arrow_function<'a>(arena: &'a Arena, call: &mut Node<'a>, plan: &Plan) -> Node<'a> {
    let trivia = leading_token(call).and_then(|leading| leading.free_floating);
    set_leading_trivia(arena, call, tokens::whitespace(arena, " "));

    let mut params = ArenaVec::new_in(arena);
    let mut separators = ArenaVec::new_in(arena);
    if let Some(arguments) = call_arguments_mut(call) {
        for placeholder in &plan.placeholders {
            let Some(Node::Argument(argument)) = arguments.get_mut(placeholder.position) else {
                continue;
            };
            let variadic = argument.placeholder_tkn.is_none();
            fill_placeholder(arena, argument, &placeholder.name);
            if !params.is_empty() {
                separators.push(tokens::char_token(arena, b','));
            }
            params.push(parameter(
                arena,
                &placeholder.name,
                placeholder.by_reference,
                variadic,
                !params.is_empty(),
            ));
        }
        put_named_last(arena, arguments);
    }

    let arrow_function = ExprArrowFunction {
        fn_tkn: Some(tokens::with_trivia(
            arena,
            tokens::token(arena, TokenId::T_FN, "fn"),
            trivia,
        )),
        open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
        params: Some(params),
        separator_tkns: (!separators.is_empty()).then_some(separators),
        close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
        double_arrow_tkn: Some(tokens::with_trivia(
            arena,
            tokens::token(arena, TokenId::T_DOUBLE_ARROW, "=>"),
            tokens::whitespace(arena, " "),
        )),
        expr: Some(std::mem::replace(call, ExprVariable::default().node(arena))),
        ..Default::default()
    }
    .node(arena);
    if plan.wrap {
        return precedence::wrap(arena, arrow_function);
    }
    arrow_function
}

/// Puts the variable in place of a `?` or `...` placeholder, which keeps its trivia.
fn fill_placeholder<'a>(arena: &'a Arena, argument: &mut Argument<'a>, name: &str) {
    let mut value = variable(arena, &format!("${name}"));
    match argument.placeholder_tkn.take() {
        Some(placeholder) => set_leading_trivia(arena, &mut value, placeholder.free_floating),
        None => set_leading_trivia(arena, &mut value, None),
    }
    argument.expr = Some(value);
}

/// An argument unpacking must precede the named arguments, so those move to the end; each slot keeps its trivia.
fn put_named_last<'a>(arena: &'a Arena, arguments: &mut ArenaVec<'a, Node<'a>>) {
    let is_named = |argument: &Node<'_>| matches!(argument, Node::Argument(argument) if argument.name.is_some());
    if !arguments
        .iter()
        .skip_while(|argument| !is_named(argument))
        .any(|argument| !is_named(argument))
    {
        return;
    }
    let trivia: Vec<Option<&'a [Token<'a>]>> = arguments
        .iter()
        .map(|argument| leading_token(argument).and_then(|leading| leading.free_floating))
        .collect();
    let taken: Vec<Node<'a>> = arguments.drain(..).collect();
    let (named, positional): (Vec<Node<'a>>, Vec<Node<'a>>) =
        taken.into_iter().partition(|argument| is_named(argument));
    for (mut argument, slot_trivia) in positional.into_iter().chain(named).zip(trivia) {
        set_leading_trivia(arena, &mut argument, slot_trivia);
        arguments.push(argument);
    }
}

fn parameter<'a>(arena: &'a Arena, name: &str, by_reference: bool, variadic: bool, spaced: bool) -> Node<'a> {
    let mut node = Parameter {
        ampersand_tkn: by_reference.then(|| tokens::char_token(arena, b'&')),
        variadic_tkn: variadic.then(|| tokens::token(arena, TokenId::T_ELLIPSIS, "...")),
        var: Some(variable(arena, &format!("${name}"))),
        ..Default::default()
    }
    .node(arena);
    if spaced {
        set_leading_trivia(arena, &mut node, tokens::whitespace(arena, " "));
    }
    node
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradePartialFunctionApplication;
    use rustor_base::testing::assert_rule_as;

    const NAMESPACE: &str = "namespace Rector\\Tests\\DowngradePhp86\\Rector\\CallLike\\DowngradePartialFunctionApplicationRector\\Fixture;";

    fn check(source: &str, expected: &str) {
        let wrap = |body: &str| format!("<?php\n\n{NAMESPACE}\n\n{body}\n\n?>\n");
        assert_rule_as(
            &DowngradePartialFunctionApplication,
            Version::new(8, 6),
            &wrap(source),
            &wrap(expected),
        );
    }

    fn skip(source: &str) {
        check(source, source);
    }

    #[test]
    fn as_argument() {
        check(
            "$result = array_map(str_replace('a', 'b', ?), ['abc']);",
            "$result = array_map(fn($subject) => str_replace('a', 'b', $subject), ['abc']);",
        );
    }

    #[test]
    fn by_reference() {
        check(
            "$matcher = preg_match('/a/', 'abc', ?);",
            "$matcher = (fn(&$matches) => preg_match('/a/', 'abc', $matches));",
        );
    }

    #[test]
    fn dynamic_call() {
        check(
            "function run($callable, $object, $method)
{
    $first = $callable(1, ?);
    $second = $object->$method(?, 2);
    $third = $object->unknown(?, ...);
}",
            "function run($callable, $object, $method)
{
    $first = (fn($arg1) => $callable(1, $arg1));
    $second = (fn($arg1) => $object->$method($arg1, 2));
    $third = (fn($arg1, ...$args) => $object->unknown($arg1, ...$args));
}",
        );
    }

    #[test]
    fn fixture() {
        check(
            "$replace = str_replace('a', 'b', ?);",
            "$replace = (fn($subject) => str_replace('a', 'b', $subject));",
        );
    }

    #[test]
    fn method_call() {
        let class = |run: &str| {
            format!(
                "final class MethodCall
{{
    public function run()
    {{
{run}
    }}

    public function format(string $value, int $decimals): string
    {{
        return $value;
    }}

    public static function create(string $name, int $age): self
    {{
        return new self();
    }}
}}"
            )
        };
        check(
            &class("        $callback = $this->format(?, 2);\n        $static = self::create('a', ?);"),
            &class(
                "        $callback = (fn($value) => $this->format($value, 2));\n        $static = (fn($age) => self::create('a', $age));",
            ),
        );
    }

    #[test]
    fn multiple_placeholders() {
        check(
            "$replace = str_replace(?, 'b', ?);",
            "$replace = (fn($search, $subject) => str_replace($search, 'b', $subject));",
        );
    }

    #[test]
    fn name_conflict() {
        check(
            "$subject = 'a';\n$replace = str_replace($subject, 'b', ?);",
            "$subject = 'a';\n$replace = (fn($subject2) => str_replace($subject, 'b', $subject2));",
        );
    }

    #[test]
    fn named_placeholder() {
        check(
            "$replace = str_replace(subject: ?, search: ?, replace: 'b');",
            "$replace = (fn($subject, $search) => str_replace(subject: $subject, search: $search, replace: 'b'));",
        );
    }

    #[test]
    fn nested() {
        check(
            "$callback = str_replace(?, 'b', strtoupper(?));",
            "$callback = (fn($search) => str_replace($search, 'b', fn($string) => strtoupper($string)));",
        );
    }

    #[test]
    fn skip_already_arrow_function() {
        skip("$replace = fn($subject) => str_replace('a', 'b', $subject);");
    }

    #[test]
    fn skip_first_class_callable() {
        skip("$callback = strlen(...);");
    }

    #[test]
    fn skip_regular_call() {
        skip("$length = strlen('abc');");
    }

    #[test]
    fn unknown_function() {
        check(
            "$callback = unknown_function(1, ?, ?);",
            "$callback = (fn($arg1, $arg2) => unknown_function(1, $arg1, $arg2));",
        );
    }

    #[test]
    fn variadic_placeholder() {
        check(
            "$replace = str_replace('a', ?, ...);",
            "$replace = (fn($replace, ...$args) => str_replace('a', $replace, ...$args));",
        );
    }

    #[test]
    fn variadic_with_named_arg() {
        check(
            "$replace = str_replace(?, replace: 'b', ...);",
            "$replace = (fn($search, ...$args) => str_replace($search, ...$args, replace: 'b'));",
        );
    }
}
