//! Drops instanceof checks a parameter's native type already answers:
//! `if ($param instanceof Foo)` is unwrapped, `if (!$param instanceof Foo)`
//! goes, and `$param instanceof Foo && rest` keeps only `rest`. The parameter
//! must be declared exactly `Foo` (or a subtype the scanned classes prove),
//! non-nullable, without default, by-reference or variadic, and nothing in the
//! function may write to it. A parameter declared a union of classes narrows
//! too: once a top-level `if ($param instanceof A)` that always returns or
//! throws has run, a later top-level check against what the other members
//! imply is dead. A local assigned `new A` or `$cond ? new A : new B` by a
//! top-level statement, and written nowhere else, narrows the same way. Only
//! an `if` without elseif or else is touched; traits are left alone.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{ExprInstanceOf, ExprVariable, Node, StmtIf};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::deadinstanceof::{class_name, implies, match_condition};
use rustor_base::rule::internal::ifunwrap::{self, Branch};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{
    comment_text, inspect, inspect_mut, leading_token, set_leading_trivia, token_comments,
};
use rustor_base::rule::internal::variablescope::has_hidden_access;

/// Removes instanceof checks a parameter type already guarantees.
#[derive(Default)]
pub struct RemoveDeadInstanceOf {
    class_registry: Option<Arc<Registry>>,
}

/// The checks found dead: the branch of each `if` that survives, and the
/// `if`s whose `&&` condition loses its left operand.
#[derive(Default)]
struct Dead {
    branches: HashMap<usize, Branch>,
    left_operands: HashSet<usize>,
}

/// A top-level `$var = new A;` or `$var = $cond ? new A : new B;`, with the
/// classes the variable then holds.
struct NewAssignment {
    index: usize,
    name: String,
    members: Vec<String>,
}

