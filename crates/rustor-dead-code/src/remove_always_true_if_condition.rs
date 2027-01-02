//! Unwraps an `if` whose condition always holds, and drops an always-true
//! left operand of an if condition's `&&`. A condition counts only when its
//! syntax and the native types of its operands prove the value: true/false
//! literals, `===` between literals, a type check such as is_int() on a typed
//! parameter that nothing retypes, or `$var === literal` right after the
//! statement `$var = literal;`, or variables and `instanceof` checks the flow
//! pass proves true, unless the loop around the `if` writes the variable. An
//! `if` with an elseif or else, one inside a trait and any rewrite that would
//! drop a comment are left alone.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Node, StmtIf};

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::alwaysbool::{self, Value};
use rustor_base::rule::internal::flow::{Atom, TypeMap};
use rustor_base::rule::internal::funccall::{self, adopt_leading_trivia};
use rustor_base::rule::internal::ifunwrap::{self, Branch};
use rustor_base::rule::internal::methodreturn::is_written;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{comment_text, inspect, inspect_mut, token_comments};
use rustor_base::rule::internal::precedence;
use rustor_base::rule::internal::sideeffect::pure;
use rustor_base::rule::internal::types::{FileTypes, Types};

/// Removes if conditions that always hold.
#[derive(Default)]
pub struct RemoveAlwaysTrueIfCondition {
    signatures: Option<Arc<Collector>>,
}

impl RemoveAlwaysTrueIfCondition {
    /// Reads the methods of other classes from the project-wide signatures, e.g. which arguments they take by
    /// reference.
    pub fn with_collector(signatures: Arc<Collector>) -> Self {
        RemoveAlwaysTrueIfCondition {
            signatures: Some(signatures),
        }
    }
}

impl Rule for RemoveAlwaysTrueIfCondition {
    fn name(&self) -> &'static str {
        "remove-always-true-if-condition"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let in_trait = trait_ifs(root);

        let mut changed = false;
        let mut reduced = HashSet::new();
        // read before the tree changes
        let mut proven = HashSet::new();
        {
            let resolver = context.file_object_types(root);
            let flow = Flow {
                types: &context.types(root, self.signatures.as_deref()),
                loops: loop_ifs(root),
                in_closure: closure_ifs(root),
                dynamic_arguments: dynamic_arguments(root),
            };
            inspect(root, &mut |node| {
                if let Node::StmtIf(if_node) = node
                    && !in_trait.contains(&address(if_node))
                {
                    if has_true_left_operand(&resolver, &flow, if_node) {
                        reduced.insert(address(if_node));
                    } else if if_node.cond.as_ref().is_some_and(|cond| flow.proves(if_node, cond)) {
                        proven.insert(address(if_node));
                    }
                }
                true
            });
        }
        if !reduced.is_empty() {
            changed = true;
            inspect_mut(root, &mut |node| {
                if let Node::StmtIf(if_node) = node
                    && reduced.contains(&address(if_node))
                    && let Some(Node::ExprBinaryBooleanAnd(boolean_and)) = &mut if_node.cond
                    && let (Some(left), Some(mut right)) = (boolean_and.left.take(), boolean_and.right.take())
                {
                    adopt_leading_trivia(arena, &mut right, &left);
                    if_node.cond = Some(right);
                }
                true
            });
        }

        let mut unwrapped = HashSet::new();
        {
            let resolver = Types::new(FileTypes::alone(root), None);
            let just_assigned = just_assigned_ifs(root);
            inspect(root, &mut |node| {
                let Node::StmtIf(if_node) = node else {
                    return true;
                };
                if in_trait.contains(&address(if_node))
                    || if_node.else_if.as_ref().is_some_and(|else_if| !else_if.is_empty())
                    || if_node.r#else.is_some()
                {
                    return true;
                }
                let Some(cond) = &if_node.cond else {
                    return true;
                };
                if (alwaysbool::evaluate(&resolver, cond) == Value::True
                    || just_assigned.contains(&address(if_node))
                    || proven.contains(&address(if_node)))
                    && pure(Some(cond))
                {
                    unwrapped.insert(address(if_node));
                }
                true
            });
        }
        if unwrapped.is_empty() {
            return changed;
        }
        ifunwrap::rewrite(context, root, &mut |if_node| {
            if unwrapped.contains(&address(if_node)) {
                Branch::Body
            } else {
                Branch::Keep
            }
        });
        true
    }
}

