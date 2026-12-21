//! Drops an explicit `= null` default from an untyped property, which starts
//! out null anyway. Typed and hooked properties, and a default holding a
//! comment, are left alone.

use php_parser::ast::{Node, StmtProperty};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{comment_text, inspect_mut, token_text};

/// Removes the redundant null default of untyped properties.
#[derive(Default)]
pub struct RemoveNullPropertyInitialization;

impl RemoveNullPropertyInitialization {
    pub fn new() -> Self {
        RemoveNullPropertyInitialization
    }
}

impl Rule for RemoveNullPropertyInitialization {
    fn name(&self) -> &'static str {
        "remove-null-property-initialization"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["null"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, _context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtPropertyList(list) = node else {
                return true;
            };
            if list.r#type.is_some() || list.hooks.is_some() || list.open_curly_bracket_tkn.is_some() {
                return true;
            }
            for property in list.props.iter_mut().flatten() {
                let Node::StmtProperty(property) = property else {
                    continue;
                };
                if !property.expr.as_ref().is_some_and(is_null) || property.equal_tkn.is_none() {
                    continue;
                }
                if property
                    .expr
                    .as_ref()
                    .is_some_and(|expr| !comment_text(expr).is_empty())
                    || has_comment(property)
                {
                    continue;
                }
                property.equal_tkn = None;
                property.expr = None;
                changed = true;
            }
            true
        });
        changed
    }
}

fn is_null(node: &Node<'_>) -> bool {
    if !matches!(node, Node::ExprConstFetch(_)) {
        return false;
    }
    let name = token_text(node);
    name.strip_prefix('\\').unwrap_or(&name).eq_ignore_ascii_case("null")
}

/// Whether the `=` carries a comment that would go with it.
fn has_comment(property: &StmtProperty<'_>) -> bool {
    property
        .equal_tkn
        .and_then(|token| token.free_floating)
        .unwrap_or_default()
        .iter()
        .any(|trivia| !trivia.bytes().trim_ascii().is_empty())
}

#[cfg(test)]
mod tests {
    use super::RemoveNullPropertyInitialization;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveNullPropertyInitialization::new(), source, expected);
    }

    #[test]
    fn drops_the_null_default_in_any_case() {
        check(
            r"<?php
class SomeClass
{
    private $lowerCase = null;

    protected $upperCase = NULL;

    public static $qualified = \null;

    var $legacy = Null;
}",
            r"<?php
class SomeClass
{
    private $lowerCase;

    protected $upperCase;

    public static $qualified;

    var $legacy;
}",
        );
    }

    #[test]
    fn drops_every_null_default_of_a_property_list() {
        check(
            "<?php\nclass SomeClass\n{\n    private $first = null, $second = null, $third = 1;\n}",
            "<?php\nclass SomeClass\n{\n    private $first, $second, $third = 1;\n}",
        );
    }

    #[test]
    fn keeps_a_string_null() {
        check(
            "<?php\nclass SomeClass\n{\n    private $value = 'null';\n}",
            "<?php\nclass SomeClass\n{\n    private $value = 'null';\n}",
        );
    }

    #[test]
    fn keeps_the_default_of_a_typed_property() {
        check(
            "<?php\nclass SomeClass\n{\n    private ?string $value = null;\n}",
            "<?php\nclass SomeClass\n{\n    private ?string $value = null;\n}",
        );
    }

    #[test]
    fn keeps_a_promoted_property() {
        check(
            "<?php\nclass SomeClass\n{\n    public function __construct(private $value = null)\n    {\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function __construct(private $value = null)\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_commented_default() {
        check(
            "<?php\nclass SomeClass\n{\n    private $value = /* unset */ null;\n}",
            "<?php\nclass SomeClass\n{\n    private $value = /* unset */ null;\n}",
        );
    }
}
