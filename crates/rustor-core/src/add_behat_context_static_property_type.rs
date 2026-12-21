//! Types an untyped static property of a Behat context as the nullable class
//! its `@var` tag names, defaulting it to null - port of Rector's
//! TypedStaticPropertyInBehatContextRector. Behat builds a fresh context per
//! scenario, so such a property carries state across them and starts out null.
//! The class must be known to exist; the `@var` tag goes when it says nothing
//! more. Requires PHP 7.4+.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Node, StmtPropertyList, is_reserved_type};
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{self, TagLine};
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::jmspropertytype::null_default;
use rustor_base::rule::internal::nodeutil::name_text;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::propertyinit::has_modifier;
use rustor_base::rule::internal::scope;
use rustor_base::rule::internal::setupvartype::add_property_type;
use rustor_base::rule::internal::types::Types;

/// Behat's Context interface and the vendor contexts known to implement it.
const CONTEXT_TYPES: [&str; 2] = [
    "Behat\\Behat\\Context\\Context",
    "Behat\\MinkExtension\\Context\\RawMinkContext",
];

/// Types static Behat context properties from their `@var` class.
#[derive(Default)]
pub struct AddBehatContextStaticPropertyType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl AddBehatContextStaticPropertyType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddBehatContextStaticPropertyType {
            php_version,
            class_registry: None,
        }
    }

    /// Resolves contexts and `@var` classes against project-wide data.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        AddBehatContextStaticPropertyType {
            php_version,
            class_registry: Some(class_registry),
        }
    }
}

/// How to type one property list.
struct Typing {
    class_name: String,
    add_default: bool,
    drop_tag: bool,
}

impl Rule for AddBehatContextStaticPropertyType {
    fn name(&self) -> &'static str {
        "add-behat-context-static-property-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["@var"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 4)))
        {
            return false;
        }
        let class_registry = self.class_registry.as_deref();
        let imports = docclass::collect(root);
        let mut typings = HashMap::new();
        {
            let resolver = context.object_types(root, class_registry);
            scope::walk(root, &mut |node, scope| {
                let Node::StmtClass(class) = node else {
                    return;
                };
                if (class.extends.is_none() && class.implements.as_ref().is_none_or(|names| names.is_empty()))
                    || !is_context(&resolver, &scope.class_name)
                {
                    return;
                }
                for statement in class.stmts.iter().flatten() {
                    if let Node::StmtPropertyList(list) = statement
                        && let Some(typing) = typing(list, &imports, class_registry)
                    {
                        typings.insert(std::ptr::from_ref::<StmtPropertyList<'_>>(list) as usize, typing);
                    }
                }
            });
        }
        if typings.is_empty() {
            return false;
        }

        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let Node::StmtPropertyList(list) = node else {
                return true;
            };
            let Some(typing) = typings.get(&(std::ptr::from_ref::<StmtPropertyList<'_>>(list) as usize)) else {
                return true;
            };
            add_property_type(arena, list, &format!("?\\{}", typing.class_name));
            if typing.add_default
                && let Some(Node::StmtProperty(property)) = list.props.as_mut().and_then(|props| props.first_mut())
            {
                let (equal, null) = null_default(arena);
                property.equal_tkn = Some(equal);
                property.expr = Some(null);
            }
            if typing.drop_tag {
                docblock::remove_tags(arena, docblock::property_leading_token_mut(list), |tag| {
                    tag.name == "@var"
                });
            }
            false
        });
        true
    }
}

fn is_context(resolver: &Types<'_>, class_name: &str) -> bool {
    CONTEXT_TYPES
        .iter()
        .any(|context_type| resolver.is_subtype(class_name, context_type))
}

fn typing(list: &StmtPropertyList<'_>, imports: &Imports, class_registry: Option<&Registry>) -> Option<Typing> {
    if list.r#type.is_some() || list.hooks.is_some() || !has_modifier(list.modifiers.as_deref(), "static") {
        return None;
    }
    let [Node::StmtProperty(property)] = list.props.as_deref()? else {
        return None;
    };
    if property.expr.as_ref().is_some_and(|expr| !is_null(expr)) {
        return None;
    }
    let Some(Node::ExprVariable(variable)) = &property.var else {
        return None;
    };
    if !matches!(variable.name, Some(Node::Identifier(_))) {
        return None;
    }

    let (_, comment) = docblock::doc_comment(docblock::property_leading_token(list))?;
    if docblock::count_tags(comment, "@var") != 1 {
        return None;
    }
    let mut var_tag = TagLine::default();
    for line in comment.split('\n') {
        if let Some(tag) = docblock::parse_tag_line(line)
            && tag.name == "@var"
        {
            var_tag = tag;
        }
    }
    if var_tag.r#type.is_empty() || is_reserved_type(&var_tag.r#type) {
        return None;
    }
    let class_name = imports.resolve(&var_tag.r#type)?;
    if !imports.known_in(&class_name, class_registry) {
        return None;
    }
    Some(Typing {
        class_name,
        add_default: property.expr.is_none(),
        drop_tag: var_tag.description.is_empty(),
    })
}