fn address(if_node: &StmtIf<'_>) -> usize {
    std::ptr::from_ref(&if_node.attributes) as usize
}

/// Whether an `if (alwaysTrue && $rest)` may become `if ($rest)`.
fn has_true_left_operand(resolver: &Types<'_>, flow: &Flow<'_, '_, '_>, if_node: &StmtIf<'_>) -> bool {
    let Some(Node::ExprBinaryBooleanAnd(boolean_and)) = &if_node.cond else {
        return false;
    };
    let (Some(left), Some(_)) = (&boolean_and.left, &boolean_and.right) else {
        return false;
    };
    (alwaysbool::evaluate(resolver, left) == Value::True || flow.proves(if_node, left))
        && pure(Some(left))
        && comment_text(left).is_empty()
        && token_comments(boolean_and.op_tkn).is_empty()
}

/// Checked by Rector as their result depends on what is loaded, or on the files on the disk.
const RUNTIME_STATE_FUNCTIONS: [&str; 17] = [
    "class_exists",
    "interface_exists",
    "trait_exists",
    "enum_exists",
    "function_exists",
    "method_exists",
    "property_exists",
    "defined",
    "extension_loaded",
    "file_exists",
    "is_dir",
    "is_file",
    "is_link",
    "is_readable",
    "is_writable",
    "is_writeable",
    "is_executable",
];

/// What the flow pass knows of the conditions, and where each `if` stands.
struct Flow<'m, 't, 'a> {
    types: &'m TypeMap,
    /// The outermost loop around each `if` inside one.
    loops: HashMap<usize, &'t Node<'a>>,
    /// Every `if` inside a closure or an arrow function, where `$this` can be bound to another object.
    in_closure: HashSet<usize>,
    /// The variables passed to a call by a dynamic name, by the `if`s of the same function.
    dynamic_arguments: HashMap<usize, HashSet<&'a str>>,
}

impl Flow<'_, '_, '_> {
    /// Whether the flow pass proves the expression of the if condition true, and Rector trusts its parts.
    fn proves(&self, if_node: &StmtIf<'_>, expr: &Node<'_>) -> bool {
        let mut value = expr;
        let mut expected = Atom::True;
        while let Node::ExprBooleanNot(not) = value
            && let Some(negated) = &not.expr
        {
            value = negated;
            expected = if expected == Atom::True {
                Atom::False
            } else {
                Atom::True
            };
        }
        if !self.types.get(value).is_some_and(|proven| proven.is(&expected)) {
            return false;
        }
        let enclosing_loop = self.loops.get(&address(if_node));
        let in_closure = self.in_closure.contains(&address(if_node));
        let dynamic_arguments = self.dynamic_arguments.get(&address(if_node));
        let mut trusted = true;
        inspect(expr, &mut |node| {
            trusted &= match node {
                Node::ExprVariable(variable) => identifier_name(variable.name.as_ref()).is_some_and(|name| {
                    self.types.get_defined(node).is_some()
                        // the loop can change it later, and reach the `if` again
                        && !enclosing_loop.is_some_and(|enclosing| is_written(enclosing, name))
                        // the unknown callee can take it by reference
                        && !dynamic_arguments.is_some_and(|names| names.contains(name))
                }),
                Node::ExprInstanceOf(instance_of) => {
                    !(in_closure
                        && matches!(&instance_of.expr, Some(Node::ExprVariable(variable))
                        if identifier_name(variable.name.as_ref()) == Some("$this")))
                }
                Node::ExprConstFetch(_) => ["true", "false", "null"]
                    .iter()
                    .any(|name| funccall::is_constant(node, name)),
                Node::ExprFunctionCall(call) => !funccall::single_name_part(call.function.as_ref())
                    .is_some_and(|part| RUNTIME_STATE_FUNCTIONS.contains(&text(part.value).to_lowercase().as_str())),
                Node::ExprPropertyFetch(_)
                | Node::ExprNullsafePropertyFetch(_)
                | Node::ExprStaticPropertyFetch(_)
                | Node::ExprArrayDimFetch(_)
                | Node::ExprMethodCall(_)
                | Node::ExprNullsafeMethodCall(_)
                | Node::ExprStaticCall(_) => false,
                _ => precedence::level(node) != precedence::ASSIGN,
            };
            trusted
        });
        trusted
    }
}

