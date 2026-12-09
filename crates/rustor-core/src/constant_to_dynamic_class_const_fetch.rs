//! Replaces `constant(Foo::class . '::' . $name)` with the dynamic class
//! constant fetch `Foo::{$name}` PHP 8.3 added.

use php_parser::ast::{Arena, ExprClassConstFetch, IntoNode, Node};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{comment_text, leading_token, replace, set_leading_trivia, token_comments};
use rustor_base::rule::internal::tokens;

/// Replaces `constant(Foo::class . '::' . $name)` with `Foo::{$name}`.
#[derive(Default)]
pub struct ConstantToDynamicClassConstFetch {
    pub php_version: Option<Version>,
}

impl ConstantToDynamicClassConstFetch {
    pub fn new(php_version: Option<Version>) -> Self {
        ConstantToDynamicClassConstFetch { php_version }
    }
}

impl Rule for ConstantToDynamicClassConstFetch {
    fn name(&self) -> &'static str {
        "constant-to-dynamic-class-const-fetch"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 3)))
        {
            return false;
        }
        let mut changed = false;
        replace(root, &mut |node| {
            let replacement = dynamic_fetch(context.arena, node);
            changed |= replacement.is_some();
            replacement
        });
        changed
    }
}

/// The class constant fetch a matching `constant()` call becomes. A call
/// carrying a comment past its name is left alone.
fn dynamic_fetch<'a>(arena: &'a Arena, node: &mut Node<'a>) -> Option<Node<'a>> {
    if !is_match(node) {
        return None;
    }
    let call_trivia = leading_token(node)?.free_floating;
    let Node::ExprFunctionCall(call) = node else {
        return None;
    };
    let Some(Node::Argument(argument)) = call.args.as_mut().and_then(|args| args.first_mut()) else {
        return None;
    };
    let Some(Node::ExprBinaryConcat(outer)) = argument.expr.as_mut() else {
        return None;
    };
    let Some(Node::ExprBinaryConcat(inner)) = outer.left.as_mut() else {
        return None;
    };
    let Some(Node::ExprClassConstFetch(class_fetch)) = inner.left.as_mut() else {
        return None;
    };
    let mut class = class_fetch.class.take()?;
    set_leading_trivia(arena, &mut class, call_trivia);
    let mut name = outer.right.take()?;
    set_leading_trivia(arena, &mut name, None);

    Some(
        ExprClassConstFetch {
            class: Some(class),
            double_colon_tkn: Some(tokens::token(arena, TokenId::T_PAAMAYIM_NEKUDOTAYIM, "::")),
            open_curly_bracket_tkn: Some(tokens::char_token(arena, b'{')),
            r#const: Some(name),
            close_curly_bracket_tkn: Some(tokens::char_token(arena, b'}')),
            ..Default::default()
        }
        .node(arena),
    )
}

/// Whether the node is `constant(Foo::class . '::' . $name)` with no comment
/// past the function name.
fn is_match(node: &Node<'_>) -> bool {
    let Some(call) = funccall::named(node, "constant", 1) else {
        return false;
    };
    let arguments = call.args.as_deref().unwrap_or_default();
    if call
        .separator_tkns
        .as_ref()
        .is_some_and(|separators| !separators.is_empty())
        || !comment_text(&arguments[0]).is_empty()
        || !token_comments(call.open_parenthesis_tkn).is_empty()
        || !token_comments(call.close_parenthesis_tkn).is_empty()
    {
        return false;
    }
    let Node::Argument(argument) = &arguments[0] else {
        return false;
    };
    let Some(Node::ExprBinaryConcat(outer)) = &argument.expr else {
        return false;
    };
    let Some(Node::ExprBinaryConcat(inner)) = &outer.left else {
        return false;
    };
    let Some(Node::ExprClassConstFetch(class_fetch)) = &inner.left else {
        return false;
    };
    if class_fetch.open_curly_bracket_tkn.is_some() {
        return false;
    }
    let Some(Node::Identifier(const_name)) = &class_fetch.r#const else {
        return false;
    };
    if !text(const_name.value).eq_ignore_ascii_case("class") {
        return false;
    }
    inner
        .right
        .as_ref()
        .and_then(funccall::plain_string)
        .is_some_and(|separator| separator == "::")
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn replaces_a_class_name_concatenation() {
        assert_rule(
            &ConstantToDynamicClassConstFetch::default(),
            "<?php\n$value = constant(Example::class . '::' . $constName);\n",
            "<?php\n$value = Example::{$constName};\n",
        );
    }

    #[test]
    fn replaces_a_call_standing_as_a_statement() {
        assert_rule(
            &ConstantToDynamicClassConstFetch::default(),
            "<?php\nconstant(static::class . \"::\" . $name);\n",
            "<?php\nstatic::{$name};\n",
        );
    }

    #[test]
    fn keeps_a_separator_other_than_double_colon() {
        let source = "<?php\nconstant(Example::class . ':' . $constName);\n";
        assert_rule(&ConstantToDynamicClassConstFetch::default(), source, source);
    }

    #[test]
    fn keeps_a_plain_constant_name() {
        let source = "<?php\nconstant('Example::' . $constName);\n";
        assert_rule(&ConstantToDynamicClassConstFetch::default(), source, source);
    }

    #[test]
    fn keeps_a_namespaced_constant_function() {
        let source = "<?php\nSome\\constant(Example::class . '::' . $constName);\n";
        assert_rule(&ConstantToDynamicClassConstFetch::default(), source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php\nconstant(Example::class . '::' . $constName);\n";
        assert_rule(
            &ConstantToDynamicClassConstFetch::new(Some(Version::new(8, 2))),
            source,
            source,
        );
    }
}