impl RemoveDeadInstanceOf {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        RemoveDeadInstanceOf {
            class_registry: Some(class_registry),
        }
    }

    fn registry(&self) -> Option<&Registry> {
        self.class_registry.as_deref()
    }

    /// Records the dead checks of one function body.
    fn collect(&self, parameters: &[Node<'_>], body: &[Node<'_>], dead: &mut Dead) {
        let (mut types, mut union_types) = parameter_types(parameters);
        let assignments = new_assignments(body);
        if types.is_empty() && union_types.is_empty() && assignments.is_empty() {
            return;
        }
        if body.iter().any(has_hidden_access) {
            return;
        }
        for name in written_variables(body) {
            types.remove(&name);
            union_types.remove(&name);
        }
        self.collect_narrowed(union_types, body, dead);
        self.collect_assigned(&assignments, body, dead);
        if types.is_empty() {
            return;
        }

        let is_dead = |instance_of: &ExprInstanceOf<'_>| {
            let Some(Node::ExprVariable(variable)) = &instance_of.expr else {
                return false;
            };
            let Some(declared) = types.get(&variable_name(variable)) else {
                return false;
            };
            class_name(instance_of.class.as_ref()).is_some_and(|checked| implies(declared, &checked, self.registry()))
        };

        for statement in body {
            inspect(statement, &mut |node| match node {
                Node::StmtFunction(_) | Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtClass(_) => false,
                Node::StmtIf(if_node) => {
                    if has_other_branch(if_node) {
                        return true;
                    }
                    if let Some((instance_of, negated)) = match_condition(if_node.cond.as_ref()) {
                        if is_dead(instance_of) {
                            dead.branches
                                .insert(address(if_node), if negated { Branch::Else } else { Branch::Body });
                        }
                        return true;
                    }
                    if has_dead_left_operand(if_node, &is_dead) {
                        dead.left_operands.insert(address(if_node));
                    }
                    true
                }
                _ => true,
            });
        }
    }

    /// Walks the top-level statements of a body, dropping from a union-typed
    /// parameter each member a preceding `if ($param instanceof Member)` has
    /// already returned or thrown on, and records a later check every
    /// remaining member implies as dead.
    fn collect_narrowed(&self, mut union_types: HashMap<String, Vec<String>>, body: &[Node<'_>], dead: &mut Dead) {
        if union_types.is_empty() || has_goto(body) {
            return;
        }
        for statement in body {
            let Node::StmtIf(if_node) = statement else {
                continue;
            };
            if has_other_branch(if_node) {
                continue;
            }
            let Some((instance_of, negated)) = match_condition(if_node.cond.as_ref()) else {
                continue;
            };
            let Some(Node::ExprVariable(variable)) = &instance_of.expr else {
                continue;
            };
            let name = variable_name(variable);
            let Some(members) = union_types.get_mut(&name) else {
                continue;
            };
            let Some(checked) = class_name(instance_of.class.as_ref()) else {
                continue;
            };
            if members.iter().all(|member| implies(member, &checked, self.registry())) {
                dead.branches
                    .insert(address(if_node), if negated { Branch::Else } else { Branch::Body });
                continue;
            }
            if negated || !always_exits(if_node.stmt.as_ref()) {
                continue;
            }
            members.retain(|member| !member.eq_ignore_ascii_case(&checked));
        }
    }

    /// Narrows a variable from the `new` it is assigned at the top level, when
    /// no other statement of the body writes it, through the checks that
    /// follow the assignment.
    fn collect_assigned(&self, assignments: &[NewAssignment], body: &[Node<'_>], dead: &mut Dead) {
        if assignments.is_empty() || has_goto(body) {
            return;
        }
        for assignment in assignments {
            let others: Vec<&Node<'_>> = body
                .iter()
                .enumerate()
                .filter(|(index, _)| *index != assignment.index)
                .map(|(_, statement)| statement)
                .collect();
            if others
                .iter()
                .any(|statement| written_variables(std::slice::from_ref(*statement)).contains(&assignment.name))
            {
                continue;
            }
            let narrowed = HashMap::from([(assignment.name.clone(), assignment.members.clone())]);
            self.collect_narrowed(narrowed, &body[assignment.index + 1..], dead);
        }
    }
}

impl Rule for RemoveDeadInstanceOf {
    fn name(&self) -> &'static str {
        "remove-dead-instance-of"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["instanceof"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut dead = Dead::default();
        inspect(root, &mut |node| {
            match node {
                Node::StmtTrait(_) => return false,
                Node::StmtFunction(function) => self.collect(
                    function.params.as_deref().unwrap_or_default(),
                    function.stmts.as_deref().unwrap_or_default(),
                    &mut dead,
                ),
                Node::StmtClassMethod(method) => {
                    if let Some(Node::StmtStmtList(body)) = &method.stmt {
                        self.collect(
                            method.params.as_deref().unwrap_or_default(),
                            body.stmts.as_deref().unwrap_or_default(),
                            &mut dead,
                        );
                    }
                }
                Node::ExprClosure(closure) => self.collect(
                    closure.params.as_deref().unwrap_or_default(),
                    closure.stmts.as_deref().unwrap_or_default(),
                    &mut dead,
                ),
                _ => {}
            }
            true
        });

        let arena = context.arena;
        let mut changed = false;
        if !dead.left_operands.is_empty() {
            inspect_mut(root, &mut |node| {
                if let Node::StmtIf(if_node) = node
                    && dead.left_operands.contains(&address(if_node))
                    && let Some(Node::ExprBinaryBooleanAnd(boolean_and)) = &mut if_node.cond
                    && let (Some(left), Some(mut right)) = (boolean_and.left.take(), boolean_and.right.take())
                {
                    set_leading_trivia(
                        arena,
                        &mut right,
                        leading_token(&left).and_then(|token| token.free_floating),
                    );
                    if_node.cond = Some(right);
                    changed = true;
                }
                true
            });
        }
        if dead.branches.is_empty() {
            return changed;
        }
        ifunwrap::rewrite(arena, root, &mut |if_node| {
            dead.branches.get(&address(if_node)).copied().unwrap_or_default()
        });
        true
    }
}

fn address(if_node: &StmtIf<'_>) -> usize {
    std::ptr::from_ref(&if_node.attributes) as usize
}

fn has_other_branch(if_node: &StmtIf<'_>) -> bool {
    if_node.else_if.as_ref().is_some_and(|else_if| !else_if.is_empty()) || if_node.r#else.is_some()
}

/// Whether `if ($param instanceof Foo && rest)` may become `if (rest)`, the
/// check always holding.
fn has_dead_left_operand(if_node: &StmtIf<'_>, is_dead: &dyn Fn(&ExprInstanceOf<'_>) -> bool) -> bool {
    let Some(Node::ExprBinaryBooleanAnd(boolean_and)) = &if_node.cond else {
        return false;
    };
    let (Some(left @ Node::ExprInstanceOf(instance_of)), Some(right)) = (&boolean_and.left, &boolean_and.right) else {
        return false;
    };
    if !is_dead(instance_of) || !comment_text(left).is_empty() || !token_comments(boolean_and.op_tkn).is_empty() {
        return false;
    }
    let (Some(right_leading), Some(_)) = (leading_token(right), leading_token(left)) else {
        return false;
    };
    token_comments(Some(right_leading)).is_empty()
}

