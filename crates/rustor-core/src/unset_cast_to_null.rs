//! Removes the `(unset)` cast, which always evaluates to null, a port of
//! Rector's UnsetCastRector: `$value = (unset) $value` becomes `unset($value)`,
//! a cast standing as a whole statement is removed, and any other cast becomes
//! the `null` literal.

use php_parser::ast::{Arena, ExprAssign, ExprConstFetch, IntoNode, Name, Node, Vec};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodeutil::name_part;
use rustor_base::rule::internal::nodewalk::{
    leading_token, remove_statements, replace, rewrite_statements, set_leading_trivia, token_text,
};

/// Replaces the `(unset)` cast with `null`.
#[derive(Default)]
pub struct UnsetCastToNull {
    pub php_version: Option<Version>,
}

impl UnsetCastToNull {
    pub fn new(php_version: Option<Version>) -> Self {
        UnsetCastToNull { php_version }
    }
}

impl Rule for UnsetCastToNull {
    fn name(&self) -> &'static str {
        "unset-cast-to-null"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["unset"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 2)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        rewrite_statements(root, &mut |statements| {
            changed |= statements.iter().any(is_cast_statement);
            remove_statements(arena, statements, &mut is_cast_statement);
        });
        replace(root, &mut |node| {
            let replaced = match node {
                Node::ExprAssign(assign) => as_unset_call(arena, assign),
                Node::ExprCastUnset(cast) if cast.expr.is_some() => Some(null_fetch(arena, cast.cast_tkn)),
                _ => None,
            };
            changed |= replaced.is_some();
            replaced
        });
        changed
    }
}

/// Turns `$value = (unset) $value` into `unset($value)`.
fn as_unset_call<'a>(arena: &'a Arena, assign: &mut ExprAssign<'a>) -> Option<Node<'a>> {
    let Some(Node::ExprCastUnset(cast)) = &assign.expr else {
        return None;
    };
    let operand = cast.expr.as_ref()?;
    let variable = assign.var.as_ref()?;
    if token_text(variable) != token_text(operand) {
        return None;
    }
    let trivia = leading_token(variable).and_then(|leading| leading.free_floating);
    let mut variable = assign.var.take()?;
    set_leading_trivia(arena, &mut variable, None);
    let mut call = funccall::new(arena, "unset", vec![variable]);
    set_leading_trivia(arena, &mut call, trivia);
    Some(call)
}

/// The `null` constant a cast collapses to. The whole expression's leading
/// whitespace and comments hang on the cast token, so they move onto it.
fn null_fetch<'a>(arena: &'a Arena, cast: Option<&'a php_parser::token::Token<'a>>) -> Node<'a> {
    let trivia = cast.and_then(|cast| cast.free_floating);
    let mut parts = Vec::new_in(arena);
    parts.push(name_part(arena, "null", trivia));
    ExprConstFetch {
        r#const: Some(
            Name {
                parts: Some(parts),
                ..Default::default()
            }
            .node(arena),
        ),
        ..Default::default()
    }
    .node(arena)
}

