//! Guards a get_class() call passed null, which PHP 7.2 no longer accepts, with a null check falling back to
//! self::class - the class get_class(null) used to report from inside a class.
//!
//! Only a `null` literal, a variable assigned one and never written again, or a variable whose assignment
//! carries a nullable `@var` tag counts. As in Rector, only calls inside a class are guarded, and a class
//! stops being scanned at its first ternary, which may already be such a guard.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{
    Arena, ExprBinaryNotIdentical, ExprClassConstFetch, ExprConstFetch, ExprFunctionCall, ExprTernary, ExprVariable,
    IntoNode, Name, Node, Vec as ArenaVec,
};
use php_parser::token::TokenId;
use php_parser::version::Version;
use php_parser::visitor::walk::for_each_child;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::literalvariable;
use rustor_base::rule::internal::nodeutil::{self, identifier_name};
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::nullargument;
use rustor_base::rule::internal::precedence;
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::variablescope;

/// Rewrites `get_class($value)` to `$value !== null ? get_class($value) : self::class`.
#[derive(Default)]
pub struct GetClassOnNull {
    pub php_version: Option<Version>,
}

impl GetClassOnNull {
    pub fn new(php_version: Option<Version>) -> Self {
        GetClassOnNull { php_version }
    }
}

impl Rule for GetClassOnNull {
    fn name(&self) -> &'static str {
        "get-class-on-null"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["get_class"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 2)))
        {
            return false;
        }
        let mut guarded = guarded_calls(root);
        if guarded.is_empty() {
            return false;
        }
        let arena = context.arena;
        nodewalk::replace(root, &mut |node| {
            let Node::ExprFunctionCall(call) = node else {
                return None;
            };
            // the walk reaches the call again inside its guard
            let wrap = guarded.remove(&address(call))?;
            let argument = match call.args.as_deref() {
                Some([Node::Argument(argument)]) => argument.expr.as_ref()?,
                _ => return None,
            };
            let mut checked = nodewalk::clone(arena, argument);
            let call_trivia = nodewalk::leading_token(node).and_then(|leading| leading.free_floating);
            nodewalk::set_leading_trivia(arena, &mut checked, call_trivia);
            let mut call_node = std::mem::replace(node, ExprVariable::default().node(arena));
            nodewalk::set_leading_trivia(arena, &mut call_node, spaced(arena));
            let ternary = guard(arena, checked, call_node);
            Some(if wrap {
                precedence::wrap(arena, ternary)
            } else {
                ternary
            })
        });
        true
    }
}

fn address(call: &ExprFunctionCall<'_>) -> usize {
    std::ptr::from_ref(call) as usize
}

/// The get_class() calls to guard, by address, each with whether its guard needs brackets.
fn guarded_calls(root: &Node<'_>) -> HashMap<usize, bool> {
    let null_variables: HashSet<usize> = nullargument::variables(root, "get_class", 1, 0).into_keys().collect();
    let nullable_variables = doc_nullable_variables(root);
    let mut guarded = HashMap::new();
    nodewalk::inspect(root, &mut |node| {
        if matches!(node, Node::StmtClass(_)) {
            let mut stopped = false;
            visit_class(node, &null_variables, &nullable_variables, &mut guarded, &mut stopped);
        }
        true
    });
    guarded
}

/// Walks the descendants of node in order until the first ternary, picking the calls to guard.
fn visit_class(
    node: &Node<'_>,
    null_variables: &HashSet<usize>,
    nullable_variables: &HashSet<usize>,
    guarded: &mut HashMap<usize, bool>,
    stopped: &mut bool,
) {
    for_each_child(node, &mut |child| {
        if *stopped {
            return;
        }
        if matches!(child, Node::ExprTernary(_)) {
            *stopped = true;
            return;
        }
        if let Some(call) = funccall::named(child, "get_class", 1)
            && !guarded.contains_key(&address(call))
            && let Some([Node::Argument(argument)]) = call.args.as_deref()
            && let Some(expr) = argument.expr.as_ref()
        {
            let is_null = nullargument::is_null(expr)
                || matches!(expr, Node::ExprVariable(variable) if {
                    let key = literalvariable::address(variable);
                    null_variables.contains(&key) || nullable_variables.contains(&key)
                });
            if is_null {
                guarded.insert(address(call), precedence::needs_brackets(node, precedence::TERNARY));
            }
        }
        visit_class(child, null_variables, nullable_variables, guarded, stopped);
    });
}

