//! Marks a property that redeclares a public or protected property of a
//! parent class with `#[\Override]`, which PHP 8.5 accepts on properties. A
//! parent outside the scanned files leaves the property alone.

use std::sync::Arc;

use php_parser::ast::{Arena, Attribute, AttributeGroup, IntoNode, Node, StmtPropertyList, Vec};
use php_parser::token::TokenId;
use php_parser::version::Version;
use php_parser::visitor::leading::leading_token_mut;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, text};
use rustor_base::rule::internal::nodewalk::{indentation, inspect_mut, token_text};
use rustor_base::rule::internal::tokens;

/// Adds `#[\Override]` to properties redeclared from a parent class.
#[derive(Default)]
pub struct AddOverrideAttributeToOverriddenProperties {
    class_registry: Option<Arc<Registry>>,
    php_version: Option<Version>,
}

impl AddOverrideAttributeToOverriddenProperties {
    pub fn new(php_version: Option<Version>) -> Self {
        AddOverrideAttributeToOverriddenProperties {
            class_registry: None,
            php_version,
        }
    }

    /// Resolves parent properties against project-wide data, so it sees
    /// parents declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>, php_version: Option<Version>) -> Self {
        AddOverrideAttributeToOverriddenProperties {
            class_registry: Some(class_registry),
            php_version,
        }
    }
}

impl Rule for AddOverrideAttributeToOverriddenProperties {
    fn name(&self) -> &'static str {
        "add-override-attribute-to-overridden-properties"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["extends"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 5)))
        {
            return false;
        }
        let local_registry;
        let class_registry = match &self.class_registry {
            Some(class_registry) => class_registry.as_ref(),
            None => {
                let mut registry = Registry::new();
                registry.collect(root);
                local_registry = registry;
                &local_registry
            }
        };
        let arena = context.arena;
        let mut changed = false;

        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if class.name.is_none() {
                return true;
            }
            let Some(parent_fqn) = class.extends.as_ref().and_then(resolved_name) else {
                return true;
            };
            for statement in class.stmts.iter_mut().flatten() {
                let Node::StmtPropertyList(property_list) = &*statement else {
                    continue;
                };
                if is_private(property_list) || has_override(property_list) {
                    continue;
                }
                if property_names(property_list)
                    .iter()
                    .any(|name| class_registry.inherits_visible_property(parent_fqn, name).0)
                {
                    add_override(arena, statement);
                    changed = true;
                }
            }
            true
        });
        changed
    }
}

fn is_private(property_list: &StmtPropertyList<'_>) -> bool {
    property_list.modifiers.iter().flatten().any(|modifier| {
        matches!(modifier, Node::Identifier(identifier) if text(identifier.value).eq_ignore_ascii_case("private"))
    })
}

/// Whether the property already carries `#[\Override]`.
fn has_override(property_list: &StmtPropertyList<'_>) -> bool {
    property_list.attr_groups.iter().flatten().any(|group| {
        let Node::AttributeGroup(group) = group else {
            return false;
        };
        group.attrs.iter().flatten().any(|attribute| {
            let Node::Attribute(attribute) = attribute else {
                return false;
            };
            let Some(name) = &attribute.name else {
                return false;
            };
            let name = match resolved_name(name) {
                Some(resolved) => resolved.to_string(),
                None => token_text(name).trim().to_string(),
            };
            name.strip_prefix('\\')
                .unwrap_or(&name)
                .eq_ignore_ascii_case("Override")
        })
    })
}

/// The names a property list declares, without their $.
fn property_names(property_list: &StmtPropertyList<'_>) -> std::vec::Vec<String> {
    let mut names = std::vec::Vec::new();
    for property in property_list.props.iter().flatten() {
        let Node::StmtProperty(property) = property else {
            continue;
        };
        let Some(Node::ExprVariable(variable)) = &property.var else {
            continue;
        };
        if let Some(Node::Identifier(identifier)) = &variable.name {
            let name = text(identifier.value);
            names.push(name.strip_prefix('$').unwrap_or(name).to_string());
        }
    }
    names
}