/// For every `if` inside a function, method or closure, the variables passed there to a function, method or class called
/// by a dynamic name.
fn dynamic_arguments<'a>(root: &Node<'a>) -> HashMap<usize, HashSet<&'a str>> {
    let mut by_if = HashMap::new();
    inspect(root, &mut |node| {
        if !matches!(
            node,
            Node::StmtFunction(_) | Node::StmtClassMethod(_) | Node::ExprClosure(_) | Node::ExprArrowFunction(_)
        ) {
            return true;
        }
        let mut names = HashSet::new();
        let mut ifs = Vec::new();
        inspect(node, &mut |inner| {
            if let Node::StmtIf(if_node) = inner {
                ifs.push(address(if_node));
            }
            for argument in dynamic_call_arguments(inner) {
                if let Node::Argument(argument) = argument
                    && let Some(Node::ExprVariable(variable)) = &argument.expr
                {
                    names.extend(identifier_name(variable.name.as_ref()));
                }
            }
            true
        });
        if !names.is_empty() {
            for if_address in ifs {
                by_if
                    .entry(if_address)
                    .or_insert_with(HashSet::new)
                    .extend(names.iter().copied());
            }
        }
        true
    });
    by_if
}

/// The arguments of a call whose function, method or class is named by an expression.
fn dynamic_call_arguments<'t, 'a>(node: &'t Node<'a>) -> &'t [Node<'a>] {
    let is_name = |name: &Option<Node<'_>>| {
        matches!(
            name,
            Some(Node::Identifier(_) | Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_))
        )
    };
    let (name, arguments) = match node {
        Node::ExprFunctionCall(call) => (&call.function, &call.args),
        Node::ExprMethodCall(call) => (&call.method, &call.args),
        Node::ExprNullsafeMethodCall(call) => (&call.method, &call.args),
        Node::ExprStaticCall(call) => (&call.call, &call.args),
        Node::ExprNew(new) if !matches!(new.class, Some(Node::StmtClass(_))) => (&new.class, &new.args),
        _ => return &[],
    };
    if is_name(name) {
        &[]
    } else {
        arguments.as_deref().unwrap_or_default()
    }
}

/// Every `if` inside a loop, with its outermost loop.
fn loop_ifs<'t, 'a>(root: &'t Node<'a>) -> HashMap<usize, &'t Node<'a>> {
    let mut loops = HashMap::new();
    inspect(root, &mut |node| {
        if !matches!(
            node,
            Node::StmtFor(_) | Node::StmtForeach(_) | Node::StmtWhile(_) | Node::StmtDo(_)
        ) {
            return true;
        }
        inspect(node, &mut |inner| {
            if let Node::StmtIf(if_node) = inner {
                loops.insert(address(if_node), node);
            }
            true
        });
        false
    });
    loops
}

/// Every `if` inside a closure or an arrow function.
fn closure_ifs(root: &Node<'_>) -> HashSet<usize> {
    let mut ifs = HashSet::new();
    inspect(root, &mut |node| {
        if !matches!(node, Node::ExprClosure(_) | Node::ExprArrowFunction(_)) {
            return true;
        }
        inspect(node, &mut |inner| {
            if let Node::StmtIf(if_node) = inner {
                ifs.insert(address(if_node));
            }
            true
        });
        false
    });
    ifs
}

