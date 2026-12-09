//! Collects the fully qualified names of classes turned into test doubles by
//! PHPUnit, Prophecy or Mockery: the first `::class` argument of a
//! double-creating call. A mocked class must stay extendable.

use std::collections::HashSet;

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;

use super::doctrine::last_name_part;
use super::nodeutil::identifier_name;
use super::nodewalk::inspect;

/// The PHPUnit and Prophecy methods whose first `::class` argument names the
/// mocked class, matched regardless of the receiver.
const PHPUNIT_MOCK_METHODS: &[&str] = &[
    "createMock",
    "createStub",
    "createPartialMock",
    "createConfiguredMock",
    "getMockBuilder",
    "getMockForAbstractClass",
    "prophesize",
];

/// The Mockery static methods, honoured only on the `Mockery` receiver.
const MOCKERY_MOCK_METHODS: &[&str] = &["mock", "spy", "namedMock"];

/// The mocked classes of one or more files.
#[derive(Debug, Default)]
pub struct Collector {
    mocked: HashSet<String>,
}

impl Collector {
    pub fn new() -> Self {
        Collector::default()
    }

    /// Records every class mocked under root, whose names must be resolved.
    pub fn collect(&mut self, root: &Node<'_>) {
        inspect(root, &mut |node| {
            match node {
                Node::ExprMethodCall(call) => {
                    if identifier_name(call.method.as_ref()).is_some_and(|name| PHPUNIT_MOCK_METHODS.contains(&name)) {
                        self.record_first_class_argument(call.args.as_deref().unwrap_or_default());
                    }
                }
                Node::ExprStaticCall(call) => {
                    let Some(call_name) = identifier_name(call.call.as_ref()) else {
                        return true;
                    };
                    // the `static` keyword parses as an identifier
                    let mut receiver = last_name_part(call.class.as_ref());
                    if receiver.is_empty() {
                        receiver = identifier_name(call.class.as_ref()).unwrap_or_default();
                    }
                    if (PHPUNIT_MOCK_METHODS.contains(&call_name) && matches!(receiver, "self" | "static" | "parent"))
                        || (receiver == "Mockery" && MOCKERY_MOCK_METHODS.contains(&call_name))
                    {
                        self.record_first_class_argument(call.args.as_deref().unwrap_or_default());
                    }
                }
                _ => {}
            }
            true
        });
    }

    /// Folds in a collector of other files.
    pub fn merge(&mut self, other: Collector) {
        self.mocked.extend(other.mocked);
    }

    /// Whether any collected file mocks the class.
    pub fn is_mocked(&self, class_fqn: &str) -> bool {
        self.mocked.contains(class_fqn)
    }

    fn record_first_class_argument(&mut self, arguments: &[Node<'_>]) {
        let Some(Node::Argument(argument)) = arguments.first() else {
            return;
        };
        let Some(Node::ExprClassConstFetch(fetch)) = &argument.expr else {
            return;
        };
        if identifier_name(fetch.r#const.as_ref()) != Some("class") {
            return;
        }
        if let Some(class_fqn) = fetch.class.as_ref().and_then(resolved_name) {
            self.mocked.insert(class_fqn.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Collector;
    use crate::testing::with_root;

    fn is_mocked(source: &str, class: &str) -> bool {
        with_root(source, |_, root| {
            let mut collector = Collector::new();
            collector.collect(root);
            collector.is_mocked(class)
        })
    }

    #[test]
    fn records_the_first_class_argument_of_a_double_creating_call() {
        assert!(is_mocked(
            "<?php\n$this->createMock(App\\Mailer::class);",
            "App\\Mailer"
        ));
        assert!(is_mocked("<?php\n$this->createStub(App\\Clock::class);", "App\\Clock"));
        assert!(is_mocked(
            "<?php\n$this->getMockBuilder(App\\Repository::class);",
            "App\\Repository"
        ));
        assert!(is_mocked(
            "<?php\n$this->prophesize(App\\Service::class);",
            "App\\Service"
        ));
        assert!(is_mocked("<?php\nMockery::mock(App\\Payment::class);", "App\\Payment"));
        assert!(is_mocked(
            "<?php\n$this->createMock(\\App\\Mailer::class);",
            "App\\Mailer"
        ));
        assert!(is_mocked("<?php\nself::createMock(App\\Mailer::class);", "App\\Mailer"));
        assert!(is_mocked("<?php\nstatic::createStub(App\\Clock::class);", "App\\Clock"));
    }

    #[test]
    fn ignores_other_calls() {
        assert!(!is_mocked(
            "<?php\nFactory::createMock(App\\Mailer::class);",
            "App\\Mailer"
        ));
        assert!(!is_mocked("<?php\n$this->expects(App\\Mailer::class);", "App\\Mailer"));
        assert!(!is_mocked("<?php\nFactory::mock(App\\Mailer::class);", "App\\Mailer"));
        assert!(!is_mocked("<?php\n$this->createMock($className);", "App\\Mailer"));
    }
}
