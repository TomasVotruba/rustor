//! Moves a `new` parameter default, which PHP 8.1 added, into the body: the
//! default becomes `null` and the body opens with `$param ??= new Foo` - port
//! of Rector's DowngradeNewInInitializerRector.
//!
//! A promoted constructor parameter assigns the property instead, and every
//! typed constructor parameter rewritten turns nullable. An arrow function turns
//! into a closure first, capturing the variables it reads. As in Rector, a
//! readonly promoted parameter is left alone, since assigning it again in the
//! body fails: it is rewritten once downgrade-readonly-property dropped the
//! modifier. A method whose body was empty gets the signature layout Rector
//! prints for the method it rebuilt. Unlike Rector, an arrow function whose
//! captures reco cannot tell is left alone.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Arena, ExprArrowFunction, IntoNode, Node, Nullable, Parameter, StmtStmtList, Vec};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::walk::for_each_child;

use crate::downgrade_property_promotion::layout_signature;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::node_id;
use rustor_base::rule::internal::nodeutil::{identifier, identifier_name, name_text, text};
use rustor_base::rule::internal::nodewalk::{
    indentation, inspect, inspect_mut, leading_token, reindent, replace, set_leading_trivia,
};
use rustor_base::rule::internal::precedence::{COALESCE, level, wrap};
use rustor_base::rule::internal::snippet::{parse_expression, parse_statements, replacement};
use rustor_base::rule::internal::tokens;

const SUPERGLOBALS: [&str; 9] = [
    "GLOBALS", "_COOKIE", "_ENV", "_FILES", "_GET", "_POST", "_REQUEST", "_SERVER", "_SESSION",
];

/// Moves `new` parameter defaults into the function body.
#[derive(Default)]
pub struct DowngradeNewInInitializer;

impl Rule for DowngradeNewInInitializer {
    fn name(&self) -> &'static str {
        "downgrade-new-in-initializer"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["new"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut indents = HashMap::new();
        line_indents(root, "", &mut indents);
        let mut changed = false;
        replace(root, &mut |node| {
            let Node::ExprArrowFunction(arrow) = node else {
                return None;
            };
            if !has_eligible_param(arrow.params.as_deref().unwrap_or_default()) {
                return None;
            }
            let indent = indents.get(&node_id(node)).cloned().unwrap_or_default();
            let leading = leading_token(node).and_then(|leading| leading.free_floating);
            let Node::ExprArrowFunction(arrow) = node else {
                return None;
            };
            let mut closure = to_closure(arena, arrow, &indent)?;
            set_leading_trivia(arena, &mut closure, leading);
            indents.insert(node_id(&closure), indent);
            changed = true;
            Some(closure)
        });
        inspect_mut(root, &mut |node| {
            let indent = indents.get(&node_id(node)).cloned().unwrap_or_default();
            match node {
                Node::StmtClassMethod(function) => {
                    let is_constructor = identifier_name(function.name.as_ref())
                        .is_some_and(|name| name.eq_ignore_ascii_case("__construct"));
                    let was_empty =
                        matches!(function.stmt.as_ref(), Some(Node::StmtStmtList(list)) if is_empty_body(list));
                    let body = match function.stmt.as_mut() {
                        Some(Node::StmtStmtList(list)) => Some((&mut list.stmts, &mut list.close_curly_bracket_tkn)),
                        _ => None,
                    };
                    if replace_new_in_params(arena, &mut function.params, body, &indent, is_constructor) {
                        changed = true;
                        if was_empty {
                            layout_signature(arena, function, &indent);
                        }
                    }
                }
                Node::StmtFunction(function) => {
                    changed |= replace_new_in_params(
                        arena,
                        &mut function.params,
                        Some((&mut function.stmts, &mut function.close_curly_bracket_tkn)),
                        &indent,
                        false,
                    )
                }
                Node::ExprClosure(function) => {
                    changed |= replace_new_in_params(
                        arena,
                        &mut function.params,
                        Some((&mut function.stmts, &mut function.close_curly_bracket_tkn)),
                        &indent,
                        false,
                    )
                }
                _ => {}
            }
            true
        });
        changed
    }
}

/// Maps every function-like to the indentation of the line it starts on, by
/// node id: its own for a function or method, the enclosing statement's for a
/// closure or an arrow function.
fn line_indents(node: &Node<'_>, indent: &str, indents: &mut HashMap<usize, String>) {
    for_each_child(node, &mut |child| {
        if child.kind().starts_with("Stmt") {
            let child_indent = indentation(child);
            indents.insert(node_id(child), child_indent.clone());
            line_indents(child, &child_indent, indents);
            return;
        }
        if matches!(child, Node::ExprClosure(_) | Node::ExprArrowFunction(_)) {
            indents.insert(node_id(child), indent.to_string());
        }
        line_indents(child, indent, indents);
    });
}

