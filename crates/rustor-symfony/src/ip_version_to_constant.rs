//! Replaces the string version of an Ip constraint attribute with the matching Ip constant - port of Rector's
//! IpVersionToConstantRector.

use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{identifier_name, move_leading_trivia};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::phpstring;
use rustor_base::rule::internal::snippet::parse_expression;
use rustor_base::rule::internal::symfony::is_class_name;

const IP_CLASS: &str = "Symfony\\Component\\Validator\\Constraints\\Ip";

/// The end of a version, and of its constant in symfony/validator 7.1 and before it, where it has one.
const SUFFIXES: &[(&str, &str, Option<&str>)] = &[
    ("", "", Some("")),
    ("_public", "_ONLY_PUBLIC", Some("_ONLY_PUBLIC")),
    ("_no_priv", "_NO_PRIVATE", Some("_NO_PRIV")),
    ("_no_res", "_NO_RESERVED", Some("_NO_RES")),
    ("_no_public", "_NO_PUBLIC", None),
    ("_private", "_ONLY_PRIVATE", None),
    ("_reserved", "_ONLY_RESERVED", None),
];

/// Turns `#[Ip(version: 'all')]` into `#[Ip(version: \...\Ip::ALL)]`.
#[derive(Default)]
pub struct IpVersionToConstant {
    signatures: Option<Arc<Collector>>,
}

impl IpVersionToConstant {
    /// Reads the constants of the installed Ip class.
    pub fn with_collector(signatures: Arc<Collector>) -> Self {
        IpVersionToConstant {
            signatures: Some(signatures),
        }
    }

    /// The constant of a version the installed Ip class declares. With no class known, the one every
    /// symfony/validator since 5.2 has.
    fn constant(&self, version: &str) -> Option<String> {
        let (prefix, rest) = [("4", "V4"), ("6", "V6"), ("all", "ALL")]
            .into_iter()
            .find_map(|(value, prefix)| Some((prefix, version.strip_prefix(value)?)))?;
        let (_, current, old) = SUFFIXES.iter().find(|(suffix, ..)| *suffix == rest)?;
        let old = old.map(|old| format!("{prefix}{old}"));
        match self
            .signatures
            .as_deref()
            .filter(|signatures| signatures.declares(IP_CLASS))
        {
            Some(signatures) => [Some(format!("{prefix}{current}")), old]
                .into_iter()
                .flatten()
                .find(|name| signatures.declares_class_constant(IP_CLASS, name)),
            None => old,
        }
    }
}

impl Rule for IpVersionToConstant {
    fn name(&self) -> &'static str {
        "ip-version-to-constant"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::Attribute(attribute) = node else {
                return true;
            };
            if !attribute
                .name
                .as_ref()
                .is_some_and(|name| is_class_name(name, IP_CLASS))
            {
                return true;
            }
            for argument in attribute.args.iter_mut().flatten() {
                if let Node::Argument(argument) = argument
                    && identifier_name(argument.name.as_ref()) == Some("version")
                    && let Some(Node::ScalarString(literal)) = argument.expr.as_ref()
                    && let Some((version, _)) = phpstring::decode(literal.value.unwrap_or_default())
                    && let Some(constant) = std::str::from_utf8(&version)
                        .ok()
                        .and_then(|version| self.constant(version))
                    && let Some(mut fetch) = parse_expression(arena, &format!("\\{IP_CLASS}::{constant}"))
                {
                    if let Some(literal) = argument.expr.as_ref() {
                        move_leading_trivia(arena, literal, &mut fetch);
                    }
                    argument.expr = Some(fetch);
                    changed = true;
                }
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::IpVersionToConstant;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::{assert_rule, with_root};

    fn property(version: &str) -> String {
        format!(
            "<?php\nuse Symfony\\Component\\Validator\\Constraints as Assert;\nfinal class SomeClass\n{{\n    #[Assert\\Ip(message: 'Invalid', version: {version})]\n    public $ip;\n}}"
        )
    }

    fn check(rule: &IpVersionToConstant, version: &str, constant: &str) {
        assert_rule(
            rule,
            &property(version),
            &property(&format!("\\Symfony\\Component\\Validator\\Constraints\\Ip::{constant}")),
        );
    }

    #[test]
    fn replaces_known_versions() {
        for (version, constant) in [
            ("'all'", "ALL"),
            ("'4'", "V4"),
            ("'6'", "V6"),
            ("'4_public'", "V4_ONLY_PUBLIC"),
            ("'all_no_priv'", "ALL_NO_PRIV"),
        ] {
            check(&IpVersionToConstant::default(), version, constant);
        }
    }

    #[test]
    fn reads_the_constants_of_the_installed_class() {
        let mut collector = Collector::new();
        with_root(
            "<?php\nnamespace Symfony\\Component\\Validator\\Constraints;\nclass Ip\n{\n    public const V4 = '4';\n    public const V4_NO_PRIVATE = '4_no_priv';\n    public const V4_NO_PRIV = self::V4_NO_PRIVATE;\n    public const V4_ONLY_PRIVATE = '4_private';\n}",
            |_, root| collector.collect(root),
        );
        let rule = IpVersionToConstant::with_collector(Arc::new(collector));
        check(&rule, "'4_no_priv'", "V4_NO_PRIVATE");
        check(&rule, "'4_private'", "V4_ONLY_PRIVATE");
        let undeclared = property("'6'");
        assert_rule(&rule, &undeclared, &undeclared);
    }

    #[test]
    fn leaves_other_values_untouched() {
        for version in ["'5'", "'4_private'", "Assert\\Ip::ALL", "$version"] {
            let source = property(version);
            assert_rule(&IpVersionToConstant::default(), &source, &source);
        }
    }
}