/// The top-level statements of a body that assign a plain variable a `new`
/// of a named class, or a ternary choosing between two.
fn new_assignments(body: &[Node<'_>]) -> Vec<NewAssignment> {
    let mut assignments = Vec::new();
    for (index, statement) in body.iter().enumerate() {
        let Node::StmtExpression(expression) = statement else {
            continue;
        };
        let Some(Node::ExprAssign(assign)) = &expression.expr else {
            continue;
        };
        let Some(Node::ExprVariable(variable)) = &assign.var else {
            continue;
        };
        let name = variable_name(variable);
        if name.is_empty() {
            continue;
        }
        let values: Vec<Option<&Node<'_>>> = match &assign.expr {
            Some(Node::ExprTernary(ternary)) if ternary.if_true.is_some() => {
                vec![ternary.if_true.as_ref(), ternary.if_false.as_ref()]
            }
            value => vec![value.as_ref()],
        };
        let members: Option<Vec<String>> = values
            .into_iter()
            .map(|value| match value {
                Some(Node::ExprNew(new)) => class_name(new.class.as_ref()),
                _ => None,
            })
            .collect();
        if let Some(members) = members {
            assignments.push(NewAssignment { index, name, members });
        }
    }
    assignments
}

/// Whether an if body ends in a return or a throw.
fn always_exits(body: Option<&Node<'_>>) -> bool {
    let mut body = body;
    if let Some(Node::StmtStmtList(list)) = body {
        body = list.stmts.as_deref().unwrap_or_default().last();
    }
    match body {
        Some(Node::StmtReturn(_) | Node::StmtThrow(_)) => true,
        Some(Node::StmtExpression(statement)) => matches!(statement.expr, Some(Node::ExprThrow(_))),
        _ => false,
    }
}

