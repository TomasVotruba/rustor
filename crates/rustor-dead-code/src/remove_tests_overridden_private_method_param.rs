//! Drops a parameter of a private test class method that the method body
//! overwrites before it reads it, together with the matching argument at
//! every call in the class: the first top-level statement naming the
//! parameter must be a plain `$param = ...;` that does not read it.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass, StmtClassMethod};
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use super::remove_unused_private_method_param::{remove_private_method_params, uses_trait_or_magic_call};
use rustor_base::classresolver::Registry;
use rustor_base::methodusage;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::methodreturn::file_registry;
use rustor_base::rule::internal::{docclass, nodeutil, nodewalk, paramremove, variablescope};

const TEST_CASE_CLASSES: &[&str] = &["PHPUnit\\Framework\\TestCase", "PHPUnit_Framework_TestCase"];

/// Removes private test method parameters overwritten before any read.
#[derive(Default)]
pub struct RemoveTestsOverriddenPrivateMethodParam {
    class_registry: Option<Arc<Registry>>,
}

impl RemoveTestsOverriddenPrivateMethodParam {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves the test case ancestry against project-wide data.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        RemoveTestsOverriddenPrivateMethodParam {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for RemoveTestsOverriddenPrivateMethodParam {
    fn name(&self) -> &'static str {
        "remove-tests-overridden-private-method-param"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["private"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let file_wide;
        let class_registry = match self.class_registry.as_deref() {
            Some(class_registry) => class_registry,
            None => {
                file_wide = file_registry(root);
                &file_wide
            }
        };
        let arena = context.arena;
        let imports = docclass::collect(root);
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = &*node else {
                return true;
            };
            if !is_test_class(class, class_registry)
                || uses_trait_or_magic_call(class)
                // a computed method name may reach any private method
                || methodusage::collect(Some(&*node), &mut HashSet::new())
            {
                return true;
            }
            changed |= remove_private_method_params(arena, node, &imports, &HashSet::new(), overridden_param_indexes);
            true
        });
        changed
    }
}

fn is_test_class(class: &StmtClass<'_>, class_registry: &Registry) -> bool {
    let Some(extends) = class.extends.as_ref() else {
        return false;
    };
    let class_fqn = attributes_resolved_name(&class.attributes);
    let parent_fqn = resolved_name(extends).unwrap_or_default();
    let parent_fqn = parent_fqn.strip_prefix('\\').unwrap_or(parent_fqn);
    TEST_CASE_CLASSES.iter().any(|test_case| {
        parent_fqn.eq_ignore_ascii_case(test_case)
            || class_fqn.is_some_and(|class_fqn| class_registry.is_subtype_of(class_fqn, test_case))
    })
}

/// The positions and names of the plain parameters the body assigns before
/// any read. A body that can read its scope another way reports none.
fn overridden_param_indexes(method: &StmtClassMethod<'_>) -> (Vec<usize>, HashSet<String>) {
    let mut indexes = Vec::new();
    let mut names = HashSet::new();
    let Some(body @ Node::StmtStmtList(list)) = method.stmt.as_ref() else {
        return (indexes, names);
    };
    let statements = list.stmts.as_deref().unwrap_or_default();
    if statements.is_empty() || paramremove::reads_scope_indirectly(body) {
        return (indexes, names);
    }
    for (index, param) in method.params.iter().flatten().enumerate() {
        let Node::Parameter(parameter) = param else {
            continue;
        };
        if parameter
            .modifiers
            .as_ref()
            .is_some_and(|modifiers| !modifiers.is_empty())
            || parameter.ampersand_tkn.is_some()
            || parameter.variadic_tkn.is_some()
        {
            continue;
        }
        let Some(Node::ExprVariable(variable)) = parameter.var.as_ref() else {
            continue;
        };
        let Some(name) = nodeutil::identifier_name(variable.name.as_ref()) else {
            continue;
        };
        if !nodewalk::comment_text(param).is_empty() || !is_overridden_before_first_use(statements, name) {
            continue;
        }
        indexes.push(index);
        names.insert(name.to_string());
    }
    (indexes, names)
}