/// Every `if ($var === literal)` whose previous statement is `$var = literal;`
/// with the same literal, so nothing can change the variable in between.
fn just_assigned_ifs(root: &Node<'_>) -> HashSet<usize> {
    let mut just_assigned = HashSet::new();
    inspect(root, &mut |node| {
        let statements = statement_list(node);
        for pair in statements.windows(2) {
            let (Node::StmtExpression(expression), Node::StmtIf(if_node)) = (&pair[0], &pair[1]) else {
                continue;
            };
            let Some(Node::ExprBinaryIdentical(identical)) = &if_node.cond else {
                continue;
            };
            let Some(Node::ExprAssign(assign)) = &expression.expr else {
                continue;
            };
            let Some(Node::ExprVariable(variable)) = &assign.var else {
                continue;
            };
            let name = identifier_name(variable.name.as_ref());
            let compared = if same_variable(name, identical.left.as_ref()) {
                identical.right.as_ref()
            } else if same_variable(name, identical.right.as_ref()) {
                identical.left.as_ref()
            } else {
                continue;
            };
            if alwaysbool::identical(assign.expr.as_ref(), compared) == Value::True {
                just_assigned.insert(address(if_node));
            }
        }
        true
    });
    just_assigned
}

/// Whether an expression is the plain variable of the given name.
fn same_variable(name: Option<&str>, expr: Option<&Node<'_>>) -> bool {
    let Some(Node::ExprVariable(other)) = expr else {
        return false;
    };
    name.is_some() && identifier_name(other.name.as_ref()) == name
}

/// The statement list a node holds: a file, a namespace, a block, a case, a
/// class, a function or closure body.
fn statement_list<'t, 'a>(node: &'t Node<'a>) -> &'t [Node<'a>] {
    let statements = match node {
        Node::Root(n) => &n.stmts,
        Node::StmtCase(n) => &n.stmts,
        Node::StmtCatch(n) => &n.stmts,
        Node::StmtClass(n) => &n.stmts,
        Node::StmtDefault(n) => &n.stmts,
        Node::StmtFinally(n) => &n.stmts,
        Node::StmtFunction(n) => &n.stmts,
        Node::StmtEnum(n) => &n.stmts,
        Node::StmtInterface(n) => &n.stmts,
        Node::StmtNamespace(n) => &n.stmts,
        Node::StmtStmtList(n) => &n.stmts,
        Node::StmtTrait(n) => &n.stmts,
        Node::StmtTry(n) => &n.stmts,
        Node::ExprClosure(n) => &n.stmts,
        _ => return &[],
    };
    statements.as_deref().unwrap_or_default()
}

