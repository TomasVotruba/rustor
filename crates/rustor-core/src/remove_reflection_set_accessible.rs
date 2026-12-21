//! Drops `$reflection->setAccessible(...)` statements, a no-op since PHP 8.1
//! on ReflectionProperty and ReflectionMethod. The receiver must be a local
//! variable provably holding one of the two: a parameter typed with it, or a
//! variable whose every assignment in the function is
//! `new ReflectionProperty(...)`, `new ReflectionMethod(...)`, or
//! getProperty()/getMethod() on a ReflectionClass or ReflectionObject.

use std::collections::HashSet;

use php_parser::ast::Node;
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{comment_text, inspect, remove_statements, rewrite_statements};
use rustor_base::rule::internal::sideeffect;
use rustor_base::rule::internal::variablescope::{count_variable, has_hidden_access};

/// The classes whose setAccessible() does nothing on 8.1+.
const MEMBER_CLASSES: &[&str] = &["reflectionproperty", "reflectionmethod"];

/// The classes whose getProperty() and getMethod() return one of the above.
const CLASS_CLASSES: &[&str] = &["reflectionclass", "reflectionobject"];

/// What a variable provably holds.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// A ReflectionProperty or ReflectionMethod.
    Member,
    /// A ReflectionClass or ReflectionObject.
    Class,
}

/// Removes setAccessible() calls on ReflectionProperty and ReflectionMethod.
#[derive(Default)]
pub struct RemoveReflectionSetAccessible {
    php_version: Option<Version>,
}

impl RemoveReflectionSetAccessible {
    pub fn new(php_version: Option<Version>) -> Self {
        RemoveReflectionSetAccessible { php_version }
    }
}

impl Rule for RemoveReflectionSetAccessible {
    fn name(&self) -> &'static str {
        "remove-reflection-set-accessible"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["setaccessible"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 1)))
        {
            return false;
        }

        let mut removed = HashSet::new();
        inspect(root, &mut |node| {
            match node {
                Node::StmtFunction(function) => collect(slice(&function.params), slice(&function.stmts), &mut removed),
                Node::StmtClassMethod(method) => {
                    if let Some(Node::StmtStmtList(body)) = &method.stmt {
                        collect(slice(&method.params), slice(&body.stmts), &mut removed);
                    }
                }
                Node::ExprClosure(closure) => collect(slice(&closure.params), slice(&closure.stmts), &mut removed),
                _ => {}
            }
            true
        });
        if removed.is_empty() {
            return false;
        }

        let arena = context.arena;
        let mut changed = false;
        rewrite_statements(root, &mut |statements| {
            remove_statements(arena, statements, &mut |statement| {
                let remove = removed.contains(&address(statement));
                changed |= remove;
                remove
            });
        });
        changed
    }
}

/// Marks the removable setAccessible() statements of one function body.
fn collect<'a>(params: &[Node<'a>], statements: &[Node<'a>], removed: &mut HashSet<usize>) {
    if statements.iter().any(has_hidden_access) {
        return;
    }
    for statement in own_statements(statements) {
        let Some(name) = set_accessible_call(statement) else {
            continue;
        };
        if typed_parameter(params, name)
            || (!is_parameter(params, name) && only_holds_reflection(statements, name, statement))
        {
            removed.insert(address(statement));
        }
    }
}

/// The expression statements of a body, leaving out those of nested
/// functions, closures and classes, which form their own scopes.
fn own_statements<'t, 'a>(statements: &'t [Node<'a>]) -> Vec<&'t Node<'a>> {
    let mut found = Vec::new();
    for statement in statements {
        inspect(statement, &mut |node| match node {
            Node::StmtFunction(_) | Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtClass(_) => false,
            Node::StmtExpression(_) => {
                found.push(node);
                false
            }
            _ => true,
        });
    }
    found
}

/// Matches `$name->setAccessible(<pure argument>);` carrying no comment, and
/// returns the variable name, `$` included.
fn set_accessible_call<'a>(statement: &Node<'a>) -> Option<&'a str> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprMethodCall(call)) = &expression.expr else {
        return None;
    };
    let [Node::Argument(argument)] = call.args.as_deref().unwrap_or_default() else {
        return None;
    };
    let Some(Node::Identifier(method)) = &call.method else {
        return None;
    };
    if !text(method.value).eq_ignore_ascii_case("setAccessible") {
        return None;
    }
    if argument.variadic_tkn.is_some() || !sideeffect::pure(argument.expr.as_ref()) {
        return None;
    }
    let name = plain_variable_name(call.var.as_ref())?;
    if name == "$this" || !comment_text(statement).is_empty() {
        return None;
    }
    Some(name)
}

