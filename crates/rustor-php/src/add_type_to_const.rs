//! Adds the native type PHP 8.3 allows on a class constant, read off its literal value: `const NAME = 'x';`
//! becomes `const string NAME = 'x';`.
//!
//! A constant a subclass can redeclare is left alone, since the type would bind the redeclaration too. So only a
//! private constant, a `final` one, or one of a final class qualifies, and no class, interface or trait above may
//! declare the same name: given the project's class signatures, as Rector checks, else outside a private constant
//! the class may not extend, implement or use anything. A class above no scanned file declares does not hold back a
//! private constant. The type is read from syntax, following
//! a fetch of another constant (`B::NAME`, `self::NAME`) to its value when the class that declares it sits in the
//! same file or, given the project's constants, holds a literal elsewhere, and reading a PHP core constant like
//! `PHP_INT_MAX` by its fixed type. Rector's treatClassesAsFinal() option makes every class that is not abstract
//! count as final.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{ExprClassConstFetch, Node, StmtClass, StmtClassConstList, StmtConstant};
use php_parser::token::TokenId;
use php_parser::version::Version;
use php_parser::visitor::leading::leading_token_mut;
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::nodeutil::{has_modifier_in, identifier, identifier_name, node_id, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token, set_leading_trivia, token_text};
use rustor_base::rule::internal::tokens;

use rustor_base::classsignature::Collector;
pub use rustor_base::classsignature::ConstantLookup;

/// Types class constants from their literal values.
#[derive(Default)]
pub struct AddTypeToConst {
    php_version: Option<Version>,
    treat_classes_as_final: bool,
    project_constants: Option<ConstantLookup>,
    signatures: Option<Arc<Collector>>,
}

impl AddTypeToConst {
    pub fn new(php_version: Option<Version>) -> Self {
        AddTypeToConst {
            php_version,
            ..Self::default()
        }
    }

    /// Lets a fetch of a constant declared in another file be typed from that constant's value.
    pub fn with_project_constants(mut self, lookup: ConstantLookup) -> Self {
        self.project_constants = Some(lookup);
        self
    }

    /// Knows the classes and interfaces above a class, so a constant none of them declares can be typed.
    pub fn with_signatures(mut self, signatures: Arc<Collector>) -> Self {
        self.signatures = Some(signatures);
        self
    }

    /// Honours Rector's treatClassesAsFinal(): every class that is not abstract counts as final.
    pub fn treat_classes_as_final(&mut self) {
        self.treat_classes_as_final = true;
    }
}

impl Rule for AddTypeToConst {
    fn name(&self) -> &'static str {
        "add-type-to-const"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 3)))
        {
            return false;
        }

        let mut decisions: HashMap<usize, &'static str> = HashMap::new();
        {
            let mut resolver = ConstantResolver {
                classes: collect_classes(root).unwrap_or_default(),
                visiting: HashSet::new(),
                project_constants: self.project_constants.as_ref(),
                signatures: self.signatures.as_deref(),
            };
            inspect(root, &mut |node| {
                if let Node::StmtClass(class) = node
                    && class.name.is_some()
                {
                    let treated_as_final =
                        self.treat_classes_as_final && !has_modifier_in(class.modifiers.as_deref(), "abstract");
                    resolver.type_constants(class, treated_as_final, &mut decisions);
                }
                true
            });
        }
        if decisions.is_empty() {
            return false;
        }

        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let Some(type_name) = decisions.get(&node_id(node)).copied() else {
                return true;
            };
            if let Node::StmtClassConstList(list) = node {
                let mut type_node = identifier(arena, TokenId::T_STRING, type_name);
                set_leading_trivia(arena, &mut type_node, tokens::whitespace(arena, " "));
                list.r#type = Some(type_node);
            }
            let Some((_, comment)) = docblock::doc_comment(leading_token(node)) else {
                return true;
            };
            if docblock::count_tags(comment, "@var") != 1 {
                return true;
            }
            docblock::remove_tags(arena, leading_token_mut(node), |tag| {
                tag.name == "@var"
                    && tag.description.is_empty()
                    && tag.variable.is_empty()
                    && tag.r#type.eq_ignore_ascii_case(type_name)
            });
            true
        });
        true
    }
}

