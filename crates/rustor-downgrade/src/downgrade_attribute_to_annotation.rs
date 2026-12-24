//! Downgrades PHP 8.0 attributes, with or without configuration: a configured attribute becomes a docblock
//! annotation, a native one PHP 7 code still reads harmlessly as a comment
//! (#[Attribute], #[ReturnTypeWillChange], #[AllowDynamicProperties],
//! #[Override]) stays on a line of its own, and any other attribute is removed.
//!
//! A configured attribute with an argument other than a scalar literal leaves
//! its declaration alone, where Rector would print the PHP expression into the
//! annotation.

use std::collections::HashMap;

use php_parser::ast::{Arena, Attribute, AttributeGroup, Node, Vec};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::leading::leading_token_mut;
use php_parser::visitor::nsresolver::resolved_name;
use serde_json::Value;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::add_tags;
use rustor_base::rule::internal::nodeutil::{identifier_name, name_text, text};
use rustor_base::rule::internal::nodewalk::{indentation, inspect_mut, set_leading_trivia};
use rustor_base::rule::internal::tokens::{self, Trivia};

/// The native attributes that stay, lowercased.
const KEPT_ATTRIBUTES: &[&str] = &[
    "attribute",
    "returntypewillchange",
    "allowdynamicproperties",
    "override",
];

/// Turns attributes into annotations.
#[derive(Default)]
pub struct DowngradeAttributeToAnnotation {
    /// Keyed by the lowercased attribute class
    tag_by_attribute: HashMap<String, String>,
}

impl DowngradeAttributeToAnnotation {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads the attribute classes to turn into annotations, each with the tag
    /// it becomes: a class name for a Doctrine-style annotation, or a plain tag
    /// such as `required`.
    pub fn configure(&mut self, configuration: &str) -> Result<(), String> {
        let invalid = |reason: String| format!("expected a list of attribute classes with their tags: {reason}");
        let entries: std::vec::Vec<Value> =
            serde_json::from_str(configuration).map_err(|error| invalid(error.to_string()))?;
        let mut tag_by_attribute = HashMap::new();
        for entry in &entries {
            let Value::Object(fields) = entry else {
                return Err(invalid("an entry is not an object".to_string()));
            };
            let field = |key: &str| match fields.get(key) {
                None | Some(Value::Null) => Ok(String::new()),
                Some(Value::String(value)) => Ok(value.clone()),
                Some(_) => Err(invalid(format!("{key} is not a string"))),
            };
            let attribute_class = field("attributeClass")?;
            let tag = field("tag")?;
            let attribute_class = attribute_class.strip_prefix('\\').unwrap_or(&attribute_class);
            if attribute_class.is_empty() || tag.is_empty() {
                return Err("attribute class and tag must not be empty".to_string());
            }
            tag_by_attribute.insert(attribute_class.to_lowercase(), tag);
        }
        self.tag_by_attribute = tag_by_attribute;
        Ok(())
    }