/// Whether the variable is a parameter declared with a plain
/// ReflectionProperty or ReflectionMethod type.
fn typed_parameter(params: &[Node<'_>], name: &str) -> bool {
    for parameter in params {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        if plain_variable_name(parameter.var.as_ref()) != Some(name) {
            continue;
        }
        if parameter.default_value.is_some() || parameter.ampersand_tkn.is_some() || parameter.variadic_tkn.is_some() {
            return false;
        }
        return is_reflection_class(parameter.r#type.as_ref(), MEMBER_CLASSES);
    }
    false
}

/// Whether the variable only holds a ReflectionProperty or ReflectionMethod,
/// and one assignment of it is written before the call, in a statement list
/// around it.
fn only_holds_reflection<'a>(statements: &[Node<'a>], name: &'a str, call: &Node<'_>) -> bool {
    let assigned_before = |list: &[Node<'a>]| {
        let Some(position) = list.iter().position(|statement| contains(statement, call)) else {
            return false;
        };
        list[..position].iter().any(|statement| {
            matches!(statement, Node::StmtExpression(expression)
                if matches!(&expression.expr, Some(Node::ExprAssign(assign))
                    if variable_named(assign.var.as_ref(), name)
                        && is_source(statements, assign.expr.as_ref(), Kind::Member, &mut Vec::new())))
        })
    };
    let mut found = assigned_before(statements);
    for statement in statements {
        inspect(statement, &mut |node| {
            found |= match node {
                Node::StmtStmtList(list) => assigned_before(slice(&list.stmts)),
                Node::StmtTry(list) => assigned_before(slice(&list.stmts)),
                Node::StmtCatch(list) => assigned_before(slice(&list.stmts)),
                Node::StmtFinally(list) => assigned_before(slice(&list.stmts)),
                Node::StmtCase(list) => assigned_before(slice(&list.stmts)),
                Node::StmtDefault(list) => assigned_before(slice(&list.stmts)),
                _ => false,
            };
            !found
        });
    }
    found && holds(statements, name, Kind::Member, &mut Vec::new())
}

/// Whether every mention of the variable in the body is an assignment of a
/// value of that kind or a member access on it. A variable already being
/// checked for that kind counts as holding it.
fn holds<'a>(statements: &[Node<'a>], name: &'a str, kind: Kind, checking: &mut Vec<(&'a str, Kind)>) -> bool {
    if checking.contains(&(name, kind)) {
        return true;
    }
    checking.push((name, kind));
    if kind == Kind::Class && !initialized_first(statements, name) {
        return false;
    }
    let mut assignments = Vec::new();
    let mut safe_mentions = 0;
    for statement in statements {
        inspect(statement, &mut |node| {
            match node {
                Node::StmtFunction(_) | Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtClass(_) => {
                    return false;
                }
                Node::ExprAssign(assign) if variable_named(assign.var.as_ref(), name) => {
                    assignments.push(address(node));
                    safe_mentions += 1;
                }
                Node::ExprMethodCall(typed) if variable_named(typed.var.as_ref(), name) => safe_mentions += 1,
                Node::ExprNullsafeMethodCall(typed) if variable_named(typed.var.as_ref(), name) => safe_mentions += 1,
                Node::ExprPropertyFetch(typed) if variable_named(typed.var.as_ref(), name) => safe_mentions += 1,
                Node::ExprNullsafePropertyFetch(typed) if variable_named(typed.var.as_ref(), name) => {
                    safe_mentions += 1
                }
                _ => {}
            }
            true
        });
    }
    let mentions: usize = statements.iter().map(|statement| count_variable(statement, name)).sum();
    if safe_mentions != mentions {
        return false;
    }

    let mut sources = Vec::new();
    for statement in statements {
        inspect(statement, &mut |node| {
            if let Node::ExprAssign(assign) = node
                && assignments.contains(&address(node))
            {
                sources.push(assign.expr.as_ref());
            }
            true
        });
    }
    sources
        .into_iter()
        .all(|source| is_source(statements, source, kind, checking))
}