/// Indexes the classes declared at the top level of a file with at most one namespace, by lowercased name.
fn collect_classes<'t, 'a>(root: &'t Node<'a>) -> Option<HashMap<String, &'t StmtClass<'a>>> {
    let Node::Root(file) = root else {
        return None;
    };
    let mut statements: Vec<&'t Node<'a>> = file.stmts.iter().flatten().collect();
    let mut namespace_count = 0;
    for statement in file.stmts.iter().flatten() {
        if let Node::StmtNamespace(namespace) = statement {
            namespace_count += 1;
            statements.extend(namespace.stmts.iter().flatten());
        }
    }
    if namespace_count > 1 {
        return None;
    }
    let mut classes = HashMap::new();
    for statement in statements {
        if let Node::StmtClass(class) = statement
            && let Some(name) = identifier_name(class.name.as_ref())
        {
            classes.insert(name.to_lowercase(), &**class);
        }
    }
    Some(classes)
}

/// Reads constant values, following fetches of constants declared in the same file.
struct ConstantResolver<'t, 'a, 'l> {
    classes: HashMap<String, &'t StmtClass<'a>>,
    visiting: HashSet<usize>,
    project_constants: Option<&'l ConstantLookup>,
    signatures: Option<&'l Collector>,
}

impl<'t, 'a> ConstantResolver<'t, 'a, '_> {
    fn type_constants(
        &mut self,
        class: &'t StmtClass<'a>,
        treated_as_final: bool,
        decisions: &mut HashMap<usize, &'static str>,
    ) {
        let statements = class.stmts.as_deref().unwrap_or_default();
        // a trait constant must stay compatible with the class one, type included
        let uses_trait = statements
            .iter()
            .any(|statement| matches!(statement, Node::StmtTraitUse(_)));
        if uses_trait && self.signatures.is_none() {
            return;
        }

        let class_final = treated_as_final || has_modifier_in(class.modifiers.as_deref(), "final");
        let class_abstract = has_modifier_in(class.modifiers.as_deref(), "abstract");
        let inherits = uses_trait
            || class.extends.is_some()
            || class
                .implements
                .as_ref()
                .is_some_and(|implements| !implements.is_empty());
        let class_name = attributes_resolved_name(&class.attributes);
        // as in Rector, a constant no class or interface above declares; without the signatures only a private one
        let signatures = self.signatures;
        let guarded_by_ancestor = |list: &StmtClassConstList<'_>| match (signatures, class_name) {
            (Some(signatures), Some(class_name)) => list.consts.iter().flatten().any(|constant| {
                let Node::StmtConstant(constant) = constant else {
                    return true;
                };
                let is_private = has_modifier_in(list.modifiers.as_deref(), "private");
                identifier_name(constant.name.as_ref()).is_none_or(|name| {
                    match signatures.ancestor_declares_constant(class_name, name) {
                        Some(declares) => declares,
                        // an unknown parent, e.g. of a package not installed, never binds a private constant, a trait does
                        None => !is_private || uses_trait,
                    }
                })
            }),
            _ => !has_modifier_in(list.modifiers.as_deref(), "private"),
        };

        for statement in statements {
            let Node::StmtClassConstList(list) = statement else {
                continue;
            };
            if list.r#type.is_some() {
                continue;
            }
            if !has_modifier_in(list.modifiers.as_deref(), "private")
                && (class_abstract || (!class_final && !has_modifier_in(list.modifiers.as_deref(), "final")))
            {
                continue;
            }
            if inherits && guarded_by_ancestor(list) {
                continue;
            }
            if let Some(type_name) = self.list_type(list, class) {
                decisions.insert(node_id(statement), type_name);
            }
        }
    }

    /// The one type every constant of the list evaluates to.
    fn list_type(&mut self, list: &'t StmtClassConstList<'a>, class: &'t StmtClass<'a>) -> Option<&'static str> {
        let mut type_name = None;
        for item in list.consts.iter().flatten() {
            let Node::StmtConstant(constant) = item else {
                return None;
            };
            let value_type = self.value_type(constant, class)?;
            if type_name.is_some_and(|type_name| type_name != value_type) {
                return None;
            }
            type_name = Some(value_type);
        }
        type_name
    }

    /// The native type of a constant's value, guarding against a cycle of constants referencing each other.
    fn value_type(&mut self, constant: &'t StmtConstant<'a>, class: &'t StmtClass<'a>) -> Option<&'static str> {
        let key = std::ptr::from_ref(constant) as usize;
        if !self.visiting.insert(key) {
            return None;
        }
        let result = match &constant.expr {
            Some(Node::ExprClassConstFetch(fetch)) => match self.fetched_constant(fetch, class) {
                Some((target, target_class)) => self.value_type(target, target_class),
                None => self.project_constant_type(fetch),
            },
            expr => literal_type(expr.as_ref()),
        };
        self.visiting.remove(&key);
        result
    }

    /// The constant a `self::NAME` or `B::NAME` fetch reads, declared by the class itself.
    fn fetched_constant(
        &self,
        fetch: &ExprClassConstFetch<'_>,
        class: &'t StmtClass<'a>,
    ) -> Option<(&'t StmtConstant<'a>, &'t StmtClass<'a>)> {
        let class_name = unqualified_name(fetch.class.as_ref())?;
        let target_class = if class_name.eq_ignore_ascii_case("self") {
            class
        } else {
            *self.classes.get(&class_name.to_lowercase())?
        };
        let constant_name = identifier_name(fetch.r#const.as_ref())?;
        for statement in target_class.stmts.iter().flatten() {
            let Node::StmtClassConstList(list) = statement else {
                continue;
            };
            for item in list.consts.iter().flatten() {
                if let Node::StmtConstant(constant) = item
                    && identifier_name(constant.name.as_ref()) == Some(constant_name)
                {
                    return Some((constant, target_class));
                }
            }
        }
        None
    }

    /// Types a fetch of a constant another file declares, from the literal it holds.
    fn project_constant_type(&self, fetch: &ExprClassConstFetch<'_>) -> Option<&'static str> {
        let lookup = self.project_constants?;
        let class = fetch.class.as_ref()?;
        if !matches!(
            class,
            Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)
        ) {
            return None;
        }
        let class_name = resolved_name(class)?;
        let bare = class_name.strip_prefix('\\').unwrap_or(class_name);
        if matches!(bare.to_lowercase().as_str(), "self" | "static" | "parent") {
            return None;
        }
        let constant_name = identifier_name(fetch.r#const.as_ref())?;
        native_type(&lookup(class_name, constant_name)?)
    }
}

/// The single part of an unqualified name.
fn unqualified_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::Name(name)) = node else {
        return None;
    };
    match name.parts.as_deref()? {
        [Node::NamePart(part)] => Some(text(part.value)),
        _ => None,
    }
}

