//! Types an untyped private property of a PHPUnit test case with the class its
//! `@var` tag names, when `setUp()` assigns it from a `->getRepository(...)`
//! call. Requires PHP 7.4+; see setupvartype for the safety checks.

use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::version::Version;

use crate::classresolver::Registry;
use crate::rector::{FileContext, Rule};
use crate::rule::internal::setupvartype;

/// Types test properties `setUp()` fills from a repository.
#[derive(Default)]
pub struct AddPrivatePropertyGetRepositoryType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl AddPrivatePropertyGetRepositoryType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddPrivatePropertyGetRepositoryType {
            php_version,
            class_registry: None,
        }
    }

    /// Resolves subclasses and `@var` classes against project-wide data.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        AddPrivatePropertyGetRepositoryType {
            php_version,
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for AddPrivatePropertyGetRepositoryType {
    fn name(&self) -> &'static str {
        "add-private-property-get-repository-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        setupvartype::apply(
            context.arena,
            root,
            self.php_version,
            self.class_registry.as_deref(),
            &|expr| setupvartype::method_name(expr).is_some_and(|name| name == "getrepository"),
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use super::AddPrivatePropertyGetRepositoryType;
    use crate::testing::assert_rule;

    const TYPED: &str = "    private \\App\\Mailer $mailer;";
    const UNTYPED: &str = "    /** @var Mailer */\n    private $mailer;";

    fn source(property: &str, value: &str) -> String {
        format!(
            "<?php
namespace Tests;

use App\\Mailer;
use PHPUnit\\Framework\\TestCase;

final class MailerTest extends TestCase
{{
{property}

    protected function setUp(): void
    {{
        $this->mailer = {value};
    }}
}}"
        )
    }

    fn check(value: &str, expected: &str) {
        assert_rule(
            &AddPrivatePropertyGetRepositoryType::default(),
            &source(UNTYPED, value),
            &source(expected, value),
        );
    }

    #[test]
    fn types_from_this_em_get_repository() {
        check("$this->em->getRepository(Mail::class)", TYPED);
    }

    #[test]
    fn types_from_a_chained_get_repository() {
        check(
            "static::getContainer()->get('doctrine')->getRepository(Mail::class)",
            TYPED,
        );
    }

    #[test]
    fn leaves_new_untouched() {
        check("new Mailer()", UNTYPED);
    }

    #[test]
    fn leaves_another_call_untouched() {
        check("$this->em->find(Mail::class, 1)", UNTYPED);
    }
}