/// Whether a method body holds no statement and no comment: Rector prints the whole method anew when it adds
/// the first statement.
fn is_empty_body(body: &StmtStmtList<'_>) -> bool {
    body.stmts.as_ref().is_none_or(|statements| statements.is_empty())
        && body.close_curly_bracket_tkn.is_some_and(|brace| {
            brace
                .free_floating
                .unwrap_or_default()
                .iter()
                .all(|trivia| trivia.id == TokenId::T_WHITESPACE)
        })
}

fn has_eligible_param(params: &[Node<'_>]) -> bool {
    params
        .iter()
        .any(|param| matches!(param, Node::Parameter(parameter) if is_eligible(parameter)))
}

/// Whether a parameter defaults to an expression holding a `new`, with no
/// intersection type and no `readonly`.
fn is_eligible(parameter: &Parameter<'_>) -> bool {
    let Some(default_value) = parameter.default_value.as_ref() else {
        return false;
    };
    if is_readonly(parameter) {
        return false;
    }
    if !matches!(parameter.var, Some(Node::ExprVariable(_))) || matches!(parameter.r#type, Some(Node::Intersection(_)))
    {
        return false;
    }
    let mut has_new = false;
    inspect(default_value, &mut |node| {
        if matches!(node, Node::ExprNew(_)) {
            has_new = true;
        }
        !has_new
    });
    has_new
}

fn is_readonly(parameter: &Parameter<'_>) -> bool {
    parameter
        .modifiers
        .iter()
        .flatten()
        .any(|modifier| identifier_name(Some(modifier)).is_some_and(|name| name.eq_ignore_ascii_case("readonly")))
}

type Body<'t, 'a> = (&'t mut Option<Vec<'a, Node<'a>>>, &'t mut Option<&'a Token<'a>>);

/// Moves the `new` defaults into the body, reporting false when it left the parameters alone.
fn replace_new_in_params<'a>(
    arena: &'a Arena,
    params: &mut Option<Vec<'a, Node<'a>>>,
    body: Option<Body<'_, 'a>>,
    indent: &str,
    is_constructor: bool,
) -> bool {
    let Some(params) = params.as_mut() else {
        return false;
    };
    let mut eligible = std::vec::Vec::new();
    for (index, param) in params.iter().enumerate() {
        let Node::Parameter(parameter) = param else {
            continue;
        };
        if !is_eligible(parameter) {
            continue;
        }
        eligible.push(index);
    }
    if eligible.is_empty() {
        return false;
    }

    let mut body_indent = format!("{indent}    ");
    if let Some((Some(statements), _)) = &body
        && let Some(first) = statements.first()
    {
        let first_indent = indentation(first);
        if !first_indent.is_empty() {
            body_indent = first_indent;
        }
    }

    let mut added = std::vec::Vec::new();
    for index in eligible {
        let Some(Node::Parameter(parameter)) = params.get_mut(index) else {
            continue;
        };
        let name = match parameter.var.as_ref() {
            Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()).unwrap_or_default(),
            _ => "",
        };
        let name = name.strip_prefix('$').unwrap_or(name).to_string();
        let Some(mut default_value) = parameter.default_value.take() else {
            continue;
        };
        let Some(null_value) = parse_expression(arena, "null") else {
            parameter.default_value = Some(default_value);
            return true;
        };
        parameter.default_value = Some(replacement(arena, null_value, &default_value));
        if is_constructor && let Some(type_node) = parameter.r#type.take() {
            parameter.r#type = Some(nullable(arena, type_node));
        }
        if body.is_none() {
            continue;
        }

        let has_modifiers = parameter
            .modifiers
            .as_ref()
            .is_some_and(|modifiers| !modifiers.is_empty());
        let code = if is_constructor && has_modifiers {
            format!("$this->{name} = ${name} ?? null;")
        } else {
            format!("${name} ??= null;")
        };
        let Some(mut parsed) = parse_statements(arena, &code) else {
            return true;
        };
        if parsed.len() != 1 {
            return true;
        }
        let Some(mut statement) = parsed.pop() else {
            return true;
        };
        reindent(arena, &mut default_value, indent, &body_indent);
        if leading_token(&default_value).is_some() {
            set_leading_trivia(arena, &mut default_value, tokens::whitespace(arena, " "));
        }
        if let Node::StmtExpression(expression) = &mut statement {
            match expression.expr.as_mut() {
                Some(Node::ExprAssignCoalesce(assign)) => assign.expr = Some(default_value),
                Some(Node::ExprAssign(assign)) => {
                    if let Some(Node::ExprBinaryCoalesce(coalesce)) = assign.expr.as_mut() {
                        if level(&default_value) < COALESCE {
                            default_value = wrap(arena, default_value);
                        }
                        coalesce.right = Some(default_value);
                    }
                }
                _ => {}
            }
        }
        if leading_token(&statement).is_some() {
            set_leading_trivia(
                arena,
                &mut statement,
                tokens::whitespace(arena, &format!("\n{body_indent}")),
            );
        }
        added.push(statement);
    }
    let Some((statements, close_brace)) = body else {
        return true;
    };
    let statements = statements.get_or_insert_with(|| Vec::new_in(arena));
    if statements.is_empty()
        && let Some(brace) = close_brace
        && !brace
            .free_floating
            .unwrap_or_default()
            .iter()
            .any(|trivia| trivia.bytes().contains(&b'\n'))
    {
        *brace = tokens::with_trivia(arena, brace, tokens::whitespace(arena, &format!("\n{indent}")));
    }
    let existing = std::mem::replace(statements, Vec::new_in(arena));
    statements.extend(added);
    statements.extend(existing);
    true
}

