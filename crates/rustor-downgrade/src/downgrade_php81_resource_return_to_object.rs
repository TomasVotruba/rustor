//! Widens an `instanceof` check against a class PHP 8.1 turned a resource into, such as `finfo`, with an
//! `is_resource()` check - port of Rector's DowngradePhp81ResourceReturnToObjectRector.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::resource_return_to_object;
use rustor_base::rule::internal::nodewalk::inspect;

/// The classes whose objects were resources before PHP 8.1.
const RESOURCE_CLASSES: &[&str] = &[
    "finfo",
    r"FTP\Connection",
    r"IMAP\Connection",
    r"PSpell\Config",
    r"PSpell\Dictionary",
    r"LDAP\Connection",
    r"LDAP\Result",
    r"LDAP\ResultEntry",
    r"PgSql\Connection",
    r"PgSql\Result",
    r"PgSql\Lob",
];

/// Prefixes the instanceof checks with `is_resource()`.
#[derive(Default)]
pub struct DowngradePhp81ResourceReturnToObject;

impl Rule for DowngradePhp81ResourceReturnToObject {
    fn name(&self) -> &'static str {
        "downgrade-php81-resource-return-to-object"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["finfo", "connection", "config", "dictionary", "result", "lob"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut has_check = false;
        inspect(root, &mut |node| {
            has_check |= matches!(node, Node::ExprInstanceOf(_));
            !has_check
        });
        if !has_check {
            return false;
        }
        resource_return_to_object(context.arena, root, RESOURCE_CLASSES);
        true
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradePhp81ResourceReturnToObject;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(
            &DowngradePhp81ResourceReturnToObject,
            Version::new(8, 4),
            source,
            expected,
        );
    }

    #[test]
    fn instanceof_resource_classes() {
        check(
            r"<?php

class SomeClass
{
    public function run($obj)
    {
        $obj instanceof \finfo;
        $obj instanceof \PgSql\Lob;
        if (!$obj instanceof \finfo) {
        }
    }
}",
            r"<?php

class SomeClass
{
    public function run($obj)
    {
        is_resource($obj) || $obj instanceof \finfo;
        is_resource($obj) || $obj instanceof \PgSql\Lob;
        if (!(is_resource($obj) || $obj instanceof \finfo)) {
        }
    }
}",
        );
    }

    #[test]
    fn wraps_operand_of_a_tighter_operator() {
        check(
            r"<?php

function run($obj, $expr)
{
    $obj instanceof \finfo && is_resource($expr);
}",
            r"<?php

function run($obj, $expr)
{
    (is_resource($obj) || $obj instanceof \finfo) && is_resource($expr);
}",
        );
    }

    #[test]
    fn skip_already_guarded_and_other_classes() {
        let source = r"<?php

function run($obj)
{
    is_resource($obj) || $obj instanceof \finfo;
    $obj instanceof \stdClass;
}";
        check(source, source);
    }
}