/// Whether the first top-level statement mentioning the variable assigns it
/// from an expression not mentioning it, so a parameter or captured value is
/// never read.
fn initialized_first(statements: &[Node<'_>], name: &str) -> bool {
    let Some(first) = statements.iter().find(|statement| count_variable(statement, name) > 0) else {
        return false;
    };
    matches!(
        first,
        Node::StmtExpression(expression)
            if matches!(
                &expression.expr,
                Some(Node::ExprAssign(assign))
                    if variable_named(assign.var.as_ref(), name)
                        && assign.expr.as_ref().is_some_and(|value| count_variable(value, name) == 0)
            )
    )
}

/// Whether an assigned expression provably yields a value of that kind:
/// `new` of one of its classes, getProperty()/getMethod() on a reflection
/// class for a member, or getParentClass() of one for a class.
fn is_source<'a>(
    statements: &[Node<'a>],
    expr: Option<&Node<'a>>,
    kind: Kind,
    checking: &mut Vec<(&'a str, Kind)>,
) -> bool {
    let Some(expr) = expr else {
        return false;
    };
    let classes = match kind {
        Kind::Member => MEMBER_CLASSES,
        Kind::Class => CLASS_CLASSES,
    };
    if is_reflection_new(Some(expr), classes) {
        return true;
    }
    let Node::ExprMethodCall(call) = expr else {
        return false;
    };
    let Some(Node::Identifier(method)) = &call.method else {
        return false;
    };
    let method = text(method.value);
    let returns_kind = match kind {
        Kind::Member => method.eq_ignore_ascii_case("getProperty") || method.eq_ignore_ascii_case("getMethod"),
        Kind::Class => method.eq_ignore_ascii_case("getParentClass"),
    };
    if !returns_kind {
        return false;
    }
    let mut receiver = call.var.as_ref();
    while let Some(Node::ExprBrackets(brackets)) = receiver {
        receiver = brackets.expr.as_ref();
    }
    if is_reflection_new(receiver, CLASS_CLASSES) {
        return true;
    }
    match plain_variable_name(receiver) {
        Some(receiver) if receiver != "$this" => holds(statements, receiver, Kind::Class, checking),
        _ => false,
    }
}

/// Whether a statement is or encloses the given node.
fn contains(statement: &Node<'_>, target: &Node<'_>) -> bool {
    let target = address(target);
    let mut found = false;
    inspect(statement, &mut |node| {
        if address(node) == target {
            found = true;
        }
        !found
    });
    found
}

/// Whether the function declares a parameter of that name.
fn is_parameter(params: &[Node<'_>], name: &str) -> bool {
    params.iter().any(
        |parameter| matches!(parameter, Node::Parameter(parameter) if variable_named(parameter.var.as_ref(), name)),
    )
}

fn is_reflection_new(expr: Option<&Node<'_>>, classes: &[&str]) -> bool {
    matches!(expr, Some(Node::ExprNew(new)) if is_reflection_class(new.class.as_ref(), classes))
}

/// Whether a name node resolves to one of the given classes in the global
/// namespace.
fn is_reflection_class(name: Option<&Node<'_>>, classes: &[&str]) -> bool {
    let Some(name @ (Node::Name(_) | Node::NameFullyQualified(_))) = name else {
        return false;
    };
    let Some(resolved) = resolved_name(name) else {
        return false;
    };
    classes.contains(&resolved.strip_prefix('\\').unwrap_or(resolved).to_lowercase().as_str())
}

fn variable_named(node: Option<&Node<'_>>, name: &str) -> bool {
    plain_variable_name(node) == Some(name)
}

/// The name of a plain variable, `$` included.
fn plain_variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = node else {
        return None;
    };
    identifier_name(variable.name.as_ref())
}

fn slice<'t, 'a>(nodes: &'t Option<php_parser::ast::Vec<'a, Node<'a>>>) -> &'t [Node<'a>] {
    nodes.as_deref().unwrap_or_default()
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::RemoveReflectionSetAccessible;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveReflectionSetAccessible::new(None), source, expected);
    }

    #[test]
    fn removes_calls_on_imported_reflection_objects() {
        check(
            "<?php
namespace App;

use ReflectionMethod;
use ReflectionProperty;

final class Fixture
{
    public function run(): void
    {
        $reflectionProperty = new ReflectionProperty($this, 'privateProperty');
        $reflectionProperty->setAccessible(true);
        $value = $reflectionProperty->getValue($this);

        $reflectionMethod = new ReflectionMethod($this, 'privateMethod');
        $reflectionMethod->setAccessible(false);
        $reflectionMethod->invoke($this);
    }
}",
            "<?php
namespace App;

use ReflectionMethod;
use ReflectionProperty;

final class Fixture
{
    public function run(): void
    {
        $reflectionProperty = new ReflectionProperty($this, 'privateProperty');
        $value = $reflectionProperty->getValue($this);

        $reflectionMethod = new ReflectionMethod($this, 'privateMethod');
        $reflectionMethod->invoke($this);
    }
}",
        );
    }

    #[test]
    fn removes_a_call_on_a_fully_qualified_reflection_object() {
        check(
            "<?php
namespace App;
function run($object) {
    $property = new \\ReflectionProperty($object, 'name');
    $property->setAccessible(true);
    return $property->getValue($object);
}",
            "<?php
namespace App;
function run($object) {
    $property = new \\ReflectionProperty($object, 'name');
    return $property->getValue($object);
}",
        );
    }

    #[test]
    fn removes_a_call_nested_after_the_assignment() {
        check(
            "<?php
function run($object, $open) {
    $property = new ReflectionProperty($object, 'name');
    if ($open) {
        $property->setAccessible(true);
    }
}",
            "<?php
function run($object, $open) {
    $property = new ReflectionProperty($object, 'name');
    if ($open) {
    }
}",
        );
    }

    #[test]
    fn removes_a_call_on_a_typed_parameter() {
        check(
            "<?php
function read(ReflectionProperty $property, $object) {
    $property->setAccessible(true);
    return $property->getValue($object);
}",
            "<?php
function read(ReflectionProperty $property, $object) {
    return $property->getValue($object);
}",
        );
    }

    #[test]
    fn removes_a_call_inside_a_closure() {
        check(
            "<?php
$read = function ($object) {
    $property = new ReflectionProperty($object, 'name');
    $property->setAccessible(true);
    return $property->getValue($object);
};",
            "<?php
$read = function ($object) {
    $property = new ReflectionProperty($object, 'name');
    return $property->getValue($object);
};",
        );
    }

    #[test]
    fn leaves_an_unresolved_namespaced_class_untouched() {
        let source = "<?php
namespace App;
function run($object) {
    $property = new ReflectionProperty($object, 'name');
    $property->setAccessible(true);
}";
        check(source, source);
    }

    #[test]
    fn leaves_an_object_of_unknown_type_untouched() {
        let source = "<?php
function run($class) {
    $property = $class->getProperty('name');
    $property->setAccessible(true);
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_reassigned_variable_untouched() {
        let source = "<?php
function run($object, $other) {
    $property = new ReflectionProperty($object, 'name');
    $property = $other;
    $property->setAccessible(true);
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_call_before_the_assignment_untouched() {
        let source = "<?php
function run($object) {
    $property->setAccessible(true);
    $property = new ReflectionProperty($object, 'name');
}";
        check(source, source);
    }

    #[test]
    fn leaves_an_untyped_parameter_untouched() {
        let source = "<?php
function run($property, $object) {
    if ($object) {
        $property = new ReflectionProperty($object, 'name');
    }
    $property->setAccessible(true);
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_nullable_parameter_untouched() {
        let source = "<?php
function run(?ReflectionProperty $property) {
    $property->setAccessible(true);
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_variable_passed_elsewhere_untouched() {
        let source = "<?php
function run($object) {
    $property = new ReflectionProperty($object, 'name');
    $property->setAccessible(true);
    change($property);
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_call_with_an_impure_argument_untouched() {
        let source = "<?php
function run($object) {
    $property = new ReflectionProperty($object, 'name');
    $property->setAccessible(decide());
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_commented_call_untouched() {
        let source = "<?php
function run($object) {
    $property = new ReflectionProperty($object, 'name');
    // needed before 8.1
    $property->setAccessible(true);
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_call_on_a_new_expression_untouched() {
        let source = "<?php
function run($object) {
    (new ReflectionMethod($object, 'name'))->setAccessible(true);
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_variable_variable_scope_untouched() {
        let source = "<?php
function run($object, $name) {
    $property = new ReflectionProperty($object, 'name');
    $$name = 1;
    $property->setAccessible(true);
}";
        check(source, source);
    }

    #[test]
    fn removes_calls_on_a_property_of_a_reflection_class_walked_up_to_its_parents() {
        check(
            "<?php
use ReflectionClass;

final class TestCase
{
    protected function setInaccessibleProperty(object|string $object, string $propertyName, mixed $value, bool $revoke = true): void
    {
        $class = new ReflectionClass($object);

        while (!$class->hasProperty($propertyName)) {
            $class = $class->getParentClass();
        }

        $property = $class->getProperty($propertyName);
        $property->setAccessible(true);
        $property->setValue($object, $value);

        if ($revoke) {
            $property->setAccessible(false);
        }
    }
}",
            "<?php
use ReflectionClass;

final class TestCase
{
    protected function setInaccessibleProperty(object|string $object, string $propertyName, mixed $value, bool $revoke = true): void
    {
        $class = new ReflectionClass($object);

        while (!$class->hasProperty($propertyName)) {
            $class = $class->getParentClass();
        }

        $property = $class->getProperty($propertyName);
        $property->setValue($object, $value);

        if ($revoke) {
        }
    }
}",
        );
    }

    #[test]
    fn removes_a_call_on_a_property_of_a_fully_qualified_reflection_class() {
        check(
            "<?php
namespace App;
function run($user) {
    $reflection = new \\ReflectionClass($user);
    $property = $reflection->getProperty('_addresses');
    $property->setAccessible(true);
    return $property->isInitialized($user);
}",
            "<?php
namespace App;
function run($user) {
    $reflection = new \\ReflectionClass($user);
    $property = $reflection->getProperty('_addresses');
    return $property->isInitialized($user);
}",
        );
    }

    #[test]
    fn removes_a_call_on_a_method_of_a_new_reflection_object() {
        check(
            "<?php
function run($object, $name) {
    $method = (new ReflectionObject($object))->getMethod($name);
    $method->setAccessible(true);
    return $method->invoke($object);
}",
            "<?php
function run($object, $name) {
    $method = (new ReflectionObject($object))->getMethod($name);
    return $method->invoke($object);
}",
        );
    }

    #[test]
    fn leaves_a_property_of_a_reassigned_reflection_class_untouched() {
        let source = "<?php
function run($object, $other) {
    $class = new ReflectionClass($object);
    $class = $other;
    $property = $class->getProperty('name');
    $property->setAccessible(true);
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_property_of_a_reflection_class_parameter_untouched() {
        let source = "<?php
function run($class) {
    $class = $class->getParentClass();
    $property = $class->getProperty('name');
    $property->setAccessible(true);
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_property_of_a_passed_reflection_class_untouched() {
        let source = "<?php
function run($object) {
    $class = new ReflectionClass($object);
    change($class);
    $property = $class->getProperty('name');
    $property->setAccessible(true);
}";
        check(source, source);
    }

    #[test]
    fn removes_the_call_after_an_assign_inside_a_try_block() {
        check(
            "<?php
test('payload', function (string $class) {
    try {
        $method = new ReflectionMethod($class, 'getWebhookData');
        $method->setAccessible(true);
        $payload = $method->invoke(new $class());
    } finally {
        reset();
    }
});",
            "<?php
test('payload', function (string $class) {
    try {
        $method = new ReflectionMethod($class, 'getWebhookData');
        $payload = $method->invoke(new $class());
    } finally {
        reset();
    }
});",
        );
    }

    #[test]
    fn leaves_the_call_after_an_assign_in_another_branch_untouched() {
        let source = "<?php
function run($class, $flag) {
    if ($flag) {
        $method = new ReflectionMethod($class, 'run');
    }
    $method->setAccessible(true);
}";
        check(source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php\nfunction read(ReflectionProperty $property) {\n    $property->setAccessible(true);\n}";
        assert_rule(
            &RemoveReflectionSetAccessible::new(Some(Version::new(8, 0))),
            source,
            source,
        );
    }
}