fn is_null(expr: &Node<'_>) -> bool {
    match expr {
        Node::ExprConstFetch(fetch) => fetch
            .r#const
            .as_ref()
            .is_some_and(|name| name_text(name).eq_ignore_ascii_case("null")),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::{Config, parse};

    use super::AddBehatContextStaticPropertyType;
    use rustor_base::classresolver::Registry;
    use rustor_base::rector::{FileContext, Rule};
    use rustor_base::testing::print;

    const HEADER: &str = "<?php

namespace App\\Behat;

use Behat\\Behat\\Context\\Context;
use App\\Service\\SomeObject;

";

    fn apply_and_print(source: &str, php_version: Version) -> String {
        let arena = Arena::new();
        let result = parse(
            &arena,
            source.as_bytes(),
            Config {
                version: Some(Version::new(8, 4)),
            },
        )
        .expect("supported version");
        let mut root = result.root.expect("root node");
        let context = FileContext::new(&arena, &mut root);
        let mut registry = Registry::new();
        registry.collect(&root);
        let before = print(&root);
        let changed = AddBehatContextStaticPropertyType::with_registry(Some(php_version), Arc::new(registry))
            .apply(&mut root, &context);
        let after = print(&root);
        assert!(changed || before == after, "changed the tree but returned false");
        after
    }

    fn check(body: &str, expected_body: Option<&str>) {
        let source = format!("{HEADER}{body}");
        let expected = format!("{HEADER}{}", expected_body.unwrap_or(body));
        let actual = apply_and_print(&source, Version::new(8, 4));
        assert_eq!(actual, expected, "\nexpected:\n{expected}\n\ngot:\n{actual}");
    }

    #[test]
    fn types_a_static_property_from_its_var_tag() {
        check(
            "final class FeatureContext implements Context
{
    /**
     * @var SomeObject
     */
    public static $someStaticProperty;
}",
            Some(
                "final class FeatureContext implements Context
{
    public static ?\\App\\Service\\SomeObject $someStaticProperty = null;
}",
            ),
        );
    }

    #[test]
    fn keeps_a_null_default_and_a_described_tag() {
        check(
            "final class FeatureContext implements Context
{
    /**
     * @var SomeObject shared across scenarios
     */
    private static $someStaticProperty = null;
}",
            Some(
                "final class FeatureContext implements Context
{
    /**
     * @var SomeObject shared across scenarios
     */
    private static ?\\App\\Service\\SomeObject $someStaticProperty = null;
}",
            ),
        );
    }

    #[test]
    fn skips_a_non_static_property() {
        check(
            "final class FeatureContext implements Context
{
    /**
     * @var SomeObject
     */
    public $someProperty;
}",
            None,
        );
    }

    #[test]
    fn skips_a_non_null_default() {
        check(
            "final class FeatureContext implements Context
{
    /**
     * @var SomeObject
     */
    public static $someStaticProperty = [];
}",
            None,
        );
    }

    #[test]
    fn skips_a_scalar_tag() {
        check(
            "final class FeatureContext implements Context
{
    /**
     * @var string
     */
    public static $name;
}",
            None,
        );
    }

    #[test]
    fn skips_a_class_that_is_no_context() {
        check(
            "final class NotContext
{
    /**
     * @var SomeObject
     */
    public static $someStaticProperty;
}",
            None,
        );
    }

    #[test]
    fn skips_a_class_not_known_to_exist() {
        check(
            "final class FeatureContext implements Context
{
    /**
     * @var Missing
     */
    public static $someStaticProperty;
}",
            None,
        );
    }

    #[test]
    fn skips_before_php_74() {
        let source = format!(
            "{HEADER}final class FeatureContext implements Context
{{
    /**
     * @var SomeObject
     */
    public static $someStaticProperty;
}}"
        );
        assert_eq!(apply_and_print(&source, Version::new(7, 3)), source);
    }
}
