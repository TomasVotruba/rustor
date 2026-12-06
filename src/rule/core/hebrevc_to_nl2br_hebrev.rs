//! Turns `hebrevc()` into `nl2br(hebrev())`, as hebrevc() is deprecated in
//! PHP 7.4.

use php_parser::ast::{Arena, Argument, ExprFunctionCall, ExprVariable, IntoNode, Name, Node, Vec};
use php_parser::version::Version;

use crate::rector::{FileContext, Rule};
use crate::rule::internal::funccall;
use crate::rule::internal::nodeutil::{name_part, text};
use crate::rule::internal::nodewalk::{self, leading_token, set_leading_trivia};
use crate::rule::internal::tokens;

/// Turns hebrevc() into nl2br(hebrev()).
#[derive(Default)]
pub struct HebrevcToNl2brHebrev {
    pub php_version: Option<Version>,
}

impl HebrevcToNl2brHebrev {
    pub fn new(php_version: Option<Version>) -> Self {
        HebrevcToNl2brHebrev { php_version }
    }
}

impl Rule for HebrevcToNl2brHebrev {
    fn name(&self) -> &'static str {
        "hebrevc-to-nl2br-hebrev"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 4)))
        {
            return;
        }
        let arena = context.arena;
        nodewalk::replace(root, &mut |node| {
            let Node::ExprFunctionCall(call) = &*node else {
                return None;
            };
            let arguments = call.args.as_deref().unwrap_or_default();
            if arguments.is_empty() {
                return None;
            }
            let part = funccall::single_name_part(call.function.as_ref())?;
            if !text(part.value).eq_ignore_ascii_case("hebrevc") {
                return None;
            }
            // a first-class callable or a partial application placeholder
            if arguments
                .iter()
                .any(|argument| !matches!(argument, Node::Argument(argument) if argument.expr.is_some()))
            {
                return None;
            }

            let trivia = leading_token(node).and_then(|leading| leading.free_floating);
            let mut inner = std::mem::replace(node, ExprVariable::default().node(arena));
            set_leading_trivia(arena, &mut inner, None);
            rename(arena, &mut inner, "hebrev");
            Some(wrap(arena, "nl2br", trivia, inner))
        });
    }
}

/// Renames the sole part of a called function's name.
fn rename<'a>(arena: &'a Arena, call: &mut Node<'a>, name: &str) {
    let Node::ExprFunctionCall(call) = call else {
        return;
    };
    let parts = match call.function.as_mut() {
        Some(Node::Name(function)) => function.parts.as_deref_mut(),
        Some(Node::NameFullyQualified(function)) => function.parts.as_deref_mut(),
        _ => None,
    };
    let Some([Node::NamePart(part)]) = parts else {
        return;
    };
    let token = match part.string_tkn {
        Some(string_tkn) => tokens::with_value(arena, string_tkn, name),
        None => tokens::token(arena, php_parser::token::TokenId::T_STRING, name),
    };
    part.string_tkn = Some(token);
    part.value = token.value;
}

/// Builds `function(inner)`, the trivia ahead of it.
fn wrap<'a>(arena: &'a Arena, function: &str, trivia: tokens::Trivia<'a>, inner: Node<'a>) -> Node<'a> {
    let mut parts = Vec::new_in(arena);
    parts.push(name_part(arena, function, trivia));
    let mut args = Vec::new_in(arena);
    args.push(
        Argument {
            expr: Some(inner),
            ..Default::default()
        }
        .node(arena),
    );
    ExprFunctionCall {
        function: Some(
            Name {
                parts: Some(parts),
                ..Default::default()
            }
            .node(arena),
        ),
        open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
        args: Some(args),
        close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use super::HebrevcToNl2brHebrev;
    use crate::testing::assert_rule;
    use php_parser::version::Version;

    fn check(source: &str, expected: &str) {
        assert_rule(&HebrevcToNl2brHebrev::default(), source, expected);
    }

    #[test]
    fn wraps_hebrevc_in_nl2br_hebrev() {
        check("<?php\nhebrevc($text);\n", "<?php\nnl2br(hebrev($text));\n");
    }

    #[test]
    fn keeps_the_second_argument() {
        check(
            "<?php\n$value = \\hebrevc($text, 10);\n",
            "<?php\n$value = nl2br(\\hebrev($text, 10));\n",
        );
    }

    #[test]
    fn skips_a_first_class_callable() {
        let source = "<?php\n$callable = hebrevc(...);\n";
        check(source, source);
    }

    #[test]
    fn skips_another_function() {
        let source = "<?php\nhebrev($text);\n";
        check(source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php\nhebrevc($text);\n";
        assert_rule(&HebrevcToNl2brHebrev::new(Some(Version::new(7, 3))), source, source);
    }
}