/// Widens a parameter type to accept null: `?Foo`, or `|null` added to a
/// union. `mixed` and an already nullable type stay as they are.
fn nullable<'a>(arena: &'a Arena, mut type_node: Node<'a>) -> Node<'a> {
    match &mut type_node {
        Node::Nullable(_) | Node::Intersection(_) => return type_node,
        Node::Union(union) => {
            if union
                .types
                .iter()
                .flatten()
                .any(|member| is_named(member, "null") || is_named(member, "mixed"))
            {
                return type_node;
            }
            union
                .separator_tkns
                .get_or_insert_with(|| Vec::new_in(arena))
                .push(tokens::char_token(arena, b'|'));
            union
                .types
                .get_or_insert_with(|| Vec::new_in(arena))
                .push(identifier(arena, TokenId::T_STRING, "null"));
            return type_node;
        }
        _ => {}
    }
    if is_named(&type_node, "mixed") || is_named(&type_node, "null") {
        return type_node;
    }
    let mut question = tokens::char_token(arena, b'?');
    if let Some(leading) = leading_token(&type_node) {
        question = tokens::with_trivia(arena, question, leading.free_floating);
        set_leading_trivia(arena, &mut type_node, None);
    }
    Nullable {
        question_tkn: Some(question),
        expr: Some(type_node),
        ..Default::default()
    }
    .node(arena)
}

fn is_named(type_node: &Node<'_>, name: &str) -> bool {
    match type_node {
        Node::Identifier(identifier) => text(identifier.value).eq_ignore_ascii_case(name),
        Node::Name(_) => name_text(type_node).eq_ignore_ascii_case(name),
        _ => false,
    }
}

/// Rewrites an arrow function as a closure returning its expression, capturing
/// by value every outer variable the expression reads.
fn to_closure<'a>(arena: &'a Arena, arrow: &mut ExprArrowFunction<'a>, indent: &str) -> Option<Node<'a>> {
    if arrow.attr_groups.as_ref().is_some_and(|groups| !groups.is_empty()) {
        return None;
    }
    let uses = captured_variables(arrow)?;
    let mut code = String::from(if arrow.static_tkn.is_some() {
        "static function "
    } else {
        "function "
    });
    if arrow.ampersand_tkn.is_some() {
        code.push('&');
    }
    code.push_str("()");
    if !uses.is_empty() {
        code.push_str(&format!(" use (${})", uses.join(", $")));
    }
    code.push_str(&format!(" {{\n{indent}    return null;\n{indent}}}"));
    let mut parsed = parse_expression(arena, &code)?;
    let Node::ExprClosure(closure) = &mut parsed else {
        return None;
    };
    let Some([Node::StmtReturn(return_statement)]) = closure.stmts.as_deref_mut() else {
        return None;
    };
    let mut expr = arrow.expr.take();
    if let Some(expr) = expr.as_mut()
        && leading_token(expr).is_some()
    {
        set_leading_trivia(arena, expr, tokens::whitespace(arena, " "));
    }
    return_statement.expr = expr;
    closure.params = arrow.params.take();
    closure.separator_tkns = arrow.separator_tkns.take();
    closure.colon_tkn = arrow.colon_tkn.take();
    closure.return_type = arrow.return_type.take();
    Some(parsed)
}

