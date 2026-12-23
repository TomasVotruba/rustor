//! Drops a `parent::method()` call from a class that extends nothing: there is
//! no parent to call. A call standing as a statement goes, `$value =
//! parent::method()` assigns `null`. Only the top-level statements of a method
//! body are touched, and only a call whose arguments are free of side effects.
//! An anonymous class and a class with property hooks are left alone.

use php_parser::ast::{Arena, ExprConstFetch, IntoNode, Name, Node, StmtClass, Vec};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{identifier_name, name_part, text};
use rustor_base::rule::internal::nodewalk::{comment_text, inspect_mut, leading_token, remove_statements};
use rustor_base::rule::internal::sideeffect;

/// Removes parent calls from classes without a parent.
#[derive(Default)]
pub struct RemoveParentCallWithoutParent;

impl RemoveParentCallWithoutParent {
    pub fn new() -> Self {
        RemoveParentCallWithoutParent
    }
}

impl Rule for RemoveParentCallWithoutParent {
    fn name(&self) -> &'static str {
        "remove-parent-call-without-parent"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["parent"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node {
                changed |= refactor(arena, class);
            }
            true
        });
        changed
    }
}

/// Whether it changed the class.
fn refactor<'a>(arena: &'a Arena, class: &mut StmtClass<'a>) -> bool {
    if class.name.is_none() || class.extends.is_some() || has_property_hooks(class) {
        return false;
    }
    let mut changed = false;
    for statement in class.stmts.iter_mut().flatten() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        let Some(Node::StmtStmtList(body)) = &mut method.stmt else {
            continue;
        };
        let Some(statements) = &mut body.stmts else {
            continue;
        };
        remove_statements(arena, statements, &mut |statement| {
            let dead = is_dead_parent_call_statement(statement);
            changed |= dead;
            dead
        });
        for body_statement in statements.iter_mut() {
            changed |= replace_assigned_parent_call(arena, body_statement);
        }
    }
    changed
}

fn is_dead_parent_call_statement(statement: &Node<'_>) -> bool {
    let Node::StmtExpression(expression) = statement else {
        return false;
    };
    comment_text(statement).is_empty() && expression.expr.as_ref().is_some_and(is_parent_call)
}

/// Turns `$value = parent::method();` into `$value = null;`, telling whether it did.
fn replace_assigned_parent_call<'a>(arena: &'a Arena, statement: &mut Node<'a>) -> bool {
    let Node::StmtExpression(expression) = statement else {
        return false;
    };
    let Some(Node::ExprAssign(assign)) = &mut expression.expr else {
        return false;
    };
    let Some(expr) = &assign.expr else {
        return false;
    };
    if !is_parent_call(expr) || !comment_text(expr).is_empty() {
        return false;
    }
    let trivia = leading_token(expr).and_then(|leading| leading.free_floating);
    let mut parts = Vec::new_in(arena);
    parts.push(name_part(arena, "null", trivia));
    assign.expr = Some(
        ExprConstFetch {
            r#const: Some(
                Name {
                    parts: Some(parts),
                    ..Default::default()
                }
                .node(arena),
            ),
            ..Default::default()
        }
        .node(arena),
    );
    true
}

/// Whether expr is `parent::name(...)` with a literal method name and plain
/// side-effect-free arguments.
fn is_parent_call(expr: &Node<'_>) -> bool {
    let Node::ExprStaticCall(call) = expr else {
        return false;
    };
    if identifier_name(call.call.as_ref()).is_none() {
        return false;
    }
    let Some(Node::Name(name)) = &call.class else {
        return false;
    };
    let Some([Node::NamePart(part)]) = name.parts.as_deref() else {
        return false;
    };
    if !text(part.value).eq_ignore_ascii_case("parent") {
        return false;
    }
    call.args.iter().flatten().all(|argument| {
        matches!(argument, Node::Argument(argument)
            if argument.variadic_tkn.is_none()
                && argument.expr.as_ref().is_some_and(|expr| sideeffect::pure(Some(expr))))
    })
}

/// Whether the class declares hooked properties.
fn has_property_hooks(class: &StmtClass<'_>) -> bool {
    class
        .stmts
        .iter()
        .flatten()
        .any(|statement| matches!(statement, Node::StmtPropertyList(list) if list.hooks.is_some()))
}

#[cfg(test)]
mod tests {
    use super::RemoveParentCallWithoutParent;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveParentCallWithoutParent::new(), source, expected);
    }

    #[test]
    fn removes_parent_calls_from_a_class_without_parent() {
        check(
            "<?php
class SomeClass
{
    public function __construct()
    {
        parent::__construct();
    }

    public static function run($value)
    {
        parent::run($value);
        echo $value;
    }
}",
            "<?php
class SomeClass
{
    public function __construct()
    {
    }

    public static function run($value)
    {
        echo $value;
    }
}",
        );
    }

    #[test]
    fn assigns_null_in_place_of_an_assigned_parent_call() {
        check(
            "<?php
class SomeClass
{
    public function run()
    {
        $result = parent::run();

        return $result;
    }
}",
            "<?php
class SomeClass
{
    public function run()
    {
        $result = null;

        return $result;
    }
}",
        );
    }

    #[test]
    fn keeps_parent_calls_in_a_class_with_a_parent() {
        let source = "<?php
class SomeClass extends Unknown
{
    public function run()
    {
        parent::run();
        $result = parent::other();
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_call_with_side_effect_arguments_a_commented_call_a_dynamic_call_and_a_trait() {
        let source = "<?php
class SomeClass
{
    public function run()
    {
        parent::run(compute());
        // keep this
        parent::other();
        parent::{$name}();
    }
}

trait SomeTrait
{
    public function run()
    {
        parent::run();
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_anonymous_classes() {
        let source = "<?php
$object = new class {
    public function run()
    {
        parent::run();
    }
};";
        check(source, source);
    }
}