    /// Rewrites one declaration's attribute groups, keeping those that stay.
    /// following is the token right after the attributes.
    fn downgrade<'a>(
        &self,
        arena: &'a Arena,
        groups: &mut Option<Vec<'a, Node<'a>>>,
        following: Option<&mut &'a Token<'a>>,
        indent: &str,
    ) -> bool {
        let Some(following) = following else {
            return false;
        };
        let Some(current) = groups.as_deref() else {
            return false;
        };
        if current.is_empty() {
            return false;
        }

        let mut tags = std::vec::Vec::new();
        let mut kept_by_group = vec![std::vec::Vec::new(); current.len()];
        for (group_index, group) in current.iter().enumerate() {
            let Node::AttributeGroup(group) = group else {
                return false;
            };
            for (attribute_index, attribute) in group.attrs.iter().flatten().enumerate() {
                let Node::Attribute(attribute) = attribute else {
                    return false;
                };
                // an attribute an earlier rule added, as `#[\ReturnTypeWillChange]`, has no resolved name yet
                let resolved = attribute
                    .name
                    .as_ref()
                    .and_then(|name| match resolved_name(name) {
                        Some(resolved) => Some(resolved.to_string()),
                        None => matches!(name, Node::NameFullyQualified(_)).then(|| name_text(name)),
                    })
                    .unwrap_or_default();
                let name = resolved.strip_prefix('\\').unwrap_or(&resolved).to_lowercase();
                if KEPT_ATTRIBUTES.contains(&name.as_str()) {
                    kept_by_group[group_index].push(attribute_index);
                    continue;
                }
                let Some(tag) = self.tag_by_attribute.get(&name) else {
                    continue;
                };
                let Some(annotation) = annotation_of(attribute, tag) else {
                    return false;
                };
                tags.push(annotation);
            }
        }

        let Some(all) = groups.take() else {
            return false;
        };
        let mut kept: Vec<'a, Node<'a>> = Vec::new_in(arena);
        let mut pending: Option<Trivia<'a>> = None;
        for (group_index, mut group_node) in all.into_iter().enumerate() {
            let Node::AttributeGroup(group) = &mut group_node else {
                continue;
            };
            let open_trivia = group.open_attribute_tkn.and_then(|open| open.free_floating);
            if kept_by_group[group_index].is_empty() {
                if pending.is_none() && open_trivia.is_some() {
                    pending = Some(open_trivia);
                }
                continue;
            }
            keep_attributes(arena, group, &kept_by_group[group_index]);
            if let Some(trivia) = pending.take() {
                set_open_trivia(arena, group, trivia);
            }
            kept.push(group_node);
        }
        if let Some(trivia) = pending {
            *following = tokens::with_trivia(arena, following, trivia);
        }

        for index in 0..kept.len() {
            let next: &mut &'a Token<'a> = match kept.get_mut(index + 1) {
                Some(Node::AttributeGroup(group)) => match group.open_attribute_tkn.as_mut() {
                    Some(open) => open,
                    None => continue,
                },
                Some(_) => continue,
                None => &mut *following,
            };
            if !whitespace_text(next).contains('\n') {
                let mut trivia = vec![*tokens::token(arena, TokenId::T_WHITESPACE, &format!("\n{indent}"))];
                trivia.extend(
                    next.free_floating
                        .unwrap_or_default()
                        .iter()
                        .filter(|each| each.id != TokenId::T_WHITESPACE)
                        .copied(),
                );
                let trivia: &'a [Token<'a>] = arena.alloc_slice_copy(&trivia);
                *next = tokens::with_trivia(arena, next, Some(trivia));
            }
        }

        let carrier = match kept.first_mut() {
            Some(Node::AttributeGroup(group)) => group.open_attribute_tkn.as_mut(),
            _ => Some(following),
        };
        add_tags(arena, carrier, &tags);
        *groups = Some(kept);
        true
    }
}

impl Rule for DowngradeAttributeToAnnotation {
    fn name(&self) -> &'static str {
        "downgrade-attribute-to-annotation"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["#["]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let indent = indentation(node);
            match node {
                Node::StmtClass(typed) => {
                    let following = first_token(&mut typed.modifiers, &mut typed.class_tkn);
                    changed |= self.downgrade(arena, &mut typed.attr_groups, following, &indent);
                }
                Node::StmtClassMethod(typed) => {
                    let following = first_token(&mut typed.modifiers, &mut typed.function_tkn);
                    changed |= self.downgrade(arena, &mut typed.attr_groups, following, &indent);
                }
                Node::StmtPropertyList(typed) => {
                    let following = match typed.modifiers.as_mut().and_then(|modifiers| modifiers.first_mut()) {
                        Some(modifier) => leading_token_mut(modifier),
                        None => typed.r#type.as_mut().and_then(leading_token_mut),
                    };
                    changed |= self.downgrade(arena, &mut typed.attr_groups, following, &indent);
                }
                Node::StmtInterface(typed) => {
                    changed |= self.downgrade(arena, &mut typed.attr_groups, typed.interface_tkn.as_mut(), &indent);
                }
                Node::StmtFunction(typed) => {
                    changed |= self.downgrade(arena, &mut typed.attr_groups, typed.function_tkn.as_mut(), &indent);
                }
                Node::Parameter(typed) => {
                    let following =
                        if let Some(modifier) = typed.modifiers.as_mut().and_then(|modifiers| modifiers.first_mut()) {
                            leading_token_mut(modifier)
                        } else if let Some(type_node) = typed.r#type.as_mut() {
                            leading_token_mut(type_node)
                        } else if typed.ampersand_tkn.is_some() {
                            typed.ampersand_tkn.as_mut()
                        } else if typed.variadic_tkn.is_some() {
                            typed.variadic_tkn.as_mut()
                        } else {
                            typed.var.as_mut().and_then(leading_token_mut)
                        };
                    changed |= self.downgrade(arena, &mut typed.attr_groups, following, &indent);
                }
                _ => {}
            }
            true
        });
        changed
    }
}