/// The outer variables an arrow function reads, in order, without `$`. None
/// when the body holds a nested function or a variable whose name is computed,
/// as reco cannot tell what those capture.
fn captured_variables(arrow: &ExprArrowFunction<'_>) -> Option<std::vec::Vec<String>> {
    let mut params: HashSet<&str> = HashSet::from(["this"]);
    for param in arrow.params.iter().flatten() {
        if let Node::Parameter(parameter) = param
            && let Some(Node::ExprVariable(variable)) = parameter.var.as_ref()
        {
            let name = identifier_name(variable.name.as_ref()).unwrap_or_default();
            params.insert(name.strip_prefix('$').unwrap_or(name));
        }
    }
    let mut seen = HashSet::new();
    let mut uses = std::vec::Vec::new();
    let mut ok = true;
    if let Some(expr) = arrow.expr.as_ref() {
        inspect(expr, &mut |node| {
            match node {
                Node::ExprClosure(_) | Node::ExprArrowFunction(_) => ok = false,
                Node::ExprVariable(variable) => {
                    let Some(name) = identifier_name(variable.name.as_ref()) else {
                        ok = false;
                        return false;
                    };
                    let name = name.strip_prefix('$').unwrap_or(name);
                    if !params.contains(name) && !seen.contains(name) && !SUPERGLOBALS.contains(&name) {
                        seen.insert(name.to_string());
                        uses.push(name.to_string());
                    }
                }
                _ => {}
            }
            ok
        });
    }
    ok.then_some(uses)
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeNewInInitializer;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeNewInInitializer, Version::new(8, 4), source, expected);
    }

    #[test]
    fn promoted_constructor_params() {
        check(
            "<?php

final class SomeClass
{
    public function __construct(public stdClass $o1 = new stdClass, public Foo|stdClass $o2 = new stdClass, public $o3 = new stdClass)
    {
        $o1->foo = 'bar';
    }
}",
            "<?php

final class SomeClass
{
    public function __construct(public ?stdClass $o1 = null, public Foo|stdClass|null $o2 = null, public $o3 = null)
    {
        $this->o1 = $o1 ?? new stdClass;
        $this->o2 = $o2 ?? new stdClass;
        $this->o3 = $o3 ?? new stdClass;
        $o1->foo = 'bar';
    }
}",
        );
    }

    #[test]
    fn promoted_multi_line_array_default() {
        check(
            "<?php

class NewInArray
{
    public function __construct(public array $property = [
        'a' => new stdClass()
    ])
    {
    }
}",
            "<?php

class NewInArray
{
    public function __construct(public ?array $property = null)
    {
        $this->property = $property ?? [
            'a' => new stdClass()
        ];
    }
}",
        );
    }

    #[test]
    fn method_function_and_abstract_method() {
        check(
            "<?php

interface MyInterface {
    public function myMethod(\\stdClass $instance = new \\stdClass());
}

function someFunc($arg, stdClass $obj = new stdClass)
{
    var_dump($arg);
}",
            "<?php

interface MyInterface {
    public function myMethod(\\stdClass $instance = null);
}

function someFunc($arg, stdClass $obj = null)
{
    $obj ??= new stdClass;
    var_dump($arg);
}",
        );
    }

    #[test]
    fn closure_and_arrow_function() {
        check(
            "<?php

$func = function(stdClass $obj = new stdClass, $arg = null) {
    var_dump($arg);
};
$arrow = fn (stdClass $obj = new stdClass) => [$obj, $outer];",
            "<?php

$func = function(stdClass $obj = null, $arg = null) {
    $obj ??= new stdClass;
    var_dump($arg);
};
$arrow = function (stdClass $obj = null) use ($outer) {
    $obj ??= new stdClass;
    return [$obj, $outer];
};",
        );
    }

    #[test]
    fn empty_body_gets_the_rebuilt_method_layout() {
        check(
            "<?php

class SomeClass
{
    public function __construct(
        /**
         * @readonly
         */
        private Logger $logger = new NullLogger(),
    ) {
    }
}",
            "<?php

class SomeClass
{
    public function __construct(
        /**
         * @readonly
         */
        private ?Logger $logger = null
    )
    {
        $this->logger = $logger ?? new NullLogger();
    }
}",
        );
    }

    #[test]
    fn readonly_promoted_param_stays_next_to_a_rewritten_one() {
        check(
            "<?php

final class SomeClass
{
    public function __construct(public readonly stdClass $kept = new stdClass, public stdClass $moved = new stdClass)
    {
    }
}",
            "<?php

final class SomeClass
{
    public function __construct(public readonly stdClass $kept = new stdClass, public ?stdClass $moved = null)
    {
        $this->moved = $moved ?? new stdClass;
    }
}",
        );
    }

    #[test]
    fn skip_readonly_promoted_and_plain_defaults() {
        let source = "<?php

final class SomeClass
{
    public function __construct(public readonly stdClass $obj = new stdClass, $value = 5)
    {
    }
}";
        check(source, source);
    }
}