/// Whether a body holds a goto, which may jump past a check.
fn has_goto(body: &[Node<'_>]) -> bool {
    let mut found = false;
    for statement in body {
        inspect(statement, &mut |node| {
            if matches!(node, Node::StmtGoto(_)) {
                found = true;
            }
            !found
        });
    }
    found
}

/// Maps each parameter declared a plain class to that class, and each one
/// declared a union of plain classes to its members.
fn parameter_types(parameters: &[Node<'_>]) -> (HashMap<String, String>, HashMap<String, Vec<String>>) {
    let mut types = HashMap::new();
    let mut union_types = HashMap::new();
    for parameter in parameters {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        if parameter.ampersand_tkn.is_some() || parameter.variadic_tkn.is_some() || parameter.default_value.is_some() {
            continue;
        }
        let Some(Node::ExprVariable(variable)) = &parameter.var else {
            continue;
        };
        if let Some(declared) = class_name(parameter.r#type.as_ref()) {
            types.insert(variable_name(variable), declared);
        }
        if let Some(members) = union_class_names(parameter.r#type.as_ref()) {
            union_types.insert(variable_name(variable), members);
        }
    }
    (types, union_types)
}

/// The members of a union of plain classes.
fn union_class_names(type_node: Option<&Node<'_>>) -> Option<Vec<String>> {
    let Some(Node::Union(union)) = type_node else {
        return None;
    };
    union
        .types
        .iter()
        .flatten()
        .map(|member| class_name(Some(member)))
        .collect()
}

/// Every variable a body may overwrite or alias, counting any variable passed
/// straight as an argument, since the callee may take it by reference. Nested
/// closures count too, which only ever over-reports.
fn written_variables(body: &[Node<'_>]) -> HashSet<String> {
    let mut written = HashSet::new();
    for statement in body {
        inspect(statement, &mut |node| {
            match node {
                Node::ExprAssign(typed) => mark_plain(&mut written, typed.var.as_ref()),
                Node::ExprAssignReference(typed) => {
                    mark_all(&mut written, typed.var.as_ref());
                    mark_all(&mut written, typed.expr.as_ref());
                }
                Node::ExprAssignPlus(typed) => mark_plain(&mut written, typed.var.as_ref()),
                Node::ExprAssignMinus(typed) => mark_plain(&mut written, typed.var.as_ref()),
                Node::ExprAssignMul(typed) => mark_plain(&mut written, typed.var.as_ref()),
                Node::ExprAssignDiv(typed) => mark_plain(&mut written, typed.var.as_ref()),
                Node::ExprAssignMod(typed) => mark_plain(&mut written, typed.var.as_ref()),
                Node::ExprAssignConcat(typed) => mark_plain(&mut written, typed.var.as_ref()),
                Node::ExprAssignPow(typed) => mark_plain(&mut written, typed.var.as_ref()),
                Node::ExprAssignCoalesce(typed) => mark_plain(&mut written, typed.var.as_ref()),
                Node::ExprAssignBitwiseAnd(typed) => mark_plain(&mut written, typed.var.as_ref()),
                Node::ExprAssignBitwiseOr(typed) => mark_plain(&mut written, typed.var.as_ref()),
                Node::ExprAssignBitwiseXor(typed) => mark_plain(&mut written, typed.var.as_ref()),
                Node::ExprAssignShiftLeft(typed) => mark_plain(&mut written, typed.var.as_ref()),
                Node::ExprAssignShiftRight(typed) => mark_plain(&mut written, typed.var.as_ref()),
                Node::ExprPreInc(typed) => mark_plain(&mut written, typed.var.as_ref()),
                Node::ExprPreDec(typed) => mark_plain(&mut written, typed.var.as_ref()),
                Node::ExprPostInc(typed) => mark_plain(&mut written, typed.var.as_ref()),
                Node::ExprPostDec(typed) => mark_plain(&mut written, typed.var.as_ref()),
                Node::StmtForeach(typed) => {
                    mark_all(&mut written, typed.key.as_ref());
                    mark_all(&mut written, typed.var.as_ref());
                }
                Node::ExprList(_) | Node::StmtUnset(_) | Node::StmtGlobal(_) | Node::StmtStatic(_) => {
                    mark_all(&mut written, Some(node));
                }
                Node::ExprArrayItem(typed) if typed.ampersand_tkn.is_some() => {
                    mark_all(&mut written, typed.val.as_ref())
                }
                Node::StmtCatch(typed) => mark_all(&mut written, typed.var.as_ref()),
                Node::ExprClosureUse(typed) if typed.ampersand_tkn.is_some() => {
                    mark_all(&mut written, typed.var.as_ref());
                }
                Node::Argument(typed) => mark_plain(&mut written, typed.expr.as_ref()),
                _ => {}
            }
            true
        });
    }
    written
}

fn mark_all(written: &mut HashSet<String>, node: Option<&Node<'_>>) {
    let Some(node) = node else {
        return;
    };
    inspect(node, &mut |child| {
        if let Node::ExprVariable(variable) = child {
            written.insert(variable_name(variable));
        }
        true
    });
}

fn mark_plain(written: &mut HashSet<String>, node: Option<&Node<'_>>) {
    match node {
        Some(Node::ExprVariable(variable)) => {
            written.insert(variable_name(variable));
        }
        Some(Node::ExprList(_)) => mark_all(written, node),
        _ => {}
    }
}

/// The name of a plain variable, with its `$`, or "" for a variable-variable.
fn variable_name(variable: &ExprVariable<'_>) -> String {
    match &variable.name {
        Some(Node::Identifier(identifier)) => text(identifier.value).to_string(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::{Config, parse};

    use super::RemoveDeadInstanceOf;
    use rustor_base::classresolver::Registry;
    use rustor_base::rector::{FileContext, Rule};
    use rustor_base::testing::print;

    fn check(source: &str, expected: &str) {
        let arena = Arena::new();
        let config = Config {
            version: Some(Version::new(8, 2)),
        };
        let mut root = parse(&arena, source.as_bytes(), config)
            .expect("supported version")
            .root
            .expect("root node");
        let context = FileContext::new(&arena, &mut root);
        let mut registry = Registry::new();
        registry.collect(&root);
        let before = print(&root);
        let changed = RemoveDeadInstanceOf::with_registry(Arc::new(registry)).apply(&mut root, &context);
        let actual = print(&root);
        assert!(changed || before == actual, "changed the tree but returned false");
        assert_eq!(actual, expected, "\nexpected:\n{expected}\n\ngot:\n{actual}");
    }

    #[test]
    fn drops_a_negated_check_and_unwraps_a_plain_one() {
        check(
            r#"<?php
namespace App;

use stdClass;

class SomeClass
{
    public function go(stdClass $var)
    {
        if (! $var instanceof stdClass) {
            return false;
        }
        return true;
    }

    public function run(\stdClass $var)
    {
        if ($var instanceof stdClass) {
            echo 'statement';
            return false;
        }
        return true;
    }
}"#,
            r#"<?php
namespace App;

use stdClass;

class SomeClass
{
    public function go(stdClass $var)
    {
        return true;
    }

    public function run(\stdClass $var)
    {
        echo 'statement';
        return false;
        return true;
    }
}"#,
        );
    }

    #[test]
    fn drops_the_dead_left_operand_of_an_and() {
        check(
            "<?php\nfunction run(Node $var)\n{\n    if ($var instanceof Node && $var->getLine() === 100) {\n        echo 1;\n    }\n}",
            "<?php\nfunction run(Node $var)\n{\n    if ($var->getLine() === 100) {\n        echo 1;\n    }\n}",
        );
    }

    #[test]
    fn removes_an_empty_check() {
        check(
            "<?php\nfunction run(Node $var)\n{\n    if ($var instanceof Node) {\n    }\n}",
            "<?php\nfunction run(Node $var)\n{\n}",
        );
    }

    #[test]
    fn unwraps_a_check_on_a_subtype_the_scanned_classes_prove() {
        check(
            "<?php\nclass ParentNode {}\nclass ChildNode extends ParentNode {}\nfunction run(ChildNode $var)\n{\n    if (! $var instanceof ParentNode) {\n        return false;\n    }\n    return true;\n}",
            "<?php\nclass ParentNode {}\nclass ChildNode extends ParentNode {}\nfunction run(ChildNode $var)\n{\n    return true;\n}",
        );
    }

    #[test]
    fn keeps_a_check_against_a_possible_subtype() {
        check(
            "<?php\nfunction run(Node $var)\n{\n    if (! $var instanceof IfNode) {\n        return false;\n    }\n    return true;\n}",
            "<?php\nfunction run(Node $var)\n{\n    if (! $var instanceof IfNode) {\n        return false;\n    }\n    return true;\n}",
        );
    }

    #[test]
    fn keeps_a_check_on_a_nullable_or_defaulted_parameter() {
        check(
            "<?php\nfunction run(?Node $var, Node $other = null)\n{\n    if ($var instanceof Node) {\n        echo 1;\n    }\n    if ($other instanceof Node) {\n        echo 2;\n    }\n}",
            "<?php\nfunction run(?Node $var, Node $other = null)\n{\n    if ($var instanceof Node) {\n        echo 1;\n    }\n    if ($other instanceof Node) {\n        echo 2;\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_check_on_a_reassigned_parameter() {
        check(
            "<?php\nfunction run(Node $var)\n{\n    $var = null;\n    if ($var instanceof Node) {\n        echo 1;\n    }\n}",
            "<?php\nfunction run(Node $var)\n{\n    $var = null;\n    if ($var instanceof Node) {\n        echo 1;\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_check_on_a_parameter_overwritten_by_destructuring() {
        check(
            "<?php\nfunction run(Node $var)\n{\n    [$var] = [null];\n    if ($var instanceof Node) {\n        echo 1;\n    }\n}",
            "<?php\nfunction run(Node $var)\n{\n    [$var] = [null];\n    if ($var instanceof Node) {\n        echo 1;\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_check_on_a_parameter_passed_to_a_call() {
        check(
            "<?php\nfunction run(Node $var)\n{\n    reset_node($var);\n    if ($var instanceof Node) {\n        echo 1;\n    }\n}",
            "<?php\nfunction run(Node $var)\n{\n    reset_node($var);\n    if ($var instanceof Node) {\n        echo 1;\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_check_with_an_else() {
        check(
            "<?php\nfunction run(Node $var)\n{\n    if ($var instanceof Node) {\n        echo 1;\n    } else {\n        echo 2;\n    }\n}",
            "<?php\nfunction run(Node $var)\n{\n    if ($var instanceof Node) {\n        echo 1;\n    } else {\n        echo 2;\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_check_in_a_trait() {
        check(
            "<?php\ntrait SomeTrait\n{\n    public function run(Node $var)\n    {\n        if ($var instanceof Node) {\n            echo 1;\n        }\n    }\n}",
            "<?php\ntrait SomeTrait\n{\n    public function run(Node $var)\n    {\n        if ($var instanceof Node) {\n            echo 1;\n        }\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_check_on_a_union_typed_parameter() {
        check(
            "<?php\nfunction run(Node|Other $var)\n{\n    if ($var instanceof Node) {\n        echo 1;\n    }\n}",
            "<?php\nfunction run(Node|Other $var)\n{\n    if ($var instanceof Node) {\n        echo 1;\n    }\n}",
        );
    }

    #[test]
    fn unwraps_a_check_on_the_member_a_union_typed_parameter_is_left_with() {
        check(
            "<?php\nfunction run(Node|Other $var)\n{\n    if ($var instanceof Node) {\n        return 1;\n    }\n\n    if ($var instanceof Other) {\n        return 2;\n    }\n\n    return 3;\n}",
            "<?php\nfunction run(Node|Other $var)\n{\n    if ($var instanceof Node) {\n        return 1;\n    }\n\n    return 2;\n\n    return 3;\n}",
        );
    }

    #[test]
    fn keeps_a_check_on_a_union_member_when_the_earlier_check_does_not_always_exit() {
        check(
            "<?php\nfunction run(Node|Other $var)\n{\n    if ($var instanceof Node) {\n        echo 1;\n    }\n\n    if ($var instanceof Other) {\n        return 2;\n    }\n}",
            "<?php\nfunction run(Node|Other $var)\n{\n    if ($var instanceof Node) {\n        echo 1;\n    }\n\n    if ($var instanceof Other) {\n        return 2;\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_check_on_a_union_member_when_three_members_remain_possible() {
        check(
            "<?php\nfunction run(Node|Other|Third $var)\n{\n    if ($var instanceof Node) {\n        return 1;\n    }\n\n    if ($var instanceof Other) {\n        return 2;\n    }\n}",
            "<?php\nfunction run(Node|Other|Third $var)\n{\n    if ($var instanceof Node) {\n        return 1;\n    }\n\n    if ($var instanceof Other) {\n        return 2;\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_check_on_a_nullable_union_member() {
        check(
            "<?php\nfunction run(Node|Other|null $var)\n{\n    if ($var instanceof Node) {\n        return 1;\n    }\n\n    if ($var instanceof Other) {\n        return 2;\n    }\n}",
            "<?php\nfunction run(Node|Other|null $var)\n{\n    if ($var instanceof Node) {\n        return 1;\n    }\n\n    if ($var instanceof Other) {\n        return 2;\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_check_on_a_reassigned_union_typed_parameter() {
        check(
            "<?php\nfunction run(Node|Other $var)\n{\n    if ($var instanceof Node) {\n        return 1;\n    }\n    $var = make();\n    if ($var instanceof Other) {\n        return 2;\n    }\n}",
            "<?php\nfunction run(Node|Other $var)\n{\n    if ($var instanceof Node) {\n        return 1;\n    }\n    $var = make();\n    if ($var instanceof Other) {\n        return 2;\n    }\n}",
        );
    }

    #[test]
    fn narrows_a_local_assigned_a_choice_between_two_new_objects() {
        check(
            "<?php\nfunction run($flag)\n{\n    $value = $flag ? new Node() : new Other();\n    if ($value instanceof Node) {\n        return 1;\n    }\n    if ($value instanceof Other) {\n        return 2;\n    }\n}",
            "<?php\nfunction run($flag)\n{\n    $value = $flag ? new Node() : new Other();\n    if ($value instanceof Node) {\n        return 1;\n    }\n    return 2;\n}",
        );
    }

    #[test]
    fn keeps_a_check_on_a_local_assigned_a_new_object_elsewhere_too() {
        check(
            "<?php\nfunction run($flag)\n{\n    $value = $flag ? new Node() : new Other();\n    if ($flag) {\n        $value = make();\n    }\n    if ($value instanceof Node) {\n        return 1;\n    }\n    if ($value instanceof Other) {\n        return 2;\n    }\n}",
            "<?php\nfunction run($flag)\n{\n    $value = $flag ? new Node() : new Other();\n    if ($flag) {\n        $value = make();\n    }\n    if ($value instanceof Node) {\n        return 1;\n    }\n    if ($value instanceof Other) {\n        return 2;\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_check_that_runs_before_the_local_is_assigned() {
        check(
            "<?php\nfunction run($value)\n{\n    if ($value instanceof Node) {\n        return 1;\n    }\n    $value = new Node();\n}",
            "<?php\nfunction run($value)\n{\n    if ($value instanceof Node) {\n        return 1;\n    }\n    $value = new Node();\n}",
        );
    }

    #[test]
    fn keeps_a_check_on_a_union_member_in_a_function_with_a_goto() {
        check(
            "<?php\nfunction run(Node|Other $var)\n{\n    goto end;\n    if ($var instanceof Node) {\n        return 1;\n    }\n    end:\n    if ($var instanceof Other) {\n        return 2;\n    }\n}",
            "<?php\nfunction run(Node|Other $var)\n{\n    goto end;\n    if ($var instanceof Node) {\n        return 1;\n    }\n    end:\n    if ($var instanceof Other) {\n        return 2;\n    }\n}",
        );
    }
}