fn native_type(type_name: &str) -> Option<&'static str> {
    ["string", "int", "float", "array", "bool", "null"]
        .into_iter()
        .find(|known| *known == type_name)
}

/// The native type of a constant value told by its syntax.
fn literal_type(expr: Option<&Node<'_>>) -> Option<&'static str> {
    match expr? {
        Node::ScalarString(_) | Node::ExprBinaryConcat(_) => Some("string"),
        // a heredoc or nowdoc of plain text, as Rector reads a string literal
        Node::ScalarHeredoc(heredoc) => heredoc
            .parts
            .iter()
            .flatten()
            .all(|part| matches!(part, Node::ScalarEncapsedStringPart(_)))
            .then_some("string"),
        // the scanner already reads an integer literal past PHP_INT_MAX as a float
        Node::ScalarLnumber(_) => Some("int"),
        Node::ScalarDnumber(_) => Some("float"),
        Node::ExprArray(_) => Some("array"),
        Node::ExprUnaryMinus(node) => numeric_type(node.expr.as_ref()),
        Node::ExprUnaryPlus(node) => numeric_type(node.expr.as_ref()),
        Node::ExprConstFetch(node) => {
            let name = node.r#const.as_ref().map(token_text).unwrap_or_default();
            let name = name.strip_prefix('\\').unwrap_or(&name);
            match name.to_lowercase().as_str() {
                "true" | "false" => return Some("bool"),
                "null" => return Some("null"),
                _ => {}
            }
            core_constant_type(name)
        }
        _ => None,
    }
}

/// The types of the PHP core constants, which hold the same type on every build. The names are case-sensitive.
fn core_constant_type(name: &str) -> Option<&'static str> {
    match name {
        "PHP_INT_MAX"
        | "PHP_INT_MIN"
        | "PHP_INT_SIZE"
        | "PHP_FLOAT_DIG"
        | "PHP_MAJOR_VERSION"
        | "PHP_MINOR_VERSION"
        | "PHP_RELEASE_VERSION"
        | "PHP_VERSION_ID" => Some("int"),
        "PHP_FLOAT_EPSILON" | "PHP_FLOAT_MAX" | "PHP_FLOAT_MIN" => Some("float"),
        "PHP_EOL" | "PHP_OS" | "PHP_OS_FAMILY" | "PHP_VERSION" | "DIRECTORY_SEPARATOR" | "PATH_SEPARATOR" => {
            Some("string")
        }
        _ => None,
    }
}