/// Every `if` inside a trait, where Rector leaves conditions alone.
fn trait_ifs(root: &Node<'_>) -> HashSet<usize> {
    let mut in_trait = HashSet::new();
    inspect(root, &mut |node| {
        if !matches!(node, Node::StmtTrait(_)) {
            return true;
        }
        inspect(node, &mut |inner| {
            if let Node::StmtIf(if_node) = inner {
                in_trait.insert(address(if_node));
            }
            true
        });
        false
    });
    in_trait
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::RemoveAlwaysTrueIfCondition;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::{assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveAlwaysTrueIfCondition::default(), source, expected);
    }

    fn check_own_signatures(source: &str, expected: &str) {
        let mut signatures = Collector::new();
        with_root(source, |_, root| signatures.collect(root));
        assert_rule(
            &RemoveAlwaysTrueIfCondition::with_collector(Arc::new(signatures)),
            source,
            expected,
        );
    }

    #[test]
    fn keeps_a_check_of_a_variable_passed_to_an_unknown_callable() {
        check(
            r"<?php
final class Cache
{
    public function get(callable $callback, $item, $untyped)
    {
        $save = true;
        $item->set($callback($item, $save));
        if ($save) {
            $this->save($item);
        }
        $keep = true;
        $untyped($keep);
        if ($keep) {
            $this->save($item);
        }
    }

    public function closures($item)
    {
        $byReference = function (&$value) {
            $value = false;
        };
        $byValue = fn ($value) => $value;
        $save = true;
        $byReference($save);
        if ($save) {
            $this->save($item);
        }
        $keep = true;
        $byValue($keep);
        if ($keep) {
            $this->save($item);
        }
    }

    private function save($item): bool
    {
        return (bool) $item;
    }
}",
            r"<?php
final class Cache
{
    public function get(callable $callback, $item, $untyped)
    {
        $save = true;
        $item->set($callback($item, $save));
        if ($save) {
            $this->save($item);
        }
        $keep = true;
        $untyped($keep);
        if ($keep) {
            $this->save($item);
        }
    }

    public function closures($item)
    {
        $byReference = function (&$value) {
            $value = false;
        };
        $byValue = fn ($value) => $value;
        $save = true;
        $byReference($save);
        if ($save) {
            $this->save($item);
        }
        $keep = true;
        $byValue($keep);
        if ($keep) {
            $this->save($item);
        }
    }

    private function save($item): bool
    {
        return (bool) $item;
    }
}",
        );
    }

    #[test]
    fn unwraps_an_if_comparing_two_literals() {
        check(
            "<?php\nclass SomeClass\n{\n    public function go()\n    {\n        if (true === true) {\n            echo 'test';\n            echo 'test 2';\n        }\n\n        return 'hello';\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function go()\n    {\n        echo 'test';\n        echo 'test 2';\n        return 'hello';\n    }\n}",
        );
    }

    #[test]
    fn unwraps_a_check_against_an_int_an_earlier_check_ruled_out() {
        check(
            "<?php\nfunction run(int $tokens, int $available, array $items) {\n    if (0 === $tokens) {\n        return 1;\n    }\n    if ($available >= $tokens) {\n        $items[] = $tokens;\n    }\n    if (0 !== $tokens) {\n        echo $tokens;\n    }\n    if (5 !== $tokens) {\n        echo 5;\n    }\n    return $items;\n}",
            "<?php\nfunction run(int $tokens, int $available, array $items) {\n    if (0 === $tokens) {\n        return 1;\n    }\n    if ($available >= $tokens) {\n        $items[] = $tokens;\n    }\n    echo $tokens;\n    if (5 !== $tokens) {\n        echo 5;\n    }\n    return $items;\n}",
        );
    }

    #[test]
    fn removes_an_empty_always_true_if() {
        check(
            "<?php\nfunction run()\n{\n    if (1 === 1) {\n    }\n    return 'hello';\n}",
            "<?php\nfunction run()\n{\n    return 'hello';\n}",
        );
    }

    #[test]
    fn drops_a_not_null_comparison_of_a_typed_parameter_in_a_boolean_and() {
        check(
            "<?php\n/**\n * @param string[] $items\n */\nfunction run(array $items, int $number)\n{\n    if ($items !== null && $number > 50) {\n        return 'yes';\n    }\n}",
            "<?php\n/**\n * @param string[] $items\n */\nfunction run(array $items, int $number)\n{\n    if ($number > 50) {\n        return 'yes';\n    }\n}",
        );
    }

    #[test]
    fn unwraps_a_type_check_on_a_typed_parameter() {
        check(
            "<?php\nfunction run(array $items)\n{\n    if (is_array($items)) {\n        return $items;\n    }\n}",
            "<?php\nfunction run(array $items)\n{\n    return $items;\n}",
        );
    }

    #[test]
    fn unwraps_an_is_resource_check_an_earlier_check_proved() {
        // laravel/framework src/Illuminate/Filesystem/FilesystemAdapter.php
        let source = |close: &str| {
            format!(
                "<?php\ninterface Disk\n{{\n    public function writeStream(string $path, $stream): bool;\n}}\n\nfunction copy(Disk $disk, $from)\n{{\n    $stream = read($from);\n\n    if (! is_resource($stream)) {{\n        return false;\n    }}\n\n    try {{\n        return $disk->writeStream($from, $stream);\n    }} finally {{\n{close}    }}\n}}"
            )
        };
        check_own_signatures(
            &source("        if (is_resource($stream)) {\n            fclose($stream);\n        }\n"),
            &source("        fclose($stream);\n"),
        );
        // a write in the try may leave anything
        let written = |close: &str| {
            format!(
                "<?php\nfunction copy($from)\n{{\n    $stream = read($from);\n    if (! is_resource($stream)) {{\n        return false;\n    }}\n    try {{\n        $stream = reopen($stream);\n    }} finally {{\n{close}    }}\n}}"
            )
        };
        let kept = written("        if (is_resource($stream)) {\n            fclose($stream);\n        }\n");
        check_own_signatures(&kept, &kept);
    }

    #[test]
    fn drops_an_always_true_left_operand_of() {
        check(
            "<?php\nfunction run(int $number)\n{\n    if (is_int($number) && $number > 5) {\n        return 1;\n    }\n}",
            "<?php\nfunction run(int $number)\n{\n    if ($number > 5) {\n        return 1;\n    }\n}",
        );
    }

    #[test]
    fn drops_an_is_object_check_on_a_class_typed_parameter() {
        check(
            "<?php\nfunction run(\\stdClass $object)\n{\n    if (is_object($object) && method_exists($object, 'run')) {\n        return 1;\n    }\n}",
            "<?php\nfunction run(\\stdClass $object)\n{\n    if (method_exists($object, 'run')) {\n        return 1;\n    }\n}",
        );
    }

    #[test]
    fn keeps_an_is_object_check_on_a_nullable_class_typed_parameter() {
        check(
            "<?php\nfunction run(?\\stdClass $object)\n{\n    if (is_object($object) && method_exists($object, 'run')) {\n        return 1;\n    }\n}",
            "<?php\nfunction run(?\\stdClass $object)\n{\n    if (is_object($object) && method_exists($object, 'run')) {\n        return 1;\n    }\n}",
        );
    }

    #[test]
    fn unwraps_a_comparison_with_the_literal_the_previous_statement_assigned() {
        check(
            "<?php\nfunction run()\n{\n    $count = 1;\n    if (1 === $count) {\n        return 'one';\n    }\n}",
            "<?php\nfunction run()\n{\n    $count = 1;\n    return 'one';\n}",
        );
    }

    #[test]
    fn keeps_a_comparison_with_an_assigned_literal_when_a_statement_runs_in_between() {
        check(
            "<?php\nfunction run()\n{\n    $count = 1;\n    change($count);\n    if ($count === 1) {\n        return 'one';\n    }\n}",
            "<?php\nfunction run()\n{\n    $count = 1;\n    change($count);\n    if ($count === 1) {\n        return 'one';\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_comparison_with_another_literal_than_the_one_assigned() {
        check(
            "<?php\nfunction run()\n{\n    $count = 1;\n    if ($count === 2) {\n        return 'two';\n    }\n}",
            "<?php\nfunction run()\n{\n    $count = 1;\n    if ($count === 2) {\n        return 'two';\n    }\n}",
        );
    }

    #[test]
    fn unwraps_a_variable_holding_true_the_loop_around_does_not_write() {
        check(
            "<?php\nfunction run(array $items, ?string $name)\n{\n    $flag = true;\n    foreach ($items as $item) {\n        if ($flag && $name !== null) {\n            echo $name;\n        }\n        if ($flag) {\n            echo $item;\n        }\n    }\n}",
            "<?php\nfunction run(array $items, ?string $name)\n{\n    $flag = true;\n    foreach ($items as $item) {\n        if ($name !== null) {\n            echo $name;\n        }\n        echo $item;\n    }\n}",
        );
    }

    #[test]
    fn unwraps_a_variable_holding_true_a_switch_case_writes_later() {
        check(
            "<?php\nfunction run(int $type)\n{\n    $isReady = true;\n    switch ($type) {\n        case 1:\n            if ($isReady) {\n                echo 'ready';\n            }\n            $isReady = false;\n            break;\n    }\n}",
            "<?php\nfunction run(int $type)\n{\n    $isReady = true;\n    switch ($type) {\n        case 1:\n            echo 'ready';\n            $isReady = false;\n            break;\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_variable_the_loop_writes_or_a_call_may_change() {
        let source = "<?php\nfunction run(array $items)\n{\n    $first = true;\n    foreach ($items as $item) {\n        if ($first) {\n            echo $item;\n        }\n        $first = false;\n    }\n    $flag = true;\n    change($flag);\n    if ($flag) {\n        echo 1;\n    }\n    if ($undefined) {\n        echo 2;\n    }\n}";
        check(source, source);
    }

    #[test]
    fn unwraps_the_negation_of_a_proven_false() {
        check(
            "<?php\nfunction run(bool $other)\n{\n    $valid = false;\n    if (! $valid) {\n        echo 1;\n    }\n    if (! $valid && $other) {\n        echo 2;\n    }\n    if (! $other) {\n        echo 3;\n    }\n}",
            "<?php\nfunction run(bool $other)\n{\n    $valid = false;\n    echo 1;\n    if ($other) {\n        echo 2;\n    }\n    if (! $other) {\n        echo 3;\n    }\n}",
        );
    }

    #[test]
    fn unwraps_the_condition_next_to_a_closure_with_an_include() {
        check(
            "<?php\nfunction run()\n{\n    $flag = true;\n    $load = function () { include 'config.php'; };\n    if ($flag) {\n        echo 1;\n    }\n}",
            "<?php\nfunction run()\n{\n    $flag = true;\n    $load = function () { include 'config.php'; };\n    echo 1;\n}",
        );
    }

    #[test]
    fn keeps_a_variable_written_behind_the_back() {
        for write in [
            "include 'config.php';",
            "$load = function () use (&$flag) { include 'config.php'; }; $load();",
            "run(function () use (&$flag) { include 'config.php'; });",
            "extract($options);",
            "$$name = false;",
            "$change = function () use (&$flag) { $flag = false; }; $change();",
            "$alias = &$flag; $alias = false;",
            "try { risky(); } catch (\\Exception $e) { $flag = false; }",
            "parse_str($query);",
        ] {
            let source = format!(
                "<?php\nfunction run($options, $name, $query)\n{{\n    $flag = true;\n    {write}\n    if ($flag) {{\n        echo 1;\n    }}\n}}"
            );
            check(&source, &source);
        }
    }

    #[test]
    fn unwraps_this_checked_for_its_own_class_but_not_in_a_closure() {
        check(
            "<?php\nfinal class Runner\n{\n    public function run()\n    {\n        if ($this instanceof Runner) {\n            echo 1;\n        }\n        return function () {\n            if ($this instanceof Runner) {\n                echo 2;\n            }\n        };\n    }\n}",
            "<?php\nfinal class Runner\n{\n    public function run()\n    {\n        echo 1;\n        return function () {\n            if ($this instanceof Runner) {\n                echo 2;\n            }\n        };\n    }\n}",
        );
    }

    #[test]
    fn keeps_an_if_with_an_else() {
        check(
            "<?php\nif (true) {\n    echo 1;\n} else {\n    echo 2;\n}",
            "<?php\nif (true) {\n    echo 1;\n} else {\n    echo 2;\n}",
        );
    }

    #[test]
    fn keeps_a_condition_on_an_untyped_parameter() {
        check(
            "<?php\nfunction run($items)\n{\n    if (is_array($items)) {\n        return $items;\n    }\n}",
            "<?php\nfunction run($items)\n{\n    if (is_array($items)) {\n        return $items;\n    }\n}",
        );
    }

    #[test]
    fn keeps_an_object_condition_whose_value_is_the_object_not_true() {
        let source = "<?php\nfunction run(\\stdClass $object, bool $flag)\n{\n    if ($object) {\n        echo 1;\n    }\n    if ($object && $flag) {\n        echo 2;\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_repeated_filesystem_check() {
        let source = "<?php\nfunction install(string $directory, string $target)\n{\n    if (is_dir($directory)) {\n        Folder::move($directory, $target);\n        if (is_dir($directory)) {\n            Folder::delete($directory);\n        }\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_runtime_state_check() {
        check(
            "<?php\nif (class_exists('Foo')) {\n    echo 1;\n}",
            "<?php\nif (class_exists('Foo')) {\n    echo 1;\n}",
        );
    }

    #[test]
    fn keeps_a_version_constant_check() {
        let source = "<?php\nif (Symfony\\Component\\HttpKernel\\Kernel::VERSION_ID >= 70300) {\n    $configuration['property_info'] = ['with_constructor_extractor' => true];\n}\nif (Kernel::MAJOR_VERSION >= 6 && $isCli) {\n    echo 1;\n}\nif (PHP_VERSION_ID >= 80100) {\n    echo 2;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_if_inside_a_trait() {
        check(
            "<?php\ntrait SomeTrait\n{\n    public function run()\n    {\n        if (true) {\n            echo 1;\n        }\n    }\n}",
            "<?php\ntrait SomeTrait\n{\n    public function run()\n    {\n        if (true) {\n            echo 1;\n        }\n    }\n}",
        );
    }
}
