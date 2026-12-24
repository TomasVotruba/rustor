//! Turns `$this->assertTrue(isset($items['key']))` into
//! `$this->assertArrayHasKey('key', $items)`, and assertFalse() into
//! assertArrayNotHasKey(). A superglobal keeps its isset(), which reads it
//! without evaluating it, and so does a value known to be an object or a
//! string, or a nested key whose outer key may be missing.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{ExprArrayDimFetch, Node};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nativetype::{Kind, Resolver};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect;
use rustor_base::rule::internal::phpunit::{TestClasses, movable};

const SUPER_GLOBALS: [&str; 9] = [
    "$GLOBALS",
    "$_SERVER",
    "$_GET",
    "$_POST",
    "$_FILES",
    "$_COOKIE",
    "$_SESSION",
    "$_REQUEST",
    "$_ENV",
];

/// Replaces isset() array key assertions with assertArrayHasKey().
#[derive(Default)]
pub struct AssertIssetToSpecificMethod {
    class_registry: Option<Arc<Registry>>,
}

impl AssertIssetToSpecificMethod {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for AssertIssetToSpecificMethod {
    fn name(&self) -> &'static str {
        "assert-isset-to-specific-method"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if !has_isset(root) {
            return false;
        }
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let typed = typed_dim_fetches(root, &test_classes);
        let mut changed = false;
        test_classes.inspect_assert_calls(context.arena, root, &mut |call| {
            if !call.is_name(&["assertTrue", "assertFalse"]) {
                return;
            }
            let Some(arguments) = call.arguments() else {
                return;
            };
            let Some(Node::ExprIsset(isset)) = arguments.first() else {
                return;
            };
            let Some([Node::ExprArrayDimFetch(dim_fetch)]) = isset.vars.as_deref() else {
                return;
            };
            let (Some(dim), Some(array)) = (&dim_fetch.dim, &dim_fetch.var) else {
                return;
            };
            match array {
                Node::ExprArrayDimFetch(_) => return,
                Node::ExprVariable(variable)
                    if identifier_name(variable.name.as_ref()).is_some_and(|name| SUPER_GLOBALS.contains(&name)) =>
                {
                    return;
                }
                _ => {}
            }
            if typed.contains(&address(dim_fetch)) || !movable(dim) || !movable(array) {
                return;
            }
            let asserts_true = call.is_name(&["assertTrue"]);
            if !call.set_arguments_with(|mut expressions| {
                let rest = expressions.split_off(1);
                let Some(Node::ExprIsset(isset)) = expressions.pop() else {
                    return expressions;
                };
                let Some(Node::ExprArrayDimFetch(dim_fetch)) = isset.vars.as_mut().and_then(|vars| vars.pop()) else {
                    return expressions;
                };
                let (Some(dim), Some(array)) = (dim_fetch.dim.take(), dim_fetch.var.take()) else {
                    return expressions;
                };
                let mut new = vec![dim, array];
                new.extend(rest);
                new
            }) {
                return;
            }
            changed = true;
            call.rename(if asserts_true {
                "assertArrayHasKey"
            } else {
                "assertArrayNotHasKey"
            });
        });
        changed
    }
}

fn has_isset(root: &Node<'_>) -> bool {
    let mut found = false;
    inspect(root, &mut |node| {
        found |= matches!(node, Node::ExprIsset(_));
        !found
    });
    found
}

/// The array dim fetches whose array is known to be neither an array nor unknown.
fn typed_dim_fetches(root: &Node<'_>, test_classes: &TestClasses) -> HashSet<usize> {
    let by_value_calls = test_classes.by_value_assert_calls(root);
    let resolver = Resolver::with_by_value_calls(root, &|node| by_value_calls.contains(node));
    let mut typed = HashSet::new();
    inspect(root, &mut |node| {
        if let Node::ExprArrayDimFetch(dim_fetch) = node
            && let Some(array) = &dim_fetch.var
            && !matches!(resolver.kind(array), Kind::Unknown | Kind::Array)
        {
            typed.insert(address(dim_fetch));
        }
        true
    });
    typed
}

fn address(dim_fetch: &ExprArrayDimFetch<'_>) -> usize {
    dim_fetch as *const _ as usize
}

#[cfg(test)]
mod tests {
    use super::AssertIssetToSpecificMethod;
    use rustor_base::testing::assert_rule;

    fn wrap(body: &str) -> String {
        format!(
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {{\n    public function test() {{\n{body}    }}\n}}\n"
        )
    }

    fn check(source: &str, expected: &str) {
        assert_rule(&AssertIssetToSpecificMethod::default(), &wrap(source), &wrap(expected));
    }

    #[test]
    fn turns_assert_true_isset_into_assert_array_has_key() {
        check(
            "        $this->assertTrue(isset($node['value1']), 'message');\n",
            "        $this->assertArrayHasKey('value1', $node, 'message');\n",
        );
    }

    #[test]
    fn matches_the_method_name_in_any_case() {
        check(
            "        $this->ASSERTFALSE(isset($node['value2']));\n",
            "        $this->assertArrayNotHasKey('value2', $node);\n",
        );
    }

    #[test]
    fn skips() {
        for body in [
            "        $this->assertTrue(isset($node->value1));\n",
            "        self::assertFalse(isset($_SERVER['userconfig']));\n",
            "        $store = new SomeStore();\n        $this->assertTrue(isset($store[$key]));\n",
            "        $this->assertTrue(isset($node['a']['b']));\n",
        ] {
            check(body, body);
        }
    }
}