fn numeric_type(operand: Option<&Node<'_>>) -> Option<&'static str> {
    match operand {
        Some(operand @ (Node::ScalarLnumber(_) | Node::ScalarDnumber(_))) => literal_type(Some(operand)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn types_each_literal_kind_in_a_final_class() {
        assert_rule(
            &AddTypeToConst::default(),
            r#"<?php final class A {
    public const S = 'a';
    public const I = 1;
    public const F = 1.5;
    public const B = false;
    public const N = null;
    public const L = [1];
    public const C = self::S . 'b';
}"#,
            r#"<?php final class A {
    public const string S = 'a';
    public const int I = 1;
    public const float F = 1.5;
    public const bool B = false;
    public const null N = null;
    public const array L = [1];
    public const string C = self::S . 'b';
}"#,
        );
    }

    #[test]
    fn types_a_heredoc_and_a_nowdoc() {
        assert_rule(
            &AddTypeToConst::default(),
            "<?php final class A {\n    private const H = <<<TEXT\n        a\n        TEXT;\n    private const N = <<<'LUA'\n        b\n        LUA;\n    private const E = <<<'LUA'\n        LUA;\n}",
            "<?php final class A {\n    private const string H = <<<TEXT\n        a\n        TEXT;\n    private const string N = <<<'LUA'\n        b\n        LUA;\n    private const string E = <<<'LUA'\n        LUA;\n}",
        );
    }

    #[test]
    fn types_a_signed_number() {
        assert_rule(
            &AddTypeToConst::default(),
            "<?php final class A { const MINUS = -1; const PLUS = +1.5; }",
            "<?php final class A { const int MINUS = -1; const float PLUS = +1.5; }",
        );
    }

    #[test]
    fn types_a_private_constant_of_an_open_class() {
        assert_rule(
            &AddTypeToConst::default(),
            "<?php class A { private const A = 1; public const B = 'b'; protected const C = 'c'; }",
            "<?php class A { private const int A = 1; public const B = 'b'; protected const C = 'c'; }",
        );
    }

    #[test]
    fn types_a_final_constant_of_an_open_class() {
        assert_rule(
            &AddTypeToConst::default(),
            "<?php class A { final public const A = 'a'; }",
            "<?php class A { final public const string A = 'a'; }",
        );
    }

    #[test]
    fn types_a_private_constant_of_a_child_class() {
        assert_rule(
            &AddTypeToConst::default(),
            "<?php class A extends B implements C { private const A = 1; }",
            "<?php class A extends B implements C { private const int A = 1; }",
        );
    }

    #[test]
    fn types_a_list_of_the_same_type() {
        assert_rule(
            &AddTypeToConst::default(),
            "<?php final class A { public const A = 'a', B = 'b'; }",
            "<?php final class A { public const string A = 'a', B = 'b'; }",
        );
    }

    #[test]
    fn drops_a_var_tag_restating_the_type() {
        assert_rule(
            &AddTypeToConst::default(),
            r#"<?php final class A {
    /**
     * @var int
     */
    private const A = 1;
}"#,
            r#"<?php final class A {
    private const int A = 1;
}"#,
        );
    }

    #[test]
    fn keeps_a_var_tag_with_a_description() {
        assert_rule(
            &AddTypeToConst::default(),
            r#"<?php final class A {
    /** @var int the answer */
    private const A = 42;
}"#,
            r#"<?php final class A {
    /** @var int the answer */
    private const int A = 42;
}"#,
        );
    }

    #[test]
    fn leaves_a_list_of_mixed_types_untouched() {
        let source = "<?php final class A { public const A = 'a', B = 1; }";
        assert_rule(&AddTypeToConst::default(), source, source);
    }

    #[test]
    fn leaves_a_public_constant_of_an_open_class_untouched() {
        let source = "<?php class A { public const A = 'a'; }";
        assert_rule(&AddTypeToConst::default(), source, source);
    }

    #[test]
    fn leaves_a_final_class_with_a_parent_untouched() {
        let source = "<?php final class A extends B { public const A = 'a'; }";
        assert_rule(&AddTypeToConst::default(), source, source);
    }

    #[test]
    fn types_a_constant_no_ancestor_declares() {
        let source = |name: &str, scale: &str| {
            format!(
                r#"<?php

namespace App;

interface Named
{{
    public const LABEL = 'named';
}}

class Base
{{
    public const KIND = 'base';
}}

trait Sized
{{
    public const SIZE = 2;
}}

final class Point extends Base implements Named
{{
    use Sized;

    public const {name} = 'point';

    public const KIND = 'point';

    public const LABEL = 'point';

    public const SIZE = 2;

    private const {scale} = 2;
}}
"#
            )
        };
        let before = source("NAME", "SCALE");
        let mut collector = Collector::new();
        rustor_base::testing::with_root(&before, |_, root| collector.collect(root));
        assert_rule(
            &AddTypeToConst::new(None).with_signatures(Arc::new(collector)),
            &before,
            &source("string NAME", "int SCALE"),
        );
    }

    #[test]
    fn types_a_private_constant_of_a_child_of_an_unknown_class() {
        let source = |types: [&str; 2]| {
            format!(
                "<?php
class A extends \\Vendor\\Installer {{ private const {} = '7.0'; final public const LABEL = 'a'; }}
trait T {{}}
class B extends \\Vendor\\Installer {{ use T; private const {} = 'b'; }}
",
                types[0], types[1]
            )
        };
        let before = source(["VERSION", "NAME"]);
        let mut collector = Collector::new();
        rustor_base::testing::with_root(&before, |_, root| collector.collect(root));
        assert_rule(
            &AddTypeToConst::new(None).with_signatures(Arc::new(collector)),
            &before,
            &source(["string VERSION", "NAME"]),
        );
    }

    #[test]
    fn reads_the_constants_of_nested_and_vendor_traits() {
        let source = |types: [&str; 2]| {
            format!(
                "<?php
trait Inner {{ const SHARED = 'x'; }}
trait Outer {{ use Inner; }}
final class A {{ use Outer; use \\Vendor\\LoggerAwareTrait; private const {} = 'a'; private const {} = 'b'; }}
",
                types[0], types[1]
            )
        };
        let before = source(["OWN", "SHARED"]);
        let mut collector = Collector::new();
        rustor_base::testing::with_root(&before, |_, root| collector.collect(root));
        assert_rule(
            &AddTypeToConst::new(None).with_signatures(Arc::new(collector)),
            &before,
            &source(["string OWN", "SHARED"]),
        );
    }

    #[test]
    fn leaves_a_final_class_with_an_interface_untouched() {
        let source = "<?php final class A implements B { public const A = 'a'; }";
        assert_rule(&AddTypeToConst::default(), source, source);
    }

    #[test]
    fn leaves_a_class_using_a_trait_untouched() {
        let source = "<?php final class A { use T; private const A = 'a'; }";
        assert_rule(&AddTypeToConst::default(), source, source);
    }

    #[test]
    fn leaves_a_final_constant_of_an_abstract_class_untouched() {
        let source = "<?php abstract class A { final public const A = 'a'; }";
        assert_rule(&AddTypeToConst::default(), source, source);
    }

    #[test]
    fn leaves_a_constant_fetch_untouched() {
        let source = "<?php final class A { const A = FOO; const B = B::C; const C = php_int_max; }";
        assert_rule(&AddTypeToConst::default(), source, source);
    }

    #[test]
    fn types_a_fetch_of_a_core_constant() {
        assert_rule(
            &AddTypeToConst::default(),
            r#"<?php namespace App; final class A { const A = PHP_INT_MAX; const B = \PHP_EOL; const C = PHP_FLOAT_EPSILON; }"#,
            r#"<?php namespace App; final class A { const int A = PHP_INT_MAX; const string B = \PHP_EOL; const float C = PHP_FLOAT_EPSILON; }"#,
        );
    }

    #[test]
    fn types_a_fetch_of_a_constant_declared_in_the_same_file() {
        assert_rule(
            &AddTypeToConst::default(),
            r#"<?php final class A { const A = B::B; const S = self::A; }
class B { const B = C::C; }
class C { const C = 'c'; }"#,
            r#"<?php final class A { const string A = B::B; const string S = self::A; }
class B { const B = C::C; }
class C { const C = 'c'; }"#,
        );
    }

    #[test]
    fn leaves_a_fetch_of_an_inherited_or_imported_constant_untouched() {
        let source = r#"<?php use Other\D; final class A { const A = B::C; const D = D::D; }
class B extends C {}
class C { const C = 'c'; }"#;
        assert_rule(&AddTypeToConst::default(), source, source);
    }

    #[test]
    fn leaves_constants_referencing_each_other_in_a_cycle_untouched() {
        let source = "<?php final class A { const A = self::B; const B = self::A; }";
        assert_rule(&AddTypeToConst::default(), source, source);
    }

    #[test]
    fn leaves_an_arithmetic_value_untouched() {
        let source = "<?php final class A { const A = 1 + 1; }";
        assert_rule(&AddTypeToConst::default(), source, source);
    }

    #[test]
    fn types_an_integer_literal_overflowing_to_float_as_float() {
        assert_rule(
            &AddTypeToConst::default(),
            "<?php final class A { const A = 9223372036854775808; const B = 0xFFFFFFFFFFFFFFFF; }",
            "<?php final class A { const float A = 9223372036854775808; const float B = 0xFFFFFFFFFFFFFFFF; }",
        );
    }

    #[test]
    fn types_the_largest_integer_literal() {
        assert_rule(
            &AddTypeToConst::default(),
            "<?php final class A { const A = 9_223_372_036_854_775_807; const B = 0777; }",
            "<?php final class A { const int A = 9_223_372_036_854_775_807; const int B = 0777; }",
        );
    }

    #[test]
    fn leaves_an_already_typed_constant_untouched() {
        let source = "<?php final class A { const string|int A = 'a'; }";
        assert_rule(&AddTypeToConst::default(), source, source);
    }

    #[test]
    fn leaves_interface_enum_and_anonymous_class_constants_untouched() {
        let source =
            "<?php interface I { const A = 1; } enum E { const A = 1; } $a = new class { private const A = 1; };";
        assert_rule(&AddTypeToConst::default(), source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php final class A { const A = 'a'; }";
        assert_rule(&AddTypeToConst::new(Some(Version::new(8, 2))), source, source);
    }

    #[test]
    fn treats_classes_as_final() {
        let mut rule = AddTypeToConst::default();
        rule.treat_classes_as_final();
        assert_rule(
            &rule,
            "<?php class A { const A = 'a'; } abstract class B { const B = 'b'; }",
            "<?php class A { const string A = 'a'; } abstract class B { const B = 'b'; }",
        );
    }

    #[test]
    fn types_project_constant_fetch() {
        let lookup: ConstantLookup = Arc::new(|class_name, constant_name| {
            (class_name == "Other\\Source" && constant_name == "NAME").then(|| "string".to_string())
        });
        assert_rule(
            &AddTypeToConst::default().with_project_constants(lookup),
            "<?php namespace App;\nuse Other\\Source;\nfinal class A {\n    const S = Source::NAME;\n    const U = Source::MISSING;\n}",
            "<?php namespace App;\nuse Other\\Source;\nfinal class A {\n    const string S = Source::NAME;\n    const U = Source::MISSING;\n}",
        );
    }
}
