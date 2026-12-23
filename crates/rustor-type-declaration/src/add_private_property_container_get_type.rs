//! Types an untyped private property of a PHPUnit test case with the class its
//! `@var` tag names, when `setUp()` assigns it from a container fetch:
//! `static::getContainer()->get(...)`, `$this->getContainer()->get(...)`,
//! `$this->container->get(...)` or `$this->get(...)`. Requires PHP 7.4+; see
//! setupvartype for the safety checks.

use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::localcallee::is_this;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect;
use rustor_base::rule::internal::setupvartype;

/// Types test properties `setUp()` fetches from the container.
#[derive(Default)]
pub struct AddPrivatePropertyContainerGetType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl AddPrivatePropertyContainerGetType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddPrivatePropertyContainerGetType {
            php_version,
            class_registry: None,
        }
    }

    /// Resolves subclasses and `@var` classes against project-wide data.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        AddPrivatePropertyContainerGetType {
            php_version,
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for AddPrivatePropertyContainerGetType {
    fn name(&self) -> &'static str {
        "add-private-property-container-get-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["setup"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 4)))
            || !declares_set_up(root)
        {
            return false;
        }
        setupvartype::apply(
            context.arena,
            root,
            self.php_version,
            self.class_registry.as_deref(),
            &is_container_get,
        )
    }
}

/// Whether a class declares `setUp()`, the only method the setup typing reads.
fn declares_set_up(root: &Node<'_>) -> bool {
    let mut found = false;
    inspect(root, &mut |node| {
        if let Node::StmtClass(class) = node
            && class.stmts.iter().flatten().any(|statement| {
                matches!(statement, Node::StmtClassMethod(method)
                    if identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("setUp")))
            })
        {
            found = true;
        }
        !found
    });
    found
}

fn is_container_get(expr: &Node<'_>) -> bool {
    if setupvartype::method_name(expr).as_deref() != Some("get") {
        return false;
    }
    let Node::ExprMethodCall(call) = expr else {
        return false;
    };
    let is_named = |name: Option<&str>, expected: &str| name.is_some_and(|name| name.eq_ignore_ascii_case(expected));
    match &call.var {
        Some(Node::ExprStaticCall(caller)) => is_named(identifier_name(caller.call.as_ref()), "getContainer"),
        Some(Node::ExprMethodCall(caller)) => is_named(identifier_name(caller.method.as_ref()), "getContainer"),
        Some(Node::ExprPropertyFetch(caller)) => is_named(identifier_name(caller.prop.as_ref()), "container"),
        caller => is_this(caller.as_ref()),
    }
}

#[cfg(test)]
mod tests {
    use super::AddPrivatePropertyContainerGetType;
    use rustor_base::testing::assert_rule;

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
            &AddPrivatePropertyContainerGetType::default(),
            &source(UNTYPED, value),
            &source(expected, value),
        );
    }

    #[test]
    fn types_from_static_get_container_get() {
        check("static::getContainer()->get(Mailer::class)", TYPED);
    }

    #[test]
    fn types_from_this_get_container_get() {
        check("$this->getContainer()->get(Mailer::class)", TYPED);
    }

    #[test]
    fn types_from_this_container_get() {
        check("$this->container->get('mailer')", TYPED);
    }

    #[test]
    fn types_from_this_get() {
        check("$this->get(Mailer::class)", TYPED);
    }

    #[test]
    fn leaves_new_untouched() {
        check("new Mailer()", UNTYPED);
    }

    #[test]
    fn leaves_another_getter_untouched() {
        check("$this->registry->get(Mailer::class)", UNTYPED);
    }
}