/// Whether the first statement naming the variable is a plain assignment to
/// it that names it nowhere else.
fn is_overridden_before_first_use(statements: &[Node<'_>], name: &str) -> bool {
    for statement in statements {
        let count = variablescope::count_variable(statement, name);
        if count == 0 {
            continue;
        }
        if count != 1 {
            return false;
        }
        let Node::StmtExpression(expression) = statement else {
            return false;
        };
        let Some(Node::ExprAssign(assign)) = expression.expr.as_ref() else {
            return false;
        };
        let Some(Node::ExprVariable(variable)) = assign.var.as_ref() else {
            return false;
        };
        return nodeutil::identifier_name(variable.name.as_ref()) == Some(name);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::RemoveTestsOverriddenPrivateMethodParam;
    use rustor_base::testing::assert_rule;

    const HEADER: &str = "<?php\nuse PHPUnit\\Framework\\TestCase;\nfinal class SomeTest extends TestCase {\n";

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveTestsOverriddenPrivateMethodParam::new(), source, expected);
    }

    #[test]
    fn drops_a_parameter_assigned_before_its_first_read() {
        check(
            &format!(
                "{HEADER}{}",
                "    public function run() { return $this->create(1000); }\n    private function create($value) { $value = 500; return $value; }\n}"
            ),
            &format!(
                "{HEADER}{}",
                "    public function run() { return $this->create(); }\n    private function create() { $value = 500; return $value; }\n}"
            ),
        );
    }

    #[test]
    fn drops_a_parameter_in_the_middle() {
        check(
            &format!(
                "{HEADER}{}",
                "    public function run() { return $this->create(1, 2, 3); }\n    private function create($first, $second, $third) { $second = 100; return [$first, $second, $third]; }\n}"
            ),
            &format!(
                "{HEADER}{}",
                "    public function run() { return $this->create(1, 3); }\n    private function create($first, $third) { $second = 100; return [$first, $second, $third]; }\n}"
            ),
        );
    }

    #[test]
    fn keeps_a_parameter_read_before_the_assignment() {
        check(
            &format!(
                "{HEADER}{}",
                "    public function run() { return $this->create(1000); }\n    private function create($value) { echo $value; $value = 500; return $value; }\n}"
            ),
            &format!(
                "{HEADER}{}",
                "    public function run() { return $this->create(1000); }\n    private function create($value) { echo $value; $value = 500; return $value; }\n}"
            ),
        );
    }

    #[test]
    fn keeps_a_self_referencing_assignment() {
        check(
            &format!(
                "{HEADER}{}",
                "    public function run() { return $this->create(1000); }\n    private function create($value) { $value = $value ?: 500; return $value; }\n}"
            ),
            &format!(
                "{HEADER}{}",
                "    public function run() { return $this->create(1000); }\n    private function create($value) { $value = $value ?: 500; return $value; }\n}"
            ),
        );
    }

    #[test]
    fn keeps_a_conditional_assignment() {
        check(
            &format!(
                "{HEADER}{}",
                "    public function run() { return $this->create(1000); }\n    private function create($value) { if (rand(0, 1)) { $value = 500; } return $value; }\n}"
            ),
            &format!(
                "{HEADER}{}",
                "    public function run() { return $this->create(1000); }\n    private function create($value) { if (rand(0, 1)) { $value = 500; } return $value; }\n}"
            ),
        );
    }

    #[test]
    fn keeps_a_by_reference_parameter() {
        check(
            &format!(
                "{HEADER}{}",
                "    public function run() { $value = 1; $this->create($value); }\n    private function create(&$value) { $value = 500; }\n}"
            ),
            &format!(
                "{HEADER}{}",
                "    public function run() { $value = 1; $this->create($value); }\n    private function create(&$value) { $value = 500; }\n}"
            ),
        );
    }

    #[test]
    fn keeps_an_argument_with_a_side_effect() {
        check(
            &format!(
                "{HEADER}{}",
                "    public function run() { return $this->create(next($items)); }\n    private function create($value) { $value = 500; return $value; }\n}"
            ),
            &format!(
                "{HEADER}{}",
                "    public function run() { return $this->create(next($items)); }\n    private function create($value) { $value = 500; return $value; }\n}"
            ),
        );
    }

    #[test]
    fn drops_a_new_stdclass_argument() {
        check(
            &format!(
                "{HEADER}{}",
                "    public function run() { $this->prepare(new \\stdClass()); }\n    private function prepare(\\stdClass $user) { $user = new \\stdClass(); echo $user->name; }\n}"
            ),
            &format!(
                "{HEADER}{}",
                "    public function run() { $this->prepare(); }\n    private function prepare() { $user = new \\stdClass(); echo $user->name; }\n}"
            ),
        );
    }

    #[test]
    fn keeps_a_new_argument_of_another_class() {
        check(
            &format!(
                "{HEADER}{}",
                "    public function run() { $this->prepare(new \\User()); }\n    private function prepare(\\User $user) { $user = new \\User(); echo $user->name; }\n}"
            ),
            &format!(
                "{HEADER}{}",
                "    public function run() { $this->prepare(new \\User()); }\n    private function prepare(\\User $user) { $user = new \\User(); echo $user->name; }\n}"
            ),
        );
    }

    #[test]
    fn keeps_a_first_class_callable_caller() {
        check(
            &format!(
                "{HEADER}{}",
                "    public function run() { return $this->create(...); }\n    private function create($value) { $value = 500; return $value; }\n}"
            ),
            &format!(
                "{HEADER}{}",
                "    public function run() { return $this->create(...); }\n    private function create($value) { $value = 500; return $value; }\n}"
            ),
        );
    }

    #[test]
    fn keeps_a_non_test_class() {
        check(
            "<?php\nfinal class Some {\n    public function run() { return $this->create(1000); }\n    private function create($value) { $value = 500; return $value; }\n}",
            "<?php\nfinal class Some {\n    public function run() { return $this->create(1000); }\n    private function create($value) { $value = 500; return $value; }\n}",
        );
    }
}
