//! Turns `->with($this->equalTo($value))` into `->with($value)` inside a test
//! case: a plain value already matches by equality.

use std::sync::Arc;

use php_parser::ast::{Argument, Node};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::localcallee::is_this;
use rustor_base::rule::internal::nodewalk::{leading_token, set_leading_trivia};
use rustor_base::rule::internal::phpunit::{TestClasses, call_arguments, call_of};

/// Unwraps the equalTo() arguments of with(). An equalTo() with extra
/// arguments, like an old delta, is kept.
#[derive(Default)]
pub struct UseSpecificWithMethod {
    class_registry: Option<Arc<Registry>>,
}

impl UseSpecificWithMethod {
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for UseSpecificWithMethod {
    fn name(&self) -> &'static str {
        "use-specific-with-method"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["equalto"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        test_classes.inspect_bodies(root, &mut |node| {
            if call_arguments(node, &["with"]).is_none() {
                return true;
            }
            let Some(parts) = call_of(node) else {
                return true;
            };
            for argument in parts.args.iter_mut().flatten() {
                let Node::Argument(argument) = argument else {
                    continue;
                };
                if !wraps_equal_to(argument) {
                    continue;
                }
                changed = true;
                let Some(equal_to) = argument.expr.take() else {
                    continue;
                };
                let trivia = leading_token(&equal_to).and_then(|leading| leading.free_floating);
                let Node::ExprMethodCall(equal_to) = equal_to else {
                    continue;
                };
                let Some(Node::Argument(inner)) = equal_to.args.take().and_then(|inner| inner.into_iter().next())
                else {
                    continue;
                };
                let mut value = inner.expr.take();
                if let Some(value) = &mut value {
                    set_leading_trivia(arena, value, trivia);
                }
                argument.expr = value;
            }
            true
        });
        changed
    }
}

/// A plain argument holding `$this->equalTo($value)` with one plain argument.
fn wraps_equal_to(argument: &Argument<'_>) -> bool {
    if argument.name.is_some() || argument.variadic_tkn.is_some() {
        return false;
    }
    let Some(expr @ Node::ExprMethodCall(call)) = &argument.expr else {
        return false;
    };
    if !is_this(call.var.as_ref()) {
        return false;
    }
    let Some([Node::Argument(inner)]) = call_arguments(expr, &["equalTo"]) else {
        return false;
    };
    inner.name.is_none() && inner.variadic_tkn.is_none() && inner.expr.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn unwraps_equalto_arguments() {
        assert_rule(
            &UseSpecificWithMethod::default(),
            "<?php\nclass With extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test()\n    {\n        $translator->expects($this->any())\n            ->method('trans')\n            ->with($this->equalTo('old max {{ max }}!'))\n            ->with($this->equalTo($log), $this->equalTo($parameters));\n    }\n}",
            "<?php\nclass With extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test()\n    {\n        $translator->expects($this->any())\n            ->method('trans')\n            ->with('old max {{ max }}!')\n            ->with($log, $parameters);\n    }\n}",
        );
    }

    #[test]
    fn skips_an_equalto_with_a_delta() {
        assert_rule(
            &UseSpecificWithMethod::default(),
            "<?php\nclass SomeTest extends TestCase\n{\n    public function test()\n    {\n        $mock->with($this->equalTo(1.0, 0.1), $other->equalTo(2));\n    }\n}",
            "<?php\nclass SomeTest extends TestCase\n{\n    public function test()\n    {\n        $mock->with($this->equalTo(1.0, 0.1), $other->equalTo(2));\n    }\n}",
        );
    }

    #[test]
    fn skips_a_class_that_is_not_a_test_case() {
        assert_rule(
            &UseSpecificWithMethod::default(),
            "<?php\nclass SomeService\n{\n    public function run()\n    {\n        $mock->with($this->equalTo(1));\n    }\n}",
            "<?php\nclass SomeService\n{\n    public function run()\n    {\n        $mock->with($this->equalTo(1));\n    }\n}",
        );
    }
}