/// The first modifier's token, else the fallback keyword.
fn first_token<'t, 'a>(
    modifiers: &'t mut Option<Vec<'a, Node<'a>>>,
    fallback: &'t mut Option<&'a Token<'a>>,
) -> Option<&'t mut &'a Token<'a>> {
    match modifiers.as_mut().and_then(|modifiers| modifiers.first_mut()) {
        Some(modifier) => leading_token_mut(modifier),
        None => fallback.as_mut(),
    }
}

fn set_open_trivia<'a>(arena: &'a Arena, group: &mut AttributeGroup<'a>, trivia: Trivia<'a>) {
    if let Some(open) = group.open_attribute_tkn {
        group.open_attribute_tkn = Some(tokens::with_trivia(arena, open, trivia));
    }
}

/// Narrows a group to the attributes at the given indexes.
fn keep_attributes<'a>(arena: &'a Arena, group: &mut AttributeGroup<'a>, indexes: &[usize]) {
    let Some(attributes) = group.attrs.take() else {
        return;
    };
    if indexes.len() == attributes.len() {
        group.attrs = Some(attributes);
        return;
    }
    let mut kept = Vec::new_in(arena);
    for (index, attribute) in attributes.into_iter().enumerate() {
        if indexes.contains(&index) {
            kept.push(attribute);
        }
    }
    if let Some(first) = kept.first_mut() {
        set_leading_trivia(arena, first, None);
    }
    group.attrs = Some(kept);
    group.separator_tkns = None;
}

fn whitespace_text(carrier: &Token<'_>) -> String {
    carrier
        .free_floating
        .unwrap_or_default()
        .iter()
        .filter(|each| each.id == TokenId::T_WHITESPACE)
        .map(|each| text(each.value))
        .collect()
}

/// Writes the annotation an attribute becomes: a bare `@tag` for a plain tag,
/// or `@\Class(...)` with its arguments in Doctrine syntax.
fn annotation_of(attribute: &Attribute<'_>, tag: &str) -> Option<String> {
    if !tag.contains('\\') {
        return Some(format!("@{tag}"));
    }
    let annotation = format!("@\\{}", tag.strip_prefix('\\').unwrap_or(tag));
    let arguments = attribute.args.as_deref().unwrap_or_default();
    if arguments.is_empty() {
        return Some(annotation);
    }
    let mut items = std::vec::Vec::with_capacity(arguments.len());
    for argument in arguments {
        let Node::Argument(argument) = argument else {
            return None;
        };
        if argument.variadic_tkn.is_some() {
            return None;
        }
        let mut value = doctrine_value(argument.expr.as_ref()?)?;
        if argument.name.is_some() {
            let name = identifier_name(argument.name.as_ref())?;
            value = format!("{name}={value}");
        }
        items.push(value);
    }
    Some(format!("{annotation}({})", items.join(", ")))
}

