//! Gives every class property the explicit visibility PSR-12 requires: legacy `var $name;` becomes
//! `public $name;`, and `public` is prepended to a property carrying only non-visibility modifiers.

use php_parser::ast::Node;
use php_parser::token::TokenId;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::{tokens, visibility};

/// Declares the explicit visibility on every visibility-less property.
#[derive(Default)]
pub struct AddPropertyVisibility;

impl AddPropertyVisibility {
    pub fn new() -> Self {
        AddPropertyVisibility
    }
}

impl Rule for AddPropertyVisibility {
    fn name(&self) -> &'static str {
        "add-property-visibility"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtPropertyList(list) = node else {
                return true;
            };
            // the legacy `var` is the sole modifier: swap it for `public` in place, keeping its trivia
            for modifier in list.modifiers.iter_mut().flatten() {
                let Node::Identifier(identifier) = modifier else {
                    continue;
                };
                if text(identifier.value).eq_ignore_ascii_case("var") {
                    let public = tokens::token(arena, TokenId::T_PUBLIC, "public");
                    identifier.value = public.value;
                    if let Some(token) = identifier.identifier_tkn {
                        identifier.identifier_tkn = Some(tokens::with_value(arena, token, "public"));
                    }
                    changed = true;
                    return true;
                }
            }
            if !visibility::has(list.modifiers.as_deref()) {
                visibility::insert(arena, &mut list.modifiers, None);
                changed = true;
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&AddPropertyVisibility::new(), source, expected);
    }

    #[test]
    fn rewrites_var_to_public() {
        check("<?php class A { var $name; }", "<?php class A { public $name; }");
    }

    #[test]
    fn keeps_public_before_static() {
        check(
            "<?php class A { static $name; }",
            "<?php class A { public static $name; }",
        );
    }

    #[test]
    fn keeps_public_before_readonly() {
        check(
            "<?php class A { readonly int $name; }",
            "<?php class A { public readonly int $name; }",
        );
    }

    #[test]
    fn preserves_indentation_of_a_var_property() {
        check(
            "<?php\nclass A\n{\n    var $name;\n}",
            "<?php\nclass A\n{\n    public $name;\n}",
        );
    }

    #[test]
    fn preserves_indentation_of_a_static_property() {
        check(
            "<?php\nclass A\n{\n    static $name;\n}",
            "<?php\nclass A\n{\n    public static $name;\n}",
        );
    }

    #[test]
    fn leaves_an_already_public_property_untouched() {
        check("<?php class A { public $name; }", "<?php class A { public $name; }");
    }

    #[test]
    fn leaves_a_protected_property_untouched() {
        check(
            "<?php class A { protected $name; }",
            "<?php class A { protected $name; }",
        );
    }

    #[test]
    fn leaves_a_private_property_untouched() {
        check("<?php class A { private $name; }", "<?php class A { private $name; }");
    }
}
