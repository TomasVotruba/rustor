//! Rewrites the static `ReflectionFunction::export()` call PHP 8.0 removed into
//! the `new` that replaced it, casting to string when the second argument is
//! literal `true`. Runs only on a target of 8.0 or above.

use std::collections::HashSet;

use php_parser::ast::{Arena, ExprCastString, ExprNew, ExprStaticCall, IntoNode, Node};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;
use php_parser::visitor::leading::leading_token_mut;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::is_constant;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{comment_text, leading_token, replace};
use rustor_base::rule::internal::tokens;

/// The one Reflection class whose `export()` names its subject with the single
/// argument its constructor takes.
const REFLECTION_FUNCTION_NAME: &str = "ReflectionFunction";

/// Replaces `ReflectionFunction::export()` with the matching instantiation.
#[derive(Default)]
pub struct ReflectionExportToStringCast {
    php_version: Option<Version>,
}

impl ReflectionExportToStringCast {
    pub fn new(php_version: Option<Version>) -> Self {
        ReflectionExportToStringCast { php_version }
    }
}

impl Rule for ReflectionExportToStringCast {
    fn name(&self) -> &'static str {
        "reflection-export-to-string-cast"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["reflectionfunction"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        // static calls read through with `->`, `::` or `[` keep their spelling:
        // `new X('foo')->getName()` only parses from PHP 8.4 on
        let mut dereferenced = HashSet::new();
        replace(root, &mut |node| {
            if let Some(operand) = dereferenced_operand(node)
                && matches!(operand, Node::ExprStaticCall(_))
            {
                dereferenced.insert(address(operand));
            }
            if dereferenced.contains(&address(node)) {
                return None;
            }
            let Node::ExprStaticCall(call) = node else {
                return None;
            };
            let replacement = as_instantiation(arena, call);
            changed |= replacement.is_some();
            replacement
        });
        changed
    }
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

fn dereferenced_operand<'t, 'a>(node: &'t Node<'a>) -> Option<&'t Node<'a>> {
    match node {
        Node::ExprArrayDimFetch(parent) => parent.var.as_ref(),
        Node::ExprClassConstFetch(parent) => parent.class.as_ref(),
        Node::ExprMethodCall(parent) => parent.var.as_ref(),
        Node::ExprNullsafeMethodCall(parent) => parent.var.as_ref(),
        Node::ExprNullsafePropertyFetch(parent) => parent.var.as_ref(),
        Node::ExprPropertyFetch(parent) => parent.var.as_ref(),
        Node::ExprStaticCall(parent) => parent.class.as_ref(),
        Node::ExprStaticPropertyFetch(parent) => parent.class.as_ref(),
        _ => None,
    }
}

/// The expression an `export()` call collapses to, none for a call the
/// mapping does not cover.
fn as_instantiation<'a>(arena: &'a Arena, call: &mut ExprStaticCall<'a>) -> Option<Node<'a>> {
    if !is_reflection_function_export(call) {
        return None;
    }
    let cast_to_string = export_arguments(call)?;
    if drops_comment(call) {
        return None;
    }
    let mut arguments = call.args.take()?;
    arguments.truncate(1);
    // the class name node is reused, so it stays spelled the way the file does
    let mut class = call.class.take()?;
    let class_trivia = leading_token(&class).and_then(|token| token.free_floating);
    if let Some(slot) = leading_token_mut(&mut class) {
        *slot = tokens::with_trivia(arena, slot, tokens::whitespace(arena, " "));
    }
    let new_token = tokens::token(arena, TokenId::T_NEW, "new");
    let instantiation = |new_token: &'a Token<'a>| {
        ExprNew {
            new_tkn: Some(new_token),
            class: Some(class),
            open_parenthesis_tkn: call.open_parenthesis_tkn,
            args: Some(arguments),
            close_parenthesis_tkn: call.close_parenthesis_tkn,
            ..Default::default()
        }
        .node(arena)
    };
    if !cast_to_string {
        return Some(instantiation(tokens::with_trivia(arena, new_token, class_trivia)));
    }
    let new_token = tokens::with_trivia(arena, new_token, tokens::whitespace(arena, " "));
    let cast_token = tokens::with_trivia(
        arena,
        tokens::token(arena, TokenId::T_STRING_CAST, "(string)"),
        class_trivia,
    );
    Some(
        ExprCastString {
            cast_tkn: Some(cast_token),
            expr: Some(instantiation(new_token)),
            ..Default::default()
        }
        .node(arena),
    )
}

/// Whether a static call is `ReflectionFunction::export()`, matched without
/// regard to case and against the resolved class name.
fn is_reflection_function_export(call: &ExprStaticCall<'_>) -> bool {
    if !identifier_name(call.call.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("export")) {
        return false;
    }
    call.class.as_ref().and_then(resolved_name).is_some_and(|name| {
        name.strip_prefix('\\')
            .unwrap_or(name)
            .eq_ignore_ascii_case(REFLECTION_FUNCTION_NAME)
    })
}

/// Whether the call asked for the dump as a returned string, none for an
/// argument list the constructor cannot be handed.
fn export_arguments(call: &ExprStaticCall<'_>) -> Option<bool> {
    let arguments = call.args.as_deref().unwrap_or_default();
    if arguments.is_empty() || arguments.len() > 2 {
        return None;
    }
    for argument in arguments {
        let Node::Argument(argument) = argument else {
            return None;
        };
        if argument.name.is_some()
            || argument.variadic_tkn.is_some()
            || argument.placeholder_tkn.is_some()
            || argument.ampersand_tkn.is_some()
            || argument.expr.is_none()
        {
            return None;
        }
    }
    let Some(Node::Argument(return_argument)) = arguments.get(1) else {
        return Some(false);
    };
    let expr = return_argument.expr.as_ref()?;
    if is_constant(expr, "true") {
        Some(true)
    } else if is_constant(expr, "false") {
        Some(false)
    } else {
        None
    }
}

/// Whether the rewrite would lose a comment: everything between the class name
/// and the opening parenthesis goes away, as does the second argument.
fn drops_comment(call: &ExprStaticCall<'_>) -> bool {
    if carries_comment(call.double_colon_tkn) || carries_comment(call.call.as_ref().and_then(leading_token)) {
        return true;
    }
    if call
        .separator_tkns
        .iter()
        .flatten()
        .any(|token| carries_comment(Some(token)))
    {
        return true;
    }
    call.args
        .iter()
        .flatten()
        .skip(1)
        .any(|argument| !comment_text(argument).is_empty())
}

fn carries_comment(carrier: Option<&Token<'_>>) -> bool {
    carrier
        .and_then(|carrier| carrier.free_floating)
        .unwrap_or_default()
        .iter()
        .any(|trivia| trivia.id == TokenId::T_COMMENT || trivia.id == TokenId::T_DOC_COMMENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{apply_and_print, assert_rule};

    fn check(source: &str, expected: &str) {
        assert_rule(&ReflectionExportToStringCast::default(), source, expected);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php $dump = ReflectionFunction::export('foo', true);";
        assert_rule(
            &ReflectionExportToStringCast::new(Some(Version::new(7, 4))),
            source,
            source,
        );
    }

    #[test]
    fn prints_parsable_code() {
        let sources = [
            "<?php $dump = ReflectionFunction::export('foo', true);",
            "<?php $reflection = ReflectionFunction::export('foo');",
            "<?php var_dump(ReflectionFunction::export('foo', true), 1);",
            "<?php $line = 'dump: ' . ReflectionFunction::export('foo', true) . \"\\n\";",
            "<?php $lines = [ReflectionFunction::export('foo', true), ReflectionFunction::export('bar')];",
            "<?php return strlen(ReflectionFunction::export($name, true)) > 0 ? ReflectionFunction::export($name) : null;",
            "<?php echo ReflectionFunction::export('foo', true);",
            "<?php $name = ReflectionFunction::export('foo')->getName();",
        ];
        for source in sources {
            let printed = apply_and_print(&ReflectionExportToStringCast::default(), source);
            let arena = Arena::new();
            let config = php_parser::Config {
                version: Some(Version::new(8, 0)),
            };
            let result = php_parser::parse(&arena, printed.as_bytes(), config).expect("supported version");
            assert!(result.errors.is_empty(), "printed source does not parse:\n{printed}");
        }
    }

    #[test]
    fn casts_a_call_asking_for_the_dump_as_a_string() {
        check(
            r"<?php $dump = ReflectionFunction::export('foo', true);",
            r"<?php $dump = (string) new ReflectionFunction('foo');",
        );
    }

    #[test]
    fn casts_a_root_qualified_call() {
        check(
            r"<?php $dump = \ReflectionFunction::export('foo', true);",
            r"<?php $dump = (string) new \ReflectionFunction('foo');",
        );
    }

    #[test]
    fn casts_an_uppercase_true() {
        check(
            r"<?php $dump = ReflectionFunction::export('foo', TRUE);",
            r"<?php $dump = (string) new ReflectionFunction('foo');",
        );
    }

    #[test]
    fn instantiates_a_call_without_the_return_argument() {
        check(
            r"<?php $reflection = ReflectionFunction::export('foo');",
            r"<?php $reflection = new ReflectionFunction('foo');",
        );
    }

    #[test]
    fn instantiates_a_call_passing_false() {
        check(
            r"<?php $reflection = ReflectionFunction::export('foo', false);",
            r"<?php $reflection = new ReflectionFunction('foo');",
        );
    }

    #[test]
    fn rewrites_a_variable_argument() {
        check(
            r"<?php $dump = ReflectionFunction::export($name, true);",
            r"<?php $dump = (string) new ReflectionFunction($name);",
        );
    }

    #[test]
    fn rewrites_an_uppercase_method_name() {
        check(
            r"<?php $dump = ReflectionFunction::EXPORT('foo', true);",
            r"<?php $dump = (string) new ReflectionFunction('foo');",
        );
    }

    #[test]
    fn rewrites_a_lowercase_class_name() {
        check(
            r"<?php $dump = \reflectionfunction::export('foo', true);",
            r"<?php $dump = (string) new \reflectionfunction('foo');",
        );
    }

    #[test]
    fn rewrites_an_imported_name_inside_a_namespace() {
        check(
            r"<?php namespace App; use ReflectionFunction; $dump = ReflectionFunction::export('foo', true);",
            r"<?php namespace App; use ReflectionFunction; $dump = (string) new ReflectionFunction('foo');",
        );
    }

    #[test]
    fn rewrites_inside_a_call_argument() {
        check(
            r"<?php var_dump(ReflectionFunction::export('foo', true));",
            r"<?php var_dump((string) new ReflectionFunction('foo'));",
        );
    }

    #[test]
    fn rewrites_inside_a_concatenation() {
        check(
            r"<?php $line = 'dump: ' . ReflectionFunction::export('foo', true);",
            r"<?php $line = 'dump: ' . (string) new ReflectionFunction('foo');",
        );
    }

    #[test]
    fn keeps_a_comment_written_in_front_of_the_call() {
        check(
            r"<?php $dump = /* the dump */ ReflectionFunction::export('foo', true);",
            r"<?php $dump = /* the dump */ (string) new ReflectionFunction('foo');",
        );
    }

    #[test]
    fn leaves_another_reflection_class_untouched() {
        let source = r"<?php $dump = ReflectionClass::export('Foo', true);";
        check(source, source);
    }

    #[test]
    fn leaves_the_abstract_parent_untouched() {
        let source = r"<?php $dump = ReflectionFunctionAbstract::export('foo', true);";
        check(source, source);
    }

    #[test]
    fn leaves_another_method_untouched() {
        let source = r"<?php $name = ReflectionFunction::getName('foo');";
        check(source, source);
    }

    #[test]
    fn leaves_a_namespaced_class_of_the_same_name_untouched() {
        let source = r"<?php namespace App; $dump = ReflectionFunction::export('foo', true);";
        check(source, source);
    }

    #[test]
    fn leaves_a_variable_return_argument_untouched() {
        let source = r"<?php $dump = ReflectionFunction::export('foo', $return);";
        check(source, source);
    }

    #[test]
    fn leaves_a_constant_return_argument_untouched() {
        let source = r"<?php $dump = ReflectionFunction::export('foo', RETURN_DUMP);";
        check(source, source);
    }

    #[test]
    fn leaves_an_argument_less_call_untouched() {
        let source = r"<?php $dump = ReflectionFunction::export();";
        check(source, source);
    }

    #[test]
    fn leaves_a_three_argument_call_untouched() {
        let source = r"<?php $dump = ReflectionFunction::export('foo', true, 1);";
        check(source, source);
    }

    #[test]
    fn leaves_a_named_argument_call_untouched() {
        let source = r"<?php $dump = ReflectionFunction::export(name: 'foo', return: true);";
        check(source, source);
    }

    #[test]
    fn leaves_a_spread_argument_call_untouched() {
        let source = r"<?php $dump = ReflectionFunction::export(...$args);";
        check(source, source);
    }

    #[test]
    fn leaves_a_first_class_callable_untouched() {
        let source = r"<?php $export = ReflectionFunction::export(...);";
        check(source, source);
    }

    #[test]
    fn leaves_a_dereferenced_call_untouched() {
        let source = r"<?php $name = ReflectionFunction::export('foo')->getName();";
        check(source, source);
    }

    #[test]
    fn leaves_a_subscripted_call_untouched() {
        let source = r"<?php $first = ReflectionFunction::export('foo', true)[0];";
        check(source, source);
    }

    #[test]
    fn leaves_a_call_commented_before_the_method_name_untouched() {
        let source = r"<?php $dump = ReflectionFunction:: /* dump it */ export('foo', true);";
        check(source, source);
    }

    #[test]
    fn leaves_a_call_commented_on_the_dropped_argument_untouched() {
        let source = r"<?php $dump = ReflectionFunction::export('foo', /* as string */ true);";
        check(source, source);
    }

    #[test]
    fn leaves_a_dynamic_class_untouched() {
        let source = r"<?php $dump = $class::export('foo', true);";
        check(source, source);
    }
}
