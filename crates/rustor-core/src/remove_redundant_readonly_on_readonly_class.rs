//! Drops the `readonly` modifier from the properties and promoted parameters of a `readonly class`, where the class
//! already makes every property readonly (PHP 8.2+).

use php_parser::ast::{Arena, Node, StmtClass, Vec};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;
use php_parser::visitor::leading::leading_token_mut;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::{tokens, visibility};

/// Removes `readonly` from members of a readonly class.
pub struct RemoveRedundantReadonlyOnReadonlyClass {
    pub php_version: Option<Version>,
}

impl RemoveRedundantReadonlyOnReadonlyClass {
    pub fn new(php_version: Option<Version>) -> Self {
        RemoveRedundantReadonlyOnReadonlyClass { php_version }
    }
}

impl Rule for RemoveRedundantReadonlyOnReadonlyClass {
    fn name(&self) -> &'static str {
        "remove-redundant-readonly-on-readonly-class"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["readonly"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 2)))
        {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node
                && index_of(class.modifiers.as_deref(), "readonly").is_some()
            {
                changed |= clean_class(context.arena, class);
            }
            true
        });
        changed
    }
}

fn clean_class<'a>(arena: &'a Arena, class: &mut StmtClass<'a>) -> bool {
    let mut changed = false;
    for statement in class.stmts.iter_mut().flatten() {
        match statement {
            Node::StmtPropertyList(member) => {
                let (property_type, props) = (&mut member.r#type, &mut member.props);
                changed |= drop_readonly(arena, &mut member.modifiers, || match property_type {
                    Some(property_type) => leading_token_mut(property_type),
                    None => props
                        .as_mut()
                        .and_then(|props| props.first_mut())
                        .and_then(leading_token_mut),
                });
            }
            Node::StmtClassMethod(member) => {
                if !identifier_name(member.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("__construct")) {
                    continue;
                }
                for param in member.params.iter_mut().flatten() {
                    let Node::Parameter(parameter) = param else {
                        continue;
                    };
                    let (parameter_type, ampersand, variadic, var) = (
                        &mut parameter.r#type,
                        &mut parameter.ampersand_tkn,
                        &mut parameter.variadic_tkn,
                        &mut parameter.var,
                    );
                    // the first token printed after the parameter's modifiers
                    changed |= drop_readonly(arena, &mut parameter.modifiers, || {
                        if let Some(parameter_type) = parameter_type {
                            return leading_token_mut(parameter_type);
                        }
                        if let Some(ampersand) = ampersand {
                            return Some(ampersand);
                        }
                        if let Some(variadic) = variadic {
                            return Some(variadic);
                        }
                        var.as_mut().and_then(leading_token_mut)
                    });
                }
            }
            _ => {}
        }
    }
    changed
}

/// Removes `readonly` from a modifier list. A sole `readonly` implies public, so it becomes `public` instead. When
/// `readonly` leads, its trivia moves onto the token printed next; a comment that would be lost leaves the list alone.
/// Whether the list changed.
fn drop_readonly<'t, 'a>(
    arena: &'a Arena,
    modifiers: &mut Option<Vec<'a, Node<'a>>>,
    body_token: impl FnOnce() -> Option<&'t mut &'a Token<'a>>,
) -> bool
where
    'a: 't,
{
    let Some(index) = index_of(modifiers.as_deref(), "readonly") else {
        return false;
    };
    let has_visibility = visibility::has(modifiers.as_deref());
    let Some(list) = modifiers.as_mut() else {
        return false;
    };
    let Some(Node::Identifier(readonly)) = list.get(index) else {
        return false;
    };
    let Some(readonly_token) = readonly.identifier_tkn else {
        return false;
    };

    if !has_visibility {
        if list.len() != 1 {
            return false;
        }
        if let Some(Node::Identifier(readonly)) = list.get_mut(index) {
            let public = tokens::with_trivia(
                arena,
                tokens::token(arena, TokenId::T_PUBLIC, "public"),
                readonly_token.free_floating,
            );
            readonly.value = public.value;
            readonly.identifier_tkn = Some(public);
            return true;
        }
        return false;
    }

    if index > 0 {
        if has_comment(readonly_token) {
            return false;
        }
        list.remove(index);
        return true;
    }

    let next = if index + 1 < list.len() {
        let Some(Node::Identifier(identifier)) = list.get_mut(index + 1) else {
            return false;
        };
        identifier.identifier_tkn.as_mut()
    } else {
        body_token()
    };
    let Some(next) = next else {
        return false;
    };
    if has_comment(next) {
        return false;
    }
    *next = tokens::with_trivia(arena, next, readonly_token.free_floating);
    list.remove(0);
    true
}

fn index_of(modifiers: Option<&[Node<'_>]>, keyword: &str) -> Option<usize> {
    modifiers.unwrap_or_default().iter().position(
        |modifier| matches!(modifier, Node::Identifier(identifier) if text(identifier.value).eq_ignore_ascii_case(keyword)),
    )
}

fn has_comment(carrier: &Token<'_>) -> bool {
    carrier
        .free_floating
        .unwrap_or_default()
        .iter()
        .any(|each| each.id == TokenId::T_COMMENT || each.id == TokenId::T_DOC_COMMENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(
            &RemoveRedundantReadonlyOnReadonlyClass::new(Some(Version::new(8, 2))),
            source,
            expected,
        );
    }

    #[test]
    fn drops_readonly_after_the_visibility_of_a_property() {
        check(
            "<?php\nfinal readonly class Item\n{\n    private readonly string $name;\n}",
            "<?php\nfinal readonly class Item\n{\n    private string $name;\n}",
        );
    }

    #[test]
    fn drops_a_leading_readonly_and_keeps_the_docblock() {
        check(
            "<?php\nreadonly class Item\n{\n    /** @var string */\n    readonly private string $name;\n}",
            "<?php\nreadonly class Item\n{\n    /** @var string */\n    private string $name;\n}",
        );
    }

    #[test]
    fn turns_a_sole_readonly_into_public() {
        check(
            "<?php\nreadonly class Item\n{\n    readonly string $name;\n}",
            "<?php\nreadonly class Item\n{\n    public string $name;\n}",
        );
    }

    #[test]
    fn drops_readonly_from_promoted_parameters() {
        check(
            "<?php\nreadonly class Item\n{\n    public function __construct(\n        #[Id]\n        private readonly string $id,\n        readonly int $count,\n        ?string $other = null\n    ) {\n    }\n}",
            "<?php\nreadonly class Item\n{\n    public function __construct(\n        #[Id]\n        private string $id,\n        public int $count,\n        ?string $other = null\n    ) {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_class_that_is_not_readonly() {
        let source = "<?php\nfinal class Item\n{\n    private readonly string $name;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_nested_anonymous_class_that_is_not_readonly() {
        let source = "<?php\nreadonly class Item\n{\n    public function make()\n    {\n        return new class {\n            private readonly string $name;\n        };\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_comment_before_readonly() {
        let source = "<?php\nreadonly class Item\n{\n    private /* frozen */ readonly string $name;\n}";
        check(source, source);
    }

    #[test]
    fn apply_below_php82() {
        let source = "<?php\nreadonly class Item\n{\n    private readonly string $name;\n}";
        assert_rule(
            &RemoveRedundantReadonlyOnReadonlyClass::new(Some(Version::new(8, 1))),
            source,
            source,
        );
    }
}
