//! Adds the `\PHPUnit\Framework\MockObject\MockObject` return type to a test
//! case method whose every return yields `$this->createMock()`, directly or
//! through a variable that call fills once. Requires PHP 7.0+.
//!
//! The class must extend a PHPUnit test case and not declare its own
//! `createMock()`. A public or protected method is held back when a subclass
//! overrides it or its hierarchy cannot be proven.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass};
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::methodreturn::{
    body_write_count, contains_yield, file_registry, type_overridable_methods,
};
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::inspect;
use rustor_base::rule::internal::variablescope::has_hidden_access;

const MOCK_OBJECT_TYPE: &str = "\\PHPUnit\\Framework\\MockObject\\MockObject";

/// Types test case methods returning `$this->createMock()`.
#[derive(Default)]
pub struct AddMethodMockObjectReturnType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl AddMethodMockObjectReturnType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddMethodMockObjectReturnType {
            php_version,
            class_registry: None,
        }
    }

    /// Resolves subclasses against project-wide data, so an override declared
    /// in another file blocks the change.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        AddMethodMockObjectReturnType {
            php_version,
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for AddMethodMockObjectReturnType {
    fn name(&self) -> &'static str {
        "add-method-mock-object-return-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["createmock"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let test_case_bodies = test_case_method_bodies(root);
        if test_case_bodies.is_empty() {
            return false;
        }
        let file_wide;
        let class_registry = match self.class_registry.as_deref() {
            Some(class_registry) => class_registry,
            None => {
                file_wide = file_registry(root);
                &file_wide
            }
        };
        let mut changed = false;
        type_overridable_methods(context.arena, root, class_registry, &mut |returns, method_body| {
            if !test_case_bodies.contains(&(std::ptr::from_ref(method_body) as usize)) || contains_yield(method_body) {
                return None;
            }
            for return_node in returns {
                if !return_node
                    .expr
                    .as_ref()
                    .is_some_and(|expr| returns_mock(expr, method_body))
                {
                    return None;
                }
            }
            changed = true;
            Some(MOCK_OBJECT_TYPE.to_string())
        });
        changed
    }
}

/// The method bodies, by address, of the PHPUnit test cases that keep the
/// parent's `createMock()`.
fn test_case_method_bodies(root: &Node<'_>) -> HashSet<usize> {
    let mut bodies = HashSet::new();
    inspect(root, &mut |node| {
        let Node::StmtClass(class) = node else {
            return true;
        };
        if !extends_test_case(class) || declares_method(class, "createMock") {
            return true;
        }
        for statement in class.stmts.iter().flatten() {
            if let Node::StmtClassMethod(method) = statement
                && let Some(body) = &method.stmt
            {
                bodies.insert(std::ptr::from_ref(body) as usize);
            }
        }
        true
    });
    bodies
}

/// Whether a returned expression is `$this->createMock()`, or a variable whose
/// only write is such a call and that is never handed to a call that could
/// rebind it by reference.
fn returns_mock(expr: &Node<'_>, method_body: &Node<'_>) -> bool {
    if is_this_create_mock(Some(expr)) {
        return true;
    }
    let Node::ExprVariable(variable) = expr else {
        return false;
    };
    let Some(name) = identifier_name(variable.name.as_ref()) else {
        return false;
    };
    if has_hidden_access(method_body) || body_write_count(method_body, name) != 1 {
        return false;
    }

    let (mut assigned_mock, mut passed_as_argument) = (false, false);
    inspect(method_body, &mut |node| {
        match node {
            Node::ExprAssign(assign)
                if is_variable_named(assign.var.as_ref(), name) && is_this_create_mock(assign.expr.as_ref()) =>
            {
                assigned_mock = true;
            }
            Node::Argument(argument) if is_variable_named(argument.expr.as_ref(), name) => {
                passed_as_argument = true;
            }
            _ => {}
        }
        true
    });
    assigned_mock && !passed_as_argument
}

fn is_variable_named(node: Option<&Node<'_>>, name: &str) -> bool {
    matches!(node, Some(Node::ExprVariable(variable)) if identifier_name(variable.name.as_ref()) == Some(name))
}

fn is_this_create_mock(expr: Option<&Node<'_>>) -> bool {
    let Some(Node::ExprMethodCall(call)) = expr else {
        return false;
    };
    is_variable_named(call.var.as_ref(), "$this")
        && identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("createMock"))
}

fn declares_method(class: &StmtClass<'_>, method_name: &str) -> bool {
    class.stmts.iter().flatten().any(|statement| {
        matches!(statement, Node::StmtClassMethod(method)
            if identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case(method_name)))
    })
}

/// Whether the class extends a PHPUnit test case, judged by the parent's short
/// name ending in `TestCase`.
fn extends_test_case(class: &StmtClass<'_>) -> bool {
    let parts = match &class.extends {
        Some(Node::Name(name)) => name.parts.as_deref(),
        Some(Node::NameFullyQualified(name)) => name.parts.as_deref(),
        _ => return false,
    };
    matches!(parts.unwrap_or_default().last(), Some(Node::NamePart(part)) if text(part.value).ends_with("TestCase"))
}