/// Whether a statement is a lone `(unset)` cast, computing a value nobody reads.
fn is_cast_statement(statement: &Node<'_>) -> bool {
    matches!(statement, Node::StmtExpression(expression) if matches!(expression.expr, Some(Node::ExprCastUnset(_))))
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::{Config, parse};

    use super::UnsetCastToNull;
    use rustor_base::rector::{FileContext, Rule};
    use rustor_base::testing::print;

    fn apply_and_print(rule: &UnsetCastToNull, source: &str, version: Version) -> String {
        let arena = Arena::new();
        let result = parse(&arena, source.as_bytes(), Config { version: Some(version) }).expect("supported version");
        assert!(result.errors.is_empty(), "parse errors: {:?}", result.errors);
        let mut root = result.root.expect("root node");
        let context = FileContext::new(&arena, &mut root);
        let before = print(&root);
        let changed = rule.apply(&mut root, &context);
        let after = print(&root);
        assert!(
            changed || before == after,
            "rule changed the tree but reported no change"
        );
        after
    }

    fn check(source: &str, expected: &str) {
        let actual = apply_and_print(&UnsetCastToNull::default(), source, Version::new(7, 4));
        assert_eq!(actual, expected, "\nexpected:\n{expected}\n\ngot:\n{actual}");
    }

    #[test]
    fn rewrites_a_cast_of_a_variable() {
        check("<?php $value = (unset) $other;", "<?php $value = null;");
    }

    #[test]
    fn unsets_the_assigned_variable_itself() {
        check("<?php $value = (unset) $value;", "<?php unset($value);");
    }

    #[test]
    fn rewrites_a_cast_of_a_property_fetch() {
        check("<?php $value = (unset) $this->handler;", "<?php $value = null;");
    }

    #[test]
    fn rewrites_a_cast_of_a_subscript() {
        check("<?php $value = (unset) $row['name'];", "<?php $value = null;");
    }

    #[test]
    fn rewrites_a_cast_of_a_constant() {
        check("<?php $value = (unset) SOME_LIMIT;", "<?php $value = null;");
    }

    #[test]
    fn rewrites_a_cast_of_a_literal() {
        check("<?php $value = (unset) 'text';", "<?php $value = null;");
    }

    #[test]
    fn rewrites_a_cast_written_without_a_space() {
        check("<?php $value = (unset)$other;", "<?php $value = null;");
    }

    #[test]
    fn rewrites_a_cast_written_in_mixed_case() {
        check("<?php $value = (UnSet) $other;", "<?php $value = null;");
    }

    #[test]
    fn rewrites_a_cast_spelled_with_inner_spaces() {
        check("<?php $value = ( unset ) $other;", "<?php $value = null;");
    }

    #[test]
    fn rewrites_a_cast_in_a_return() {
        check(
            "<?php\nfunction reset($value)\n{\n    return (unset) $value;\n}",
            "<?php\nfunction reset($value)\n{\n    return null;\n}",
        );
    }

    #[test]
    fn rewrites_a_cast_in_an_array_item() {
        check(
            "<?php $values = [(unset) $first, 'second'];",
            "<?php $values = [null, 'second'];",
        );
    }

    #[test]
    fn rewrites_a_cast_in_a_call_argument() {
        check(
            "<?php $result = handle((unset) $value);",
            "<?php $result = handle(null);",
        );
    }

    #[test]
    fn rewrites_both_casts_of_a_comparison() {
        check(
            "<?php $same = (unset) $first === (unset) $second;",
            "<?php $same = null === null;",
        );
    }

    #[test]
    fn keeps_the_indentation_of_the_statement() {
        check(
            "<?php\nif ($ok) {\n    $value = (unset) $other;\n}",
            "<?php\nif ($ok) {\n    $value = null;\n}",
        );
    }

    #[test]
    fn keeps_a_comment_written_before_the_cast() {
        check(
            "<?php $value = /* gone */ (unset) $other;",
            "<?php $value = /* gone */ null;",
        );
    }

    #[test]
    fn rewrites_a_cast_of_a_pure_built_in_call() {
        check("<?php $value = (unset) strlen('hi');", "<?php $value = null;");
    }

    #[test]
    fn rewrites_a_cast_of_a_user_function_call() {
        check("<?php $value = (unset) reset_all();", "<?php $value = null;");
    }

    #[test]
    fn removes_a_pure_cast_standing_as_a_whole_statement() {
        check(
            "<?php\nfunction run($value)\n{\n    (unset) strlen('hi');\n\n    $value = 1;\n}",
            "<?php\nfunction run($value)\n{\n    $value = 1;\n}",
        );
    }

    #[test]
    fn removes_an_impure_cast_standing_as_a_whole_statement() {
        check(
            "<?php\nfunction run($value)\n{\n    (unset) reset_all();\n\n    $value = 1;\n}",
            "<?php\nfunction run($value)\n{\n    $value = 1;\n}",
        );
    }

    #[test]
    fn rewrites_a_cast_of_a_method_call() {
        check("<?php $value = (unset) $this->reset();", "<?php $value = null;");
    }

    #[test]
    fn rewrites_a_cast_of_a_new_expression() {
        check("<?php $value = (unset) new Handler();", "<?php $value = null;");
    }

    #[test]
    fn rewrites_a_cast_of_an_increment() {
        check("<?php $value = (unset) $count++;", "<?php $value = null;");
    }

    #[test]
    fn rewrites_a_cast_of_a_call_subscript() {
        check("<?php $value = (unset) rows()['name'];", "<?php $value = null;");
    }

    #[test]
    fn rewrites_a_cast_commented_on_its_operand() {
        check(
            "<?php $value = (unset) /* the other one */ $other;",
            "<?php $value = null;",
        );
    }

    #[test]
    fn leaves_another_cast_untouched() {
        check("<?php $value = (int) $other;", "<?php $value = (int) $other;");
    }

    #[test]
    fn leaves_an_unset_call_untouched() {
        check("<?php unset($value);", "<?php unset($value);");
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php $value = (unset) $other;";
        let actual = apply_and_print(
            &UnsetCastToNull::new(Some(Version::new(7, 1))),
            source,
            Version::new(7, 1),
        );
        assert_eq!(actual, source);
    }

    /// What the rule prints has to be readable again by the PHP 8.0 parser,
    /// since the point of the rewrite is code that no longer spells a removed
    /// cast.
    #[test]
    fn rewrite_parses() {
        let sources = [
            "<?php $value = (unset) $other;",
            "<?php $value = (unset) $this->handler;",
            "<?php $value = (unset) $row['name'];",
            "<?php $values = [(unset) $first, 'second'];",
            "<?php\nfunction reset($value)\n{\n    return (unset) $value;\n}",
        ];
        for source in sources {
            let rewritten = apply_and_print(&UnsetCastToNull::default(), source, Version::new(7, 4));
            let arena = Arena::new();
            let result = parse(
                &arena,
                rewritten.as_bytes(),
                Config {
                    version: Some(Version::new(8, 0)),
                },
            )
            .expect("supported version");
            assert!(result.errors.is_empty(), "rewritten source does not parse: {rewritten}");
        }
    }
}
