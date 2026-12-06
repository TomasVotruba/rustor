//! Collects the fully qualified names of classes turned into test doubles by
//! PHPUnit, Prophecy or Mockery: the first `Foo::class` argument of a
//! double-creating call. Collection is project-wide.

use std::collections::HashSet;

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;

use super::nodeutil::{identifier_name, text};
use super::nodewalk::inspect;

/// PHPUnit and Prophecy methods whose first `::class` argument names the
/// mocked class, matched by method name regardless of the receiver.
const PHPUNIT_MOCK_METHODS: [&str; 7] = [
    "createMock",
    "createStub",
    "createPartialMock",
    "createConfiguredMock",
    "getMockBuilder",
    "getMockForAbstractClass",
    "prophesize",
];

/// Mockery static methods, honoured only on the `Mockery` receiver.
const MOCKERY_MOCK_METHODS: [&str; 3] = ["mock", "spy", "namedMock"];

/// Gathers mocked class names across one or more files.
#[derive(Debug, Default)]
pub struct Collector {
    mocked: HashSet<String>,
}

impl Collector {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records every class mocked under root; names must be resolved.
    pub fn collect(&mut self, root: &Node<'_>) {
        inspect(root, &mut |node| {
            match node {
                Node::ExprMethodCall(call) => {
                    if identifier_name(call.method.as_ref()).is_some_and(|name| PHPUNIT_MOCK_METHODS.contains(&name)) {
                        self.record_first_class_argument(call.args.as_deref());
                    }
                }
                Node::ExprStaticCall(call) => {
                    if let Some(call_name) = identifier_name(call.call.as_ref()) {
                        // `static` parses as an identifier, the other receivers as names
                        let receiver = last_name_part(call.class.as_ref())
                            .or_else(|| identifier_name(call.class.as_ref()))
                            .unwrap_or_default();
                        if (PHPUNIT_MOCK_METHODS.contains(&call_name)
                            && matches!(receiver, "self" | "static" | "parent"))
                            || (receiver == "Mockery" && MOCKERY_MOCK_METHODS.contains(&call_name))
                        {
                            self.record_first_class_argument(call.args.as_deref());
                        }
                    }
                }
                _ => {}
            }
            true
        });
    }

    /// Whether any collected file mocked the class, regardless of
    /// dg/bypass-finals, which never exposes a private method to a mock.
    pub fn is_mocked_ignoring_bypass_finals(&self, class_fqn: &str) -> bool {
        self.mocked.contains(class_fqn)
    }

    fn record_first_class_argument(&mut self, arguments: Option<&[Node<'_>]>) {
        let Some(Node::Argument(argument)) = arguments.and_then(|arguments| arguments.first()) else {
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

/// The final segment of a plain, fully qualified or relative name.
fn last_name_part<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let parts = match node? {
        Node::Name(name) => name.parts.as_deref(),
        Node::NameFullyQualified(name) => name.parts.as_deref(),
        Node::NameRelative(name) => name.parts.as_deref(),
        _ => None,
    }?;
    match parts.last()? {
        Node::NamePart(part) => Some(text(part.value)),
        _ => None,
    }
}