/// Puts `#[\Override]` on its own line after the property's existing
/// attributes, or in front of the property, which keeps its docblock above.
fn add_override<'a>(arena: &'a Arena, statement: &mut Node<'a>) {
    let line_break = tokens::whitespace(arena, &format!("\n{}", indentation(statement)));
    let has_groups = matches!(&*statement, Node::StmtPropertyList(list) if list.attr_groups.as_ref().is_some_and(|groups| !groups.is_empty()));
    let open_trivia = if has_groups {
        line_break
    } else {
        match leading_token_mut(statement) {
            Some(leading) => {
                let own = leading.free_floating;
                *leading = tokens::with_trivia(arena, leading, line_break);
                own
            }
            None => None,
        }
    };
    let Node::StmtPropertyList(property_list) = statement else {
        return;
    };
    let mut attrs = Vec::new_in(arena);
    attrs.push(
        Attribute {
            name: Some(fully_qualified_name(arena, "Override", None)),
            ..Default::default()
        }
        .node(arena),
    );
    let open = tokens::token(arena, TokenId::T_ATTRIBUTE, "#[");
    let group = AttributeGroup {
        open_attribute_tkn: Some(tokens::with_trivia(arena, open, open_trivia)),
        attrs: Some(attrs),
        close_attribute_tkn: Some(tokens::char_token(arena, b']')),
        ..Default::default()
    }
    .node(arena);
    property_list
        .attr_groups
        .get_or_insert_with(|| Vec::new_in(arena))
        .push(group);
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::AddOverrideAttributeToOverriddenProperties;
    use rustor_base::testing::assert_rule;

    const PARENT_CLASS: &str = "<?php\nnamespace App;\n\nclass ParentClass\n{\n    public string $name;\n    protected $count;\n    private $secret;\n}\n\n";

    fn check(source: &str, expected: &str) {
        assert_rule(&AddOverrideAttributeToOverriddenProperties::new(None), source, expected);
    }

    #[test]
    fn marks_a_redeclared_public_property() {
        check(
            &format!("{PARENT_CLASS}final class Child extends ParentClass\n{{\n    public string $name;\n}}"),
            &format!(
                "{PARENT_CLASS}final class Child extends ParentClass\n{{\n    #[\\Override]\n    public string $name;\n}}"
            ),
        );
    }

    #[test]
    fn marks_a_redeclared_protected_property_below_its_docblock() {
        check(
            &format!(
                "{PARENT_CLASS}final class Child extends ParentClass\n{{\n    /** @var int */\n    protected $count;\n}}"
            ),
            &format!(
                "{PARENT_CLASS}final class Child extends ParentClass\n{{\n    /** @var int */\n    #[\\Override]\n    protected $count;\n}}"
            ),
        );
    }

    #[test]
    fn adds_the_attribute_after_existing_ones() {
        check(
            &format!(
                "{PARENT_CLASS}final class Child extends ParentClass\n{{\n    #[Assert]\n    public string $name;\n}}"
            ),
            &format!(
                "{PARENT_CLASS}final class Child extends ParentClass\n{{\n    #[Assert]\n    #[\\Override]\n    public string $name;\n}}"
            ),
        );
    }

    #[test]
    fn keeps_a_property_already_marked() {
        let source = format!(
            "{PARENT_CLASS}use Override;\n\nfinal class Child extends ParentClass\n{{\n    #[Override]\n    public string $name;\n}}"
        );
        check(&source, &source);
    }

    #[test]
    fn keeps_a_private_property() {
        let source = format!("{PARENT_CLASS}final class Child extends ParentClass\n{{\n    private string $name;\n}}");
        check(&source, &source);
    }

    #[test]
    fn keeps_a_property_private_in_the_parent() {
        let source = format!("{PARENT_CLASS}final class Child extends ParentClass\n{{\n    public $secret;\n}}");
        check(&source, &source);
    }

    #[test]
    fn keeps_a_new_property() {
        let source = format!("{PARENT_CLASS}final class Child extends ParentClass\n{{\n    public $other;\n}}");
        check(&source, &source);
    }

    #[test]
    fn keeps_a_property_of_a_class_with_an_unknown_parent() {
        check(
            "<?php\nfinal class Child extends Unknown\n{\n    public $name;\n}",
            "<?php\nfinal class Child extends Unknown\n{\n    public $name;\n}",
        );
    }

    #[test]
    fn skips_old_version() {
        let source = format!("{PARENT_CLASS}final class Child extends ParentClass\n{{\n    public string $name;\n}}");
        assert_rule(
            &AddOverrideAttributeToOverriddenProperties::new(Some(Version::new(8, 4))),
            &source,
            &source,
        );
    }
}
