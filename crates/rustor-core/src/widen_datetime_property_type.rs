//! Widens a private `DateTime` property to `\DateTimeInterface` when its `@var`
//! tag already documents the interface, dropping the tag unless it carries a
//! description. Widening a declared type never rejects a value the narrower one
//! accepted. Requires PHP 7.4+.

use php_parser::ast::{IntoNode, Node};
use php_parser::token::TokenId;
use php_parser::version::Version;
use php_parser::visitor::leading::leading_token_mut;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token};
use rustor_base::rule::internal::propertyinit::has_modifier;
use rustor_base::rule::internal::tokens;

const INTERFACE_TYPE: &str = "\\DateTimeInterface";

/// Widens documented `DateTime` properties to the interface.
#[derive(Default)]
pub struct WidenDatetimePropertyType {
    php_version: Option<Version>,
}

impl WidenDatetimePropertyType {
    pub fn new(php_version: Option<Version>) -> Self {
        WidenDatetimePropertyType { php_version }
    }
}

impl Rule for WidenDatetimePropertyType {
    fn name(&self) -> &'static str {
        "widen-datetime-property-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["datetime"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 4)))
        {
            return false;
        }
        let arena = context.arena;
        let imports = docclass::collect(root);
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            for statement in class.stmts.iter_mut().flatten() {
                let Some(drop_tag) = widening(statement, &imports) else {
                    continue;
                };
                changed = true;
                if drop_tag {
                    docblock::remove_tags(arena, leading_token_mut(statement), |tag| tag.name == "@var");
                }
                let Node::StmtPropertyList(list) = statement else {
                    continue;
                };
                let trivia = list
                    .r#type
                    .as_ref()
                    .and_then(leading_token)
                    .and_then(|token| token.free_floating);
                let type_token =
                    tokens::with_trivia(arena, tokens::token(arena, TokenId::T_STRING, INTERFACE_TYPE), trivia);
                list.r#type = Some(
                    php_parser::ast::Identifier {
                        identifier_tkn: Some(type_token),
                        value: type_token.value,
                        ..Default::default()
                    }
                    .node(arena),
                );
            }
            true
        });
        changed
    }
}

/// Whether the statement is a private `DateTime` property its single `@var`
/// tag documents as the interface, and if so whether the tag goes.
fn widening(statement: &Node<'_>, imports: &Imports) -> Option<bool> {
    let Node::StmtPropertyList(list) = statement else {
        return None;
    };
    if !has_modifier(list.modifiers.as_deref(), "private") || !is_date_time(list.r#type.as_ref()) {
        return None;
    }
    let (_, comment) = docblock::doc_comment(leading_token(statement))?;
    if docblock::count_tags(comment, "@var") != 1 {
        return None;
    }
    let var_tag = comment
        .split('\n')
        .find_map(|line| docblock::parse_tag_line(line).filter(|tag| tag.name == "@var"))
        .unwrap_or_default();
    let resolved = imports.resolve(&var_tag.r#type)?;
    if !resolved.eq_ignore_ascii_case("DateTimeInterface") {
        return None;
    }
    Some(var_tag.description.is_empty())
}

/// Whether a declared type is the plain `DateTime` class.
fn is_date_time(type_node: Option<&Node<'_>>) -> bool {
    match type_node {
        Some(type_node @ (Node::Name(_) | Node::NameFullyQualified(_))) => resolved_name(type_node)
            .is_some_and(|resolved| resolved.trim_start_matches('\\').eq_ignore_ascii_case("DateTime")),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::{Config, parse};

    use super::WidenDatetimePropertyType;
    use rustor_base::rector::{FileContext, Rule};
    use rustor_base::testing::{assert_rule, print};

    fn class_code(body: &str) -> String {
        format!(
            "<?php
namespace App;

use DateTime;
use DateTimeInterface;

final class Event
{{
{body}
}}"
        )
    }

    fn check(body: &str, expected: &str) {
        assert_rule(
            &WidenDatetimePropertyType::default(),
            &class_code(body),
            &class_code(expected),
        );
    }

    #[test]
    fn widens_to_the_documented_interface_and_drops_the_tag() {
        check(
            "    /**\n     * @var \\DateTimeInterface\n     */\n    private \\DateTime $date;",
            "    private \\DateTimeInterface $date;",
        );
    }

    #[test]
    fn resolves_imported_names() {
        check(
            "    /** @var DateTimeInterface */\n    private DateTime $date;",
            "    private \\DateTimeInterface $date;",
        );
    }

    #[test]
    fn keeps_a_tag_with_a_description() {
        check(
            "    /** @var \\DateTimeInterface when it happened */\n    private \\DateTime $date;",
            "    /** @var \\DateTimeInterface when it happened */\n    private \\DateTimeInterface $date;",
        );
    }

    #[test]
    fn leaves_a_protected_property_untouched() {
        let body = "    /** @var \\DateTimeInterface */\n    protected \\DateTime $date;";
        check(body, body);
    }

    #[test]
    fn leaves_a_nullable_property_untouched() {
        let body = "    /** @var \\DateTimeInterface|null */\n    private ?\\DateTime $date;";
        check(body, body);
    }

    #[test]
    fn leaves_a_same_named_class_of_the_namespace_untouched() {
        let body = "    /** @var \\DateTimeInterface */\n    private Model\\DateTime $date;";
        check(body, body);
    }

    #[test]
    fn leaves_a_matching_var_untouched() {
        let body = "    /** @var \\DateTime */\n    private \\DateTime $date;";
        check(body, body);
    }

    #[test]
    fn skips_below_php_74() {
        let source = class_code("    /** @var \\DateTimeInterface */\n    private \\DateTime $date;");
        let arena = Arena::new();
        let result = parse(
            &arena,
            source.as_bytes(),
            Config {
                version: Some(Version::new(8, 1)),
            },
        )
        .expect("supported version");
        let mut root = result.root.expect("root node");
        let context = FileContext::new(&arena, &mut root);
        WidenDatetimePropertyType::new(Some(Version::new(7, 3))).apply(&mut root, &context);
        assert_eq!(print(&root), source);
    }
}