/// Builds `<checked> !== null ? <call> : self::class`.
fn guard<'a>(arena: &'a Arena, checked: Node<'a>, call: Node<'a>) -> Node<'a> {
    let null_fetch = ExprConstFetch {
        r#const: Some(name(arena, "null")),
        ..Default::default()
    }
    .node(arena);
    let not_identical = tokens::token(arena, TokenId::T_IS_NOT_IDENTICAL, "!==");
    let condition = ExprBinaryNotIdentical {
        left: Some(checked),
        op_tkn: Some(tokens::with_trivia(arena, not_identical, spaced(arena))),
        right: Some(null_fetch),
        ..Default::default()
    }
    .node(arena);
    let self_class = ExprClassConstFetch {
        class: Some(name(arena, "self")),
        double_colon_tkn: Some(tokens::token(arena, TokenId::T_PAAMAYIM_NEKUDOTAYIM, "::")),
        r#const: Some(nodeutil::identifier(arena, TokenId::T_CLASS, "class")),
        ..Default::default()
    }
    .node(arena);
    ExprTernary {
        cond: Some(condition),
        question_tkn: Some(tokens::with_trivia(
            arena,
            tokens::char_token(arena, b'?'),
            spaced(arena),
        )),
        if_true: Some(call),
        colon_tkn: Some(tokens::with_trivia(
            arena,
            tokens::char_token(arena, b':'),
            spaced(arena),
        )),
        if_false: Some(self_class),
        ..Default::default()
    }
    .node(arena)
}

/// A one-part name led by a space.
fn name<'a>(arena: &'a Arena, value: &str) -> Node<'a> {
    let mut parts = ArenaVec::new_in(arena);
    parts.push(nodeutil::name_part(arena, value, spaced(arena)));
    Name {
        parts: Some(parts),
        ..Default::default()
    }
    .node(arena)
}

fn spaced(arena: &Arena) -> tokens::Trivia<'_> {
    tokens::whitespace(arena, " ")
}

/// The variables, by address, passed to get_class() after a `/** @var T|null $name */ $name = ...;`
/// statement of the same method body, in the statements up to the first one mentioning the variable any
/// other way.
fn doc_nullable_variables(root: &Node<'_>) -> HashSet<usize> {
    let mut nullable = HashSet::new();
    nodewalk::inspect(root, &mut |node| {
        if let Node::StmtClassMethod(method) = node
            && let Some(Node::StmtStmtList(list)) = method.stmt.as_ref()
        {
            collect_nullable(list.stmts.as_deref().unwrap_or_default(), &mut nullable);
        }
        true
    });
    nullable
}

fn collect_nullable(statements: &[Node<'_>], nullable: &mut HashSet<usize>) {
    for (index, statement) in statements.iter().enumerate() {
        let Some(name) = nullable_assignment(statement) else {
            continue;
        };
        for later in &statements[index + 1..] {
            let reads = get_class_reads(later, name);
            if variablescope::count_variable(later, name) != reads.len() {
                break;
            }
            nullable.extend(reads.into_iter().map(literalvariable::address));
        }
    }
}

/// Matches a `$name = ...;` statement whose doc comment declares `$name` with a type including null.
fn nullable_assignment<'a>(statement: &Node<'a>) -> Option<&'a str> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = expression.expr.as_ref() else {
        return None;
    };
    let Some(Node::ExprVariable(variable)) = assign.var.as_ref() else {
        return None;
    };
    let name = identifier_name(variable.name.as_ref())?;
    let (_, comment) = docblock::doc_comment(nodewalk::leading_token(statement))?;
    comment
        .split('\n')
        .filter_map(docblock::parse_tag_line)
        .any(|tag| {
            tag.name == "@var"
                && tag.variable_name() == name
                && docblock::type_members(&tag.r#type)
                    .iter()
                    .any(|member| member == "null")
        })
        .then_some(name)
}

