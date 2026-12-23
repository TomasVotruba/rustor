//! Downgrades an instanceof check against one of the classes PHP 8.0 returns where older versions returned a
//! resource - a curl handle, a GD image, a socket and the rest - by also accepting the resource.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::resource_return_to_object;
use rustor_base::rule::internal::nodewalk::inspect;

/// The classes PHP 8.0 turned resources into.
const RESOURCE_CLASSES: &[&str] = &[
    "CurlHandle",
    "CurlMultiHandle",
    "CurlShareHandle",
    "Socket",
    "GdImage",
    "XMLWriter",
    "XMLParser",
    "EnchantBroker",
    "EnchantDictionary",
    "OpenSSLCertificate",
    "OpenSSLCertificateSigningRequest",
    "Shmop",
    "SysvMessageQueue",
    "SysvSemaphore",
    "SysvSharedMemory",
    "InflateContext",
    "DeflateContext",
];

/// Prefixes the instanceof checks with `is_resource()`.
#[derive(Default)]
pub struct DowngradePhp80ResourceReturnToObject;

impl Rule for DowngradePhp80ResourceReturnToObject {
    fn name(&self) -> &'static str {
        "downgrade-php80-resource-return-to-object"
    }

    fn needles(&self) -> &'static [&'static str] {
        &[
            "curl",
            "socket",
            "gdimage",
            "xmlwriter",
            "xmlparser",
            "enchant",
            "openssl",
            "shmop",
            "sysv",
            "inflatecontext",
            "deflatecontext",
        ]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut found = false;
        inspect(root, &mut |node| {
            found |= matches!(node, Node::ExprInstanceOf(_));
            !found
        });
        if !found {
            return false;
        }
        resource_return_to_object(context.arena, root, RESOURCE_CLASSES);
        true
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradePhp80ResourceReturnToObject;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(
            &DowngradePhp80ResourceReturnToObject,
            Version::new(8, 0),
            source,
            expected,
        );
    }

    #[test]
    fn accepts_the_resource_too() {
        check(
            r"<?php function run($obj) { $obj instanceof \CurlHandle; }",
            r"<?php function run($obj) { is_resource($obj) || $obj instanceof \CurlHandle; }",
        );
    }

    #[test]
    fn parenthesizes_inside_a_tighter_operator() {
        check(
            r"<?php $obj instanceof \GdImage && rand(0, 1) === 1;",
            r"<?php (is_resource($obj) || $obj instanceof \GdImage) && rand(0, 1) === 1;",
        );
    }

    #[test]
    fn skips_a_check_combined_with_is_resource_on_the_same_value() {
        let source = r"<?php if (!$image instanceof \GdImage && !(\is_resource($image) && \get_resource_type($image) === 'gd')) {}";
        check(source, source);
    }

    #[test]
    fn skips_another_class() {
        let source = r"<?php $obj instanceof \stdClass;";
        check(source, source);
    }

    #[test]
    fn skips_a_value_with_side_effects() {
        let source = r"<?php $this->handle() instanceof \CurlHandle;";
        check(source, source);
    }
}