/// Prints a scalar literal the way a Doctrine annotation reads it, strings
/// double-quoted.
fn doctrine_value(expr: &Node<'_>) -> Option<String> {
    match expr {
        Node::ScalarString(typed) => {
            let raw = text(typed.value);
            if raw.len() < 2 {
                return None;
            }
            let content = raw.get(1..raw.len() - 1)?;
            if content.contains(['\\', '"', '$']) {
                return None;
            }
            Some(format!("\"{content}\""))
        }
        Node::ScalarLnumber(typed) => Some(text(typed.value).to_string()),
        Node::ScalarDnumber(typed) => Some(text(typed.value).to_string()),
        Node::ExprConstFetch(typed) => {
            let name = typed.r#const.as_ref().map(name_text).unwrap_or_default().to_lowercase();
            matches!(name.as_str(), "true" | "false" | "null").then_some(name)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::*;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        let mut rule = DowngradeAttributeToAnnotation::new();
        rule.configure(
            r#"[{"attributeClass": "Symfony\\Component\\Routing\\Annotation\\Route", "tag": "Symfony\\Component\\Routing\\Annotation\\Route"}, {"attributeClass": "Symfony\\Contracts\\Service\\Attribute\\Required", "tag": "required"}]"#,
        )
        .expect("configure");
        assert_rule_as(&rule, Version::new(8, 0), source, expected);
    }

    /// The mixed type downgrade, adding `#[\ReturnTypeWillChange]`, then this rule.
    struct AfterMixedTypeDowngrade(DowngradeAttributeToAnnotation);

    impl Rule for AfterMixedTypeDowngrade {
        fn name(&self) -> &'static str {
            "after-mixed-type-downgrade"
        }

        fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
            let mixed = crate::downgrade_mixed_type_declaration::DowngradeMixedTypeDeclaration::default();
            mixed.apply(root, context) | self.0.apply(root, context)
        }
    }

    #[test]
    fn keeps_a_return_type_will_change_attribute_an_earlier_rule_added() {
        let mut rule = DowngradeAttributeToAnnotation::new();
        rule.configure(
            r#"[{"attributeClass": "Symfony\\Contracts\\Service\\Attribute\\Required", "tag": "required"}]"#,
        )
        .expect("configure");
        assert_rule_as(
            &AfterMixedTypeDowngrade(rule),
            Version::new(8, 0),
            "<?php\nclass SomeClass implements \\ArrayAccess\n{\n    public function offsetGet($key): mixed\n    {\n    }\n}",
            "<?php\nclass SomeClass implements \\ArrayAccess\n{\n    /**\n     * @return mixed\n     */\n    #[\\ReturnTypeWillChange]\n    public function offsetGet($key)\n    {\n    }\n}",
        );
    }

    #[test]
    fn turns_a_configured_attribute_into_a_doctrine_annotation() {
        check(
            "<?php\nuse Symfony\\Component\\Routing\\Annotation\\Route;\nfinal class SomeClass\n{\n    #[Route(path: '/path', name: 'action')]\n    public function action()\n    {\n    }\n}",
            "<?php\nuse Symfony\\Component\\Routing\\Annotation\\Route;\nfinal class SomeClass\n{\n    /**\n     * @\\Symfony\\Component\\Routing\\Annotation\\Route(path=\"/path\", name=\"action\")\n     */\n    public function action()\n    {\n    }\n}",
        );
    }

    #[test]
    fn turns_a_configured_attribute_into_a_plain_tag_of_an_existing_docblock() {
        check(
            "<?php\nuse Symfony\\Contracts\\Service\\Attribute\\Required;\nfinal class SomeClass\n{\n    /**\n     * Sets it.\n     */\n    #[Required]\n    public function setValue()\n    {\n    }\n}",
            "<?php\nuse Symfony\\Contracts\\Service\\Attribute\\Required;\nfinal class SomeClass\n{\n    /**\n     * Sets it.\n     * @required\n     */\n    public function setValue()\n    {\n    }\n}",
        );
    }

    #[test]
    fn removes_other_attributes_on_a_parameter_too() {
        check(
            "<?php\nfinal class SomeClass\n{\n    #[Deprecated]\n    public function run(\n        #[Language('RegExp')]\n        string $regex\n    ) {\n    }\n}",
            "<?php\nfinal class SomeClass\n{\n    public function run(\n        string $regex\n    ) {\n    }\n}",
        );
    }

    #[test]
    fn puts_a_native_attribute_on_its_own_line() {
        check(
            "<?php\n#[\\Attribute]final class SomeClass\n{\n    #[\\ReturnTypeWillChange]public function getValue()\n    {\n    }\n    #[\\Override]\n    public function run()\n    {\n    }\n}",
            "<?php\n#[\\Attribute]\nfinal class SomeClass\n{\n    #[\\ReturnTypeWillChange]\n    public function getValue()\n    {\n    }\n    #[\\Override]\n    public function run()\n    {\n    }\n}",
        );
    }

    #[test]
    fn works_without_configuration() {
        assert_rule_as(
            &DowngradeAttributeToAnnotation::new(),
            Version::new(8, 0),
            "<?php\n#[\\Attribute]final class SomeClass\n{\n    #[Deprecated]\n    public function run()\n    {\n    }\n}",
            "<?php\n#[\\Attribute]\nfinal class SomeClass\n{\n    public function run()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_configured_attribute_with_a_computed_argument() {
        check(
            "<?php\nuse Symfony\\Component\\Routing\\Annotation\\Route;\nfinal class SomeClass\n{\n    #[Route(path: self::PATH)]\n    public function action()\n    {\n    }\n}",
            "<?php\nuse Symfony\\Component\\Routing\\Annotation\\Route;\nfinal class SomeClass\n{\n    #[Route(path: self::PATH)]\n    public function action()\n    {\n    }\n}",
        );
    }
}
