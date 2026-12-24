//! Replaces a generic `will($this->returnX(...))` stub with the specific
//! `willReturnX(...)` method PHPUnit offers for it.

use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg;
use rustor_base::rule::internal::phpunit::{
    TestClasses, call_arguments, call_name, call_of, is_test_case_call, rewrite_call_in_place,
};

const RETURN_VALUE_MAP_CLASS: &str = "PHPUnit\\Framework\\MockObject\\Stub\\ReturnValueMap";

/// The will* method taking the arguments of the lowercased stub factory.
fn will_method(factory: &str) -> Option<&'static str> {
    Some(match factory.to_ascii_lowercase().as_str() {
        "returnargument" => "willReturnArgument",
        "returncallback" => "willReturnCallback",
        "returnself" => "willReturnSelf",
        "returnvalue" => "willReturn",
        "returnvaluemap" => "willReturnMap",
        "onconsecutivecalls" => "willReturnOnConsecutiveCalls",
        "throwexception" => "willThrowException",
        _ => return None,
    })
}

/// Replaces `->will($this->returnValue($value))` with `->willReturn($value)`
/// inside a test case. The stub factory must be called on the test case itself.
#[derive(Default)]
pub struct UseSpecificWillMethod {
    class_registry: Option<Arc<Registry>>,
}

impl UseSpecificWillMethod {
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for UseSpecificWillMethod {
    fn name(&self) -> &'static str {
        "use-specific-will-method"
    }

    fn needles(&self) -> &'static [&'static str] {
        &[
            "returnargument",
            "returncallback",
            "returnself",
            "returnvalue",
            "onconsecutivecalls",
            "throwexception",
        ]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        test_classes.inspect_bodies(root, &mut |node| {
            let Some(method) = target_method(node) else {
                return true;
            };
            let Some(parts) = call_of(node) else {
                return true;
            };
            let Some(Node::Argument(argument)) = parts.args.as_mut().and_then(|args| args.first_mut()) else {
                return true;
            };
            let nested_args = match argument.expr.as_mut() {
                Some(Node::ExprNew(new)) => new.args.take(),
                Some(Node::ExprMethodCall(call)) => call.args.take(),
                Some(Node::ExprStaticCall(call)) => call.args.take(),
                _ => return true,
            };
            rewrite_call_in_place(arena, node, method, nested_args.into_iter().flatten().collect());
            changed = true;
            true
        });
        changed
    }
}

/// The will* method a `will()` call with a single plain argument turns into.
fn target_method(node: &Node<'_>) -> Option<&'static str> {
    let [Node::Argument(argument)] = call_arguments(node, &["will"])? else {
        return None;
    };
    if argument.name.is_some() || argument.variadic_tkn.is_some() {
        return None;
    }
    match argument.expr.as_ref()? {
        Node::ExprNew(new) => {
            let resolved = new.class.as_ref().and_then(resolved_name)?;
            (resolved.strip_prefix('\\').unwrap_or(resolved) == RETURN_VALUE_MAP_CLASS).then_some("willReturnMap")
        }
        nested @ (Node::ExprMethodCall(_) | Node::ExprStaticCall(_)) => {
            if !is_test_case_call(nested, true) {
                return None;
            }
            let arguments = match nested {
                Node::ExprMethodCall(call) => call.args.as_deref(),
                Node::ExprStaticCall(call) => call.args.as_deref(),
                _ => None,
            };
            if callarg::is_first_class_callable(arguments.unwrap_or_default()) {
                return None;
            }
            will_method(call_name(nested)?)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::UseSpecificWillMethod;
    use rustor_base::testing::assert_rule;

    #[test]
    fn replaces_will_with_the_specific_methods() {
        assert_rule(
            &UseSpecificWillMethod::default(),
            "<?php\nclass SomeClass extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test()\n    {\n        $translator->expects($this->any())\n            ->method('trans')\n            ->will($this->returnValue('translated'));\n        $translator->expects($this->any())\n            ->will($this->returnArgument(2));\n        $translator->expects($this->any())\n            ->WILL($this->ReturnVALUE(1));\n        $translator->expects($this->any())\n            ->will(self::throwException(new \\RuntimeException()));\n        $translator->expects($this->any())\n            ->will($this->onConsecutiveCalls(1, 2));\n    }\n}",
            "<?php\nclass SomeClass extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test()\n    {\n        $translator->expects($this->any())\n            ->method('trans')\n            ->willReturn('translated');\n        $translator->expects($this->any())\n            ->willReturnArgument(2);\n        $translator->expects($this->any())\n            ->willReturn(1);\n        $translator->expects($this->any())\n            ->willThrowException(new \\RuntimeException());\n        $translator->expects($this->any())\n            ->willReturnOnConsecutiveCalls(1, 2);\n    }\n}",
        );
    }

    #[test]
    fn replaces_a_return_value_map_object() {
        assert_rule(
            &UseSpecificWillMethod::default(),
            "<?php\nnamespace App;\n\nuse PHPUnit\\Framework\\MockObject\\Stub\\ReturnValueMap;\nuse PHPUnit\\Framework\\TestCase;\n\nfinal class WillReturnMapObject extends TestCase\n{\n    public function test()\n    {\n        $translator->method('someMethod')\n            ->will(new ReturnValueMap([]));\n    }\n}",
            "<?php\nnamespace App;\n\nuse PHPUnit\\Framework\\MockObject\\Stub\\ReturnValueMap;\nuse PHPUnit\\Framework\\TestCase;\n\nfinal class WillReturnMapObject extends TestCase\n{\n    public function test()\n    {\n        $translator->method('someMethod')\n            ->willReturnMap([]);\n    }\n}",
        );
    }

    #[test]
    fn skips_a_stub_factory_on_another_object() {
        let source = "<?php\nclass SomeTest extends TestCase\n{\n    public function test()\n    {\n        $translator->will($factory->returnValue(1));\n    }\n}";
        assert_rule(&UseSpecificWillMethod::default(), source, source);
    }

    #[test]
    fn skips_a_class_that_is_not_a_test_case() {
        let source = "<?php\nclass SomeService\n{\n    public function run()\n    {\n        $translator->will($this->returnValue(1));\n    }\n}";
        assert_rule(&UseSpecificWillMethod::default(), source, source);
    }
}