#[cfg(test)]
mod tests {
    use super::AddMethodMockObjectReturnType;
    use rustor_base::testing::assert_rule;

    const MOCK_OBJECT: &str = ": \\PHPUnit\\Framework\\MockObject\\MockObject";

    fn test_case(class_keyword: &str, visibility: &str, return_type: &str, body: &str) -> String {
        format!(
            "<?php\nabstract class TestCase {{}}\n{class_keyword} SomeTest extends TestCase\n{{\n    {visibility} function createSomeMock(){return_type}\n    {{\n        {body}\n    }}\n}}"
        )
    }

    #[test]
    fn leaves_a_class_with_an_unknown_parent_untouched() {
        let source = test_case(
            "final class",
            "public",
            "",
            "return $this->createMock(SomeType::class);",
        )
        .replace("abstract class TestCase {}\n", "");
        assert_rule(&AddMethodMockObjectReturnType::new(None), &source, &source);
    }

    #[test]
    fn applies() {
        let cases = [
            // types a direct createMock() return
            (
                test_case("final class", "public", "", "return $this->createMock(SomeType::class);"),
                test_case(
                    "final class",
                    "public",
                    MOCK_OBJECT,
                    "return $this->createMock(SomeType::class);",
                ),
            ),
            // types a variable filled by createMock()
            (
                test_case(
                    "final class",
                    "public",
                    "",
                    "$mock = $this->createMock(SomeType::class);\n        $mock->method('run')->willReturn(1);\n        return $mock;",
                ),
                test_case(
                    "final class",
                    "public",
                    MOCK_OBJECT,
                    "$mock = $this->createMock(SomeType::class);\n        $mock->method('run')->willReturn(1);\n        return $mock;",
                ),
            ),
            // types a private method of a non-final class
            (
                test_case("class", "private", "", "return $this->createMock(SomeType::class);"),
                test_case("class", "private", MOCK_OBJECT, "return $this->createMock(SomeType::class);"),
            ),
            // leaves a method that may fall through untouched
            (
                test_case(
                    "final class",
                    "public",
                    "",
                    "if (rand(0, 1)) {\n            return $this->createMock(SomeType::class);\n        }",
                ),
                test_case(
                    "final class",
                    "public",
                    "",
                    "if (rand(0, 1)) {\n            return $this->createMock(SomeType::class);\n        }",
                ),
            ),
            // leaves a variable written twice untouched
            (
                test_case(
                    "final class",
                    "public",
                    "",
                    "$mock = $this->createMock(SomeType::class);\n        $mock = null;\n        return $mock;",
                ),
                test_case(
                    "final class",
                    "public",
                    "",
                    "$mock = $this->createMock(SomeType::class);\n        $mock = null;\n        return $mock;",
                ),
            ),
            // leaves a variable passed to a call untouched
            (
                test_case(
                    "final class",
                    "public",
                    "",
                    "$mock = $this->createMock(SomeType::class);\n        replace($mock);\n        return $mock;",
                ),
                test_case(
                    "final class",
                    "public",
                    "",
                    "$mock = $this->createMock(SomeType::class);\n        replace($mock);\n        return $mock;",
                ),
            ),
            // leaves a createStub() return untouched
            (
                test_case("final class", "public", "", "return $this->createStub(SomeType::class);"),
                test_case("final class", "public", "", "return $this->createStub(SomeType::class);"),
            ),
            // leaves a class outside a test case untouched
            (
                "<?php\nfinal class Factory extends Base\n{\n    public function create()\n    {\n        return $this->createMock(SomeType::class);\n    }\n}".to_string(),
                "<?php\nfinal class Factory extends Base\n{\n    public function create()\n    {\n        return $this->createMock(SomeType::class);\n    }\n}".to_string(),
            ),
            // leaves a test case with its own createMock() untouched
            (
                "<?php\nfinal class SomeTest extends TestCase\n{\n    public function createMock($type)\n    {\n        return null;\n    }\n\n    public function create()\n    {\n        return $this->createMock(SomeType::class);\n    }\n}".to_string(),
                "<?php\nfinal class SomeTest extends TestCase\n{\n    public function createMock($type)\n    {\n        return null;\n    }\n\n    public function create()\n    {\n        return $this->createMock(SomeType::class);\n    }\n}".to_string(),
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&AddMethodMockObjectReturnType::new(None), &source, &expected);
        }
    }

    #[test]
    fn skips_an_overridden_method() {
        let source = test_case("class", "public", "", "return $this->createMock(SomeType::class);")
            + "\nfinal class ChildTest extends SomeTest\n{\n    public function createSomeMock()\n    {\n        return null;\n    }\n}";
        assert_rule(&AddMethodMockObjectReturnType::new(None), &source, &source);
    }
}