/// The variables of the given name passed to get_class() in the statement, outside nested functions and
/// classes.
fn get_class_reads<'t, 'a>(statement: &'t Node<'a>, name: &str) -> std::vec::Vec<&'t ExprVariable<'a>> {
    let mut reads = std::vec::Vec::new();
    nodewalk::inspect(statement, &mut |node| {
        if matches!(
            node,
            Node::ExprClosure(_)
                | Node::ExprArrowFunction(_)
                | Node::StmtFunction(_)
                | Node::StmtClass(_)
                | Node::StmtInterface(_)
                | Node::StmtTrait(_)
                | Node::StmtEnum(_)
        ) {
            return false;
        }
        if let Some(call) = funccall::named(node, "get_class", 1)
            && let Some([Node::Argument(argument)]) = call.args.as_deref()
            && let Some(Node::ExprVariable(variable)) = argument.expr.as_ref()
            && identifier_name(variable.name.as_ref()) == Some(name)
        {
            reads.push(&**variable);
        }
        true
    });
    reads
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&GetClassOnNull::default(), source, expected);
    }

    #[test]
    fn guards_a_variable_holding_null() {
        check(
            "<?php class Some { public function run() { $value = null; $class = get_class($value); } }",
            "<?php class Some { public function run() { $value = null; $class = $value !== null ? get_class($value) : self::class; } }",
        );
    }

    #[test]
    fn guards_a_null_literal() {
        check(
            "<?php class Some { public function run() { return get_class(null); } }",
            "<?php class Some { public function run() { return null !== null ? get_class(null) : self::class; } }",
        );
    }

    #[test]
    fn parenthesizes_the_guard_inside_a_concatenation() {
        check(
            "<?php class Some { public function run() { $value = null; return 'class ' . get_class($value); } }",
            "<?php class Some { public function run() { $value = null; return 'class ' . ($value !== null ? get_class($value) : self::class); } }",
        );
    }

    #[test]
    fn guards_several_calls() {
        check(
            "<?php class Some { public function run() { get_class(null); get_class(null); } }",
            "<?php class Some { public function run() { null !== null ? get_class(null) : self::class; null !== null ? get_class(null) : self::class; } }",
        );
    }

    #[test]
    fn keeps_a_reassigned_variable() {
        let source = "<?php class Some { public function run() { $value = null; $value = new Foo(); return get_class($value); } }";
        check(source, source);
    }

    #[test]
    fn guards_a_variable_whose_assignment_declares_a_nullable_var() {
        check(
            "<?php class Some { public function run() {\n/** @var null|string $value */\n$value = foo(); return get_class($value); } }",
            "<?php class Some { public function run() {\n/** @var null|string $value */\n$value = foo(); return $value !== null ? get_class($value) : self::class; } }",
        );
    }

    #[test]
    fn keeps_a_variable_reassigned_after_a_nullable_var() {
        let source = "<?php class Some { public function run() {\n/** @var ?string $value */\n$value = foo(); $value = 'x'; return get_class($value); } }";
        check(source, source);
    }

    #[test]
    fn keeps_an_unknown_argument() {
        let source = "<?php class Some { public function run(?object $value) { return get_class($value); } }";
        check(source, source);
    }

    #[test]
    fn stops_at_the_first_ternary_of_a_class() {
        let source =
            "<?php class Some { public function run($value) { $a = $value ? 1 : 2; return get_class(null); } }";
        check(source, source);
    }

    #[test]
    fn keeps_a_call_outside_a_class() {
        let source = "<?php function run() { get_class(null); }";
        check(source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php class Some { public function run() { return get_class(null); } }";
        assert_rule(&GetClassOnNull::new(Some(Version::new(7, 1))), source, source);
    }
}
