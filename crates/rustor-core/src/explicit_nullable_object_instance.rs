//! Makes an implicit check of a nullable object explicit with instanceof: `if ($item)`, `!$item`, `$item
//! === null`, `empty($item)`, a loop condition or a `&&`/`||` operand. The object's class must be proven
//! from a typed parameter, a single assignment, a typed `$this->property`, declared in a parent class too, or
//! `self::$property`, the return type of a method on `$this` or on an object of a known project class, or the flow pass; the
//! checks the rule rewrites mean the same once the value is that object or null.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, ExprBooleanNot, ExprInstanceOf, IntoNode, Node};
use php_parser::token::TokenId;
use php_parser::visitor::walk::for_each_child;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::flow::{Atom, TypeMap};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodeutil;
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::precedence;
use rustor_base::rule::internal::scope::{self, Scope};
use rustor_base::rule::internal::tokens::{self, Trivia};
use rustor_base::rule::internal::types::Types;

/// The classes whose instances may be falsy - an empty SimpleXMLElement, a GMP or BcMath\Number of 0 - so
/// their truthiness and empty() checks differ from instanceof.
const FALSY_OBJECT_CLASSES: [&str; 3] = ["SimpleXMLElement", "GMP", "BcMath\\Number"];

/// Replaces implicit nullable object checks with instanceof.
#[derive(Default)]
pub struct ExplicitNullableObjectInstance {
    class_registry: Option<Arc<Registry>>,
    signatures: Option<Arc<Collector>>,
}

impl ExplicitNullableObjectInstance {
    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>, signatures: Arc<Collector>) -> Self {
        ExplicitNullableObjectInstance {
            class_registry: Some(class_registry),
            signatures: Some(signatures),
        }
    }
}

/// The rewrite planned for a node, decided on the tree before any change.
enum Plan {
    /// The condition of an if, elseif or ternary, or its negated operand, becomes an instanceof.
    Condition { name: String, negated: bool },
    /// The loop condition becomes an instanceof.
    Loop { name: String },
    /// The plain `&&`/`||` operands become instanceofs.
    Operands {
        left: Option<String>,
        right: Option<String>,
    },
    /// The operands of the negated `||` operands become instanceofs.
    NegatedOperands {
        left: Option<String>,
        right: Option<String>,
    },
    /// A null compare becomes an instanceof.
    NullCompare {
        name: String,
        negated: bool,
        expr_on_left: bool,
        wrap: bool,
    },
    /// An empty(), or its negation, becomes an instanceof.
    Empty { name: String, negated: bool, wrap: bool },
}

impl Rule for ExplicitNullableObjectInstance {
    fn name(&self) -> &'static str {
        "explicit-nullable-object-instance"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let plans = {
            let tree: &Node<'a> = root;
            let types = context.types(tree, self.signatures.as_deref());
            let checker = Checker {
                types: &types,
                resolver: context.object_types(tree, self.class_registry.as_deref()),
            };
            let mut parents = HashMap::new();
            collect_parents(tree, &mut parents);
            let mut plans = HashMap::new();
            scope::walk(tree, &mut |node, scope| {
                if let Some(key) = address(node)
                    && let Some(plan) = checker.plan(node, parents.get(&key).copied(), scope)
                {
                    plans.insert(key, plan);
                }
            });
            plans
        };
        if plans.is_empty() {
            return false;
        }
        let arena = context.arena;
        nodewalk::replace(root, &mut |node| {
            let plan = plans.get(&address(node)?)?;
            apply_plan(arena, node, plan)
        });
        true
    }
}

/// The key a node with a plan is held by.
fn address(node: &Node<'_>) -> Option<usize> {
    let pointer = match node {
        Node::StmtIf(typed) => std::ptr::from_ref(&**typed) as *const (),
        Node::StmtElseIf(typed) => std::ptr::from_ref(&**typed) as *const (),
        Node::ExprTernary(typed) => std::ptr::from_ref(&**typed) as *const (),
        Node::StmtWhile(typed) => std::ptr::from_ref(&**typed) as *const (),
        Node::StmtDo(typed) => std::ptr::from_ref(&**typed) as *const (),
        Node::ExprBinaryIdentical(typed) => std::ptr::from_ref(&**typed) as *const (),
        Node::ExprBinaryNotIdentical(typed) => std::ptr::from_ref(&**typed) as *const (),
        Node::ExprEmpty(typed) => std::ptr::from_ref(&**typed) as *const (),
        Node::ExprBooleanNot(typed) => std::ptr::from_ref(&**typed) as *const (),
        Node::ExprBinaryBooleanAnd(typed) => std::ptr::from_ref(&**typed) as *const (),
        Node::ExprBinaryBooleanOr(typed) => std::ptr::from_ref(&**typed) as *const (),
        _ => return None,
    };
    Some(pointer as usize)
}

/// Maps each node with an [`address`] to the node holding it.
fn collect_parents<'t, 'a>(node: &'t Node<'a>, parents: &mut HashMap<usize, &'t Node<'a>>) {
    for_each_child(node, &mut |child| {
        if let Some(key) = address(child) {
            parents.insert(key, node);
        }
        collect_parents(child, parents);
    });
}

struct Checker<'r> {
    types: &'r TypeMap,
    resolver: Types<'r>,
}

impl<'t, 'a> Checker<'_> {
    /// The class of an expression that is an object or null, and whether it may be null.
    fn nullable_object_type(&self, expr: &Node<'_>, scope: &Scope<'t, 'a>) -> Option<(String, bool)> {
        self.resolver
            .nullable_object_type(expr, scope)
            .or_else(|| match self.types.get(expr)?.atoms() {
                [Atom::Class(name), Atom::Null] | [Atom::Null, Atom::Class(name)] => Some((name.to_string(), true)),
                _ => None,
            })
    }

    fn plan(&self, node: &Node<'_>, parent: Option<&Node<'_>>, scope: &Scope<'t, 'a>) -> Option<Plan> {
        match node {
            Node::StmtIf(typed) => self.explicit_bool(typed.cond.as_ref()?, scope),
            Node::StmtElseIf(typed) => self.explicit_bool(typed.cond.as_ref()?, scope),
            // a short ternary returns its condition, which must stay the object
            Node::ExprTernary(typed) if typed.if_true.is_some() => self.explicit_bool(typed.cond.as_ref()?, scope),
            Node::StmtWhile(typed) => self.loop_condition(typed.cond.as_ref()?, scope),
            Node::StmtDo(typed) => self.loop_condition(typed.cond.as_ref()?, scope),
            Node::ExprBinaryIdentical(typed) => self.null_compare(
                typed.left.as_ref()?,
                typed.op_tkn,
                typed.right.as_ref()?,
                true,
                parent,
                scope,
            ),
            Node::ExprBinaryNotIdentical(typed) => self.null_compare(
                typed.left.as_ref()?,
                typed.op_tkn,
                typed.right.as_ref()?,
                false,
                parent,
                scope,
            ),
            Node::ExprEmpty(_) => self.empty(node, false, parent, scope),
            Node::ExprBooleanNot(typed) => match typed.expr.as_ref()? {
                empty @ Node::ExprEmpty(_) => self.empty(empty, true, parent, scope),
                _ => None,
            },
            Node::ExprBinaryBooleanAnd(typed) => {
                let (left, right) = (typed.left.as_ref()?, typed.right.as_ref()?);
                if is_assign(left) || is_assign(right) {
                    return None;
                }
                Some(Plan::Operands {
                    left: self.operand(left, scope),
                    right: self.operand(right, scope),
                })
            }
            Node::ExprBinaryBooleanOr(typed) => {
                let (left, right) = (typed.left.as_ref()?, typed.right.as_ref()?);
                if is_assign(left) || is_assign(right) {
                    return None;
                }
                self.boolean_or(left, right, scope)
            }
            _ => None,
        }
    }

    /// Plans the rewrite of a condition that tests a nullable object for truth, or its negation.
    fn explicit_bool(&self, cond: &Node<'_>, scope: &Scope<'t, 'a>) -> Option<Plan> {
        let (expr, negated) = match cond {
            Node::ExprBooleanNot(not) => (not.expr.as_ref()?, true),
            _ => (cond, false),
        };
        let (name, nullable) = self.nullable_object_type(expr, scope)?;
        if !nullable || self.is_falsy_object(&name) {
            return None;
        }
        Some(Plan::Condition { name, negated })
    }

    /// Plans the rewrite of a while or do-while condition testing an object for truth.
    fn loop_condition(&self, cond: &Node<'_>, scope: &Scope<'t, 'a>) -> Option<Plan> {
        if is_assign(cond) {
            return None;
        }
        self.operand(cond, scope).map(|name| Plan::Loop { name })
    }

    /// The class of a `&&`/`||` operand or loop condition that is an object.
    fn operand(&self, expr: &Node<'_>, scope: &Scope<'t, 'a>) -> Option<String> {
        let (name, _) = self.nullable_object_type(expr, scope)?;
        (!self.is_falsy_object(&name)).then_some(name)
    }

    /// Plans negated operands of `||` first, `! $a || ! $b`, and the plain operands only when none changes.
    fn boolean_or(&self, left: &Node<'_>, right: &Node<'_>, scope: &Scope<'t, 'a>) -> Option<Plan> {
        let negated_operand = |side: &Node<'_>| match side {
            Node::ExprBooleanNot(not) => self.operand(not.expr.as_ref()?, scope),
            _ => None,
        };
        let (negated_left, negated_right) = (negated_operand(left), negated_operand(right));
        if negated_left.is_some() || negated_right.is_some() {
            return Some(Plan::NegatedOperands {
                left: negated_left,
                right: negated_right,
            });
        }
        Some(Plan::Operands {
            left: self.operand(left, scope),
            right: self.operand(right, scope),
        })
    }

    /// Plans the rewrite of `$item === null` and `$item !== null`, either side.
    fn null_compare<'r, 'n>(
        &self,
        left: &'r Node<'n>,
        operator: Option<&php_parser::token::Token<'_>>,
        right: &'r Node<'n>,
        negated: bool,
        parent: Option<&Node<'_>>,
        scope: &Scope<'t, 'a>,
    ) -> Option<Plan> {
        let (expr, null, expr_on_left) = if is_null(left) {
            (right, left, false)
        } else {
            (left, right, true)
        };
        if !is_null(null) || !nodewalk::token_comments(operator).is_empty() || !nodewalk::comment_text(null).is_empty()
        {
            return None;
        }
        let (name, _) = self.nullable_object_type(expr, scope)?;
        Some(Plan::NullCompare {
            name,
            negated,
            expr_on_left,
            wrap: wraps(parent, negated),
        })
    }

    /// Plans the rewrite of `empty($item)`, or its negation.
    fn empty(&self, empty: &Node<'_>, negated: bool, parent: Option<&Node<'_>>, scope: &Scope<'t, 'a>) -> Option<Plan> {
        let Node::ExprEmpty(empty) = empty else {
            return None;
        };
        // empty() reads an uninitialized typed property quietly, instanceof throws
        let expr = empty.expr.as_ref()?;
        if !matches!(expr, Node::ExprVariable(_) | Node::ExprMethodCall(_)) {
            return None;
        }
        // so it does a variable some path leaves undefined
        if self.types.get(expr).is_some() && self.types.get_defined(expr).is_none() {
            return None;
        }
        if !nodewalk::token_comments(empty.open_parenthesis_tkn).is_empty()
            || !nodewalk::token_comments(empty.close_parenthesis_tkn).is_empty()
        {
            return None;
        }
        let (name, nullable) = self.nullable_object_type(expr, scope)?;
        if !nullable || self.is_falsy_object(&name) {
            return None;
        }
        Some(Plan::Empty {
            name,
            negated: !negated,
            wrap: wraps(parent, !negated),
        })
    }

    fn is_falsy_object(&self, name: &str) -> bool {
        FALSY_OBJECT_CLASSES
            .iter()
            .any(|class| self.resolver.is_subtype(name, class))
    }
}

/// Whether the instanceof, negated or not, needs brackets in the parent.
fn wraps(parent: Option<&Node<'_>>, negated: bool) -> bool {
    let level = if negated {
        precedence::BOOLEAN_NOT
    } else {
        precedence::INSTANCE_OF
    };
    parent.is_some_and(|parent| precedence::needs_brackets(parent, level))
}

fn apply_plan<'a>(arena: &'a Arena, node: &mut Node<'a>, plan: &Plan) -> Option<Node<'a>> {
    match (node, plan) {
        (Node::StmtIf(typed), Plan::Condition { name, negated }) => {
            explicit_bool(arena, &mut typed.cond, name, *negated);
            None
        }
        (Node::StmtElseIf(typed), Plan::Condition { name, negated }) => {
            explicit_bool(arena, &mut typed.cond, name, *negated);
            None
        }
        (Node::ExprTernary(typed), Plan::Condition { name, negated }) => {
            explicit_bool(arena, &mut typed.cond, name, *negated);
            None
        }
        (Node::StmtWhile(typed), Plan::Loop { name }) => {
            typed.cond = typed.cond.take().map(|cond| operand(arena, cond, name));
            None
        }
        (Node::StmtDo(typed), Plan::Loop { name }) => {
            typed.cond = typed.cond.take().map(|cond| operand(arena, cond, name));
            None
        }
        (Node::ExprBinaryBooleanAnd(typed), Plan::Operands { left, right }) => {
            rewrite_operands(arena, &mut typed.left, &mut typed.right, left, right);
            None
        }
        (Node::ExprBinaryBooleanOr(typed), Plan::Operands { left, right }) => {
            rewrite_operands(arena, &mut typed.left, &mut typed.right, left, right);
            None
        }
        (Node::ExprBinaryBooleanOr(typed), Plan::NegatedOperands { left, right }) => {
            for (side, name) in [(&mut typed.left, left), (&mut typed.right, right)] {
                if let (Some(Node::ExprBooleanNot(not)), Some(name)) = (side.as_mut(), name) {
                    not.expr = not.expr.take().map(|expr| operand(arena, expr, name));
                }
            }
            None
        }
        (
            node @ (Node::ExprBinaryIdentical(_) | Node::ExprBinaryNotIdentical(_)),
            Plan::NullCompare {
                name,
                negated,
                expr_on_left,
                wrap,
            },
        ) => {
            let leading = leading_trivia(node);
            let (left, right) = match node {
                Node::ExprBinaryIdentical(typed) => (&mut typed.left, &mut typed.right),
                Node::ExprBinaryNotIdentical(typed) => (&mut typed.left, &mut typed.right),
                _ => return None,
            };
            let expr = if *expr_on_left { left.take() } else { right.take() }?;
            Some(wrap_for(
                arena,
                *wrap,
                instance_of(arena, expr, name, *negated, leading),
            ))
        }
        (node @ (Node::ExprEmpty(_) | Node::ExprBooleanNot(_)), Plan::Empty { name, negated, wrap }) => {
            let leading = leading_trivia(node);
            let empty = match node {
                Node::ExprEmpty(empty) => empty,
                Node::ExprBooleanNot(not) => match not.expr.as_mut() {
                    Some(Node::ExprEmpty(empty)) => empty,
                    _ => return None,
                },
                _ => return None,
            };
            let expr = empty.expr.take()?;
            Some(wrap_for(
                arena,
                *wrap,
                instance_of(arena, expr, name, *negated, leading),
            ))
        }
        _ => None,
    }
}

fn rewrite_operands<'a>(
    arena: &'a Arena,
    left: &mut Option<Node<'a>>,
    right: &mut Option<Node<'a>>,
    left_name: &Option<String>,
    right_name: &Option<String>,
) {
    for (side, name) in [(left, left_name), (right, right_name)] {
        if let Some(name) = name {
            *side = side.take().map(|expr| operand(arena, expr, name));
        }
    }
}

/// Rewrites the condition to `cond instanceof \Name`, or `!expr instanceof \Name` for a negated `!expr`.
fn explicit_bool<'a>(arena: &'a Arena, cond: &mut Option<Node<'a>>, name: &str, negated: bool) {
    let Some(current) = cond.as_mut() else {
        return;
    };
    let leading = leading_trivia(current);
    let expr = match current {
        Node::ExprBooleanNot(not) if negated => not.expr.take(),
        _ => cond.take(),
    };
    if let Some(expr) = expr {
        *cond = Some(instance_of(arena, expr, name, negated, leading));
    }
}

fn operand<'a>(arena: &'a Arena, expr: Node<'a>, name: &str) -> Node<'a> {
    let leading = leading_trivia(&expr);
    instance_of(arena, expr, name, false, leading)
}

/// Builds `expr instanceof \Name`, negated as `!expr instanceof \Name`, leading with the given trivia.
fn instance_of<'a>(arena: &'a Arena, mut expr: Node<'a>, name: &str, negated: bool, leading: Trivia<'a>) -> Node<'a> {
    nodewalk::set_leading_trivia(arena, &mut expr, None);
    if !precedence::binds_tighter(&expr, precedence::INSTANCE_OF) {
        expr = precedence::wrap(arena, expr);
    }
    let instance_of_tkn = tokens::token(arena, TokenId::T_INSTANCEOF, "instanceof");
    let mut result = ExprInstanceOf {
        expr: Some(expr),
        instance_of_tkn: Some(tokens::with_trivia(
            arena,
            instance_of_tkn,
            tokens::whitespace(arena, " "),
        )),
        class: Some(nodeutil::fully_qualified_name(
            arena,
            name,
            tokens::whitespace(arena, " "),
        )),
        ..Default::default()
    }
    .node(arena);
    if negated {
        result = ExprBooleanNot {
            exclamation_tkn: Some(tokens::char_token(arena, b'!')),
            expr: Some(result),
            ..Default::default()
        }
        .node(arena);
    }
    nodewalk::set_leading_trivia(arena, &mut result, leading);
    result
}

fn wrap_for<'a>(arena: &'a Arena, wrap: bool, replacement: Node<'a>) -> Node<'a> {
    if wrap {
        precedence::wrap(arena, replacement)
    } else {
        replacement
    }
}

fn leading_trivia<'a>(node: &Node<'a>) -> Trivia<'a> {
    nodewalk::leading_token(node).and_then(|leading| leading.free_floating)
}

fn is_assign(expr: &Node<'_>) -> bool {
    let mut expr = expr;
    while let Node::ExprBrackets(brackets) = expr {
        match brackets.expr.as_ref() {
            Some(inner) => expr = inner,
            None => return false,
        }
    }
    matches!(expr, Node::ExprAssign(_))
}

fn is_null(expr: &Node<'_>) -> bool {
    funccall::is_constant(expr, "null")
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        assert_rule(&ExplicitNullableObjectInstance::default(), source, expected);
    }

    #[test]
    fn rewrites_a_truthiness_check_and_its_negation() {
        check(
            "<?php\nfunction run(?\\stdClass $item) {\n    if (!$item) {\n        return 1;\n    }\n    return $item ? 'yes' : 'no';\n}",
            "<?php\nfunction run(?\\stdClass $item) {\n    if (!$item instanceof \\stdClass) {\n        return 1;\n    }\n    return $item ? 'yes' : 'no';\n}",
        );
    }

    #[test]
    fn rewrites_null_compares_on_either_side() {
        check(
            "<?php\nfunction run(?\\stdClass $item) {\n    if ($item === null) {}\n    if (null !== $item) {}\n}",
            "<?php\nfunction run(?\\stdClass $item) {\n    if (!$item instanceof \\stdClass) {}\n    if ($item instanceof \\stdClass) {}\n}",
        );
    }

    #[test]
    fn rewrites_empty_and_its_negation() {
        check(
            "<?php\nfunction run(?\\stdClass $item) {\n    if (empty($item)) {}\n    if (! empty($item)) {}\n}",
            "<?php\nfunction run(?\\stdClass $item) {\n    if (!$item instanceof \\stdClass) {}\n    if ($item instanceof \\stdClass) {}\n}",
        );
    }

    #[test]
    fn rewrites_a_negated_or_of_two_objects() {
        check(
            "<?php\nuse Source\\SomeInstance;\nfunction run(?SomeInstance $a, ?\\stdClass $b) {\n    if (! $a || ! $b) {}\n}",
            "<?php\nuse Source\\SomeInstance;\nfunction run(?SomeInstance $a, ?\\stdClass $b) {\n    if (! $a instanceof \\Source\\SomeInstance || ! $b instanceof \\stdClass) {}\n}",
        );
    }

    #[test]
    fn rewrites_an_and_operand() {
        check(
            "<?php\nfunction run(?\\stdClass $item) {\n    if (mt_rand(0, 1) && $item) {}\n}",
            "<?php\nfunction run(?\\stdClass $item) {\n    if (mt_rand(0, 1) && $item instanceof \\stdClass) {}\n}",
        );
    }

    #[test]
    fn wraps_an_assignment_taken_from_a_nullable_method_return() {
        check(
            "<?php\nfinal class WithAssign {\n    private function get(): \\Datetime|null { return null; }\n    public function run() {\n        if ($expired = $this->get()) {}\n    }\n}",
            "<?php\nfinal class WithAssign {\n    private function get(): \\Datetime|null { return null; }\n    public function run() {\n        if (($expired = $this->get()) instanceof \\Datetime) {}\n    }\n}",
        );
    }

    #[test]
    fn follows_a_single_assignment_of_a_nullable_method_return() {
        check(
            "<?php\nclass Some {\n    public function run() {\n        $item = $this->get();\n        if ($item === null) { return; }\n    }\n    public function get(): ?\\stdClass { return null; }\n}",
            "<?php\nclass Some {\n    public function run() {\n        $item = $this->get();\n        if (!$item instanceof \\stdClass) { return; }\n    }\n    public function get(): ?\\stdClass { return null; }\n}",
        );
    }

    /// Checks the source with a registry of both the table source and the source.
    fn check_with_table(source: &str, expected: &str) {
        let mut registry = Registry::new();
        let mut signatures = Collector::new();
        for collected in [TABLE, source] {
            with_root(collected, |_, root| {
                registry.collect(root);
                signatures.collect(root);
            });
        }
        let signatures = Arc::new(signatures);
        registry.set_signatures(Arc::clone(&signatures));
        assert_rule(
            &ExplicitNullableObjectInstance::with_registry(Arc::new(registry), signatures),
            source,
            expected,
        );
    }

    /// Checks the child source with a registry of both the parent and the child source.
    fn check_with_parent(parent: &str, source: &str, expected: &str) {
        let mut registry = Registry::new();
        let mut signatures = Collector::new();
        for collected in [parent, source] {
            with_root(collected, |_, root| {
                registry.collect(root);
                signatures.collect(root);
            });
        }
        let signatures = Arc::new(signatures);
        registry.set_signatures(Arc::clone(&signatures));
        assert_rule(
            &ExplicitNullableObjectInstance::with_registry(Arc::new(registry), signatures),
            source,
            expected,
        );
    }

    const PARENT: &str = "<?php\nnamespace App;\nuse App\\Model\\User;\nabstract class Base {\n    public readonly ?User $originator;\n    protected \\stdClass|null $other = null;\n    private ?User $hidden = null;\n    protected $untyped;\n}";

    #[test]
    fn rewrites_a_typed_property_a_parent_class_declares() {
        check_with_parent(
            PARENT,
            "<?php\nnamespace App;\nclass Child extends Base {\n    public function run() {\n        if ($this->originator === null) {}\n        if ($this->other !== null) {}\n    }\n}",
            "<?php\nnamespace App;\nclass Child extends Base {\n    public function run() {\n        if (!$this->originator instanceof \\App\\Model\\User) {}\n        if ($this->other instanceof \\stdClass) {}\n    }\n}",
        );
    }

    #[test]
    fn skips_a_private_or_untyped_property_of_a_parent_class() {
        let source = "<?php\nnamespace App;\nclass Child extends Base {\n    public function run() {\n        if ($this->hidden === null) {}\n        if ($this->untyped === null) {}\n    }\n}";
        check_with_parent(PARENT, source, source);
    }

    const TABLE: &str = "<?php\nnamespace App;\nuse App\\Action\\RowAction;\nclass BaseTable {\n    public function getAction(string $id): ?RowAction { return null; }\n    public function getName(): ?string { return null; }\n    public function getSelf(): ?static { return null; }\n}\nclass DataTable extends BaseTable {}";

    #[test]
    fn follows_an_assignment_of_a_project_class_method_return() {
        check_with_table(
            "<?php\nnamespace App;\nclass Controller {\n    public function run(DataTable $table) {\n        $rowAction = $table->getAction('x');\n        if ($rowAction === null || $rowAction->bulkUrl === null) {}\n    }\n}",
            "<?php\nnamespace App;\nclass Controller {\n    public function run(DataTable $table) {\n        $rowAction = $table->getAction('x');\n        if (!$rowAction instanceof \\App\\Action\\RowAction || $rowAction->bulkUrl === null) {}\n    }\n}",
        );
    }

    #[test]
    fn reads_the_class_a_project_method_returns_on_any_object() {
        check_with_table(
            "<?php\nnamespace App;\nclass Controller {\n    public function run(DataTable $table, ?DataTable $maybe) {\n        $name = $table->getName();\n        if ($name === null) {}\n        $self = $table->getSelf();\n        if ($self === null) {}\n        $action = $maybe->getAction('x');\n        if ($action === null) {}\n    }\n}",
            "<?php\nnamespace App;\nclass Controller {\n    public function run(DataTable $table, ?DataTable $maybe) {\n        $name = $table->getName();\n        if ($name === null) {}\n        $self = $table->getSelf();\n        if (!$self instanceof \\App\\DataTable) {}\n        $action = $maybe->getAction('x');\n        if (!$action instanceof \\App\\Action\\RowAction) {}\n    }\n}",
        );
    }

    #[test]
    fn follows_an_assignment_read_as_an_array_value() {
        check(
            "<?php\nclass Some {\n    public function run() {\n        $item = $this->get();\n        $html = $item === null ? '' : W::w(['item' => $item, [$item]]);\n    }\n    public function get(): ?\\stdClass { return null; }\n}",
            "<?php\nclass Some {\n    public function run() {\n        $item = $this->get();\n        $html = !$item instanceof \\stdClass ? '' : W::w(['item' => $item, [$item]]);\n    }\n    public function get(): ?\\stdClass { return null; }\n}",
        );
    }

    #[test]
    fn rewrites_a_typed_static_property_of_self_or_static() {
        check(
            "<?php\nclass Some {\n    private static ?\\WeakMap $pending = null;\n    public function run() {\n        if (self::$pending === null || !isset(self::$pending[1])) {}\n        return static::$pending !== null ? 1 : 2;\n    }\n}",
            "<?php\nclass Some {\n    private static ?\\WeakMap $pending = null;\n    public function run() {\n        if (!self::$pending instanceof \\WeakMap || !isset(self::$pending[1])) {}\n        return static::$pending instanceof \\WeakMap ? 1 : 2;\n    }\n}",
        );
    }

    #[test]
    fn skips_an_assignment_also_destructured() {
        let source = "<?php\nclass Some {\n    public function run() {\n        $item = $this->get();\n        [$item] = [null];\n        if ($item === null) {}\n    }\n    public function get(): ?\\stdClass { return null; }\n}";
        check(source, source);
    }

    #[test]
    fn skips_a_static_property_of_another_class() {
        let source = "<?php\nclass Some {\n    private static ?\\WeakMap $pending = null;\n    public function run() {\n        if (Other::$pending === null) {}\n    }\n}";
        check(source, source);
    }

    #[test]
    fn rewrites_a_coalesce_assign_of_two_nullable_objects_of_one_class() {
        check(
            "<?php\nfunction run(?\\stdClass $item, ?\\stdClass $fallback) {\n    if (! ($item ??= $fallback)) {}\n}",
            "<?php\nfunction run(?\\stdClass $item, ?\\stdClass $fallback) {\n    if (!($item ??= $fallback) instanceof \\stdClass) {}\n}",
        );
    }

    #[test]
    fn keeps_a_coalesce_assign_of_another_class() {
        let source =
            "<?php\nfunction run(?\\stdClass $item, ?\\DateTime $fallback) {\n    if (! ($item ??= $fallback)) {}\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_parameter_reassigned_to_null() {
        check(
            "<?php\nfunction run(?\\stdClass $item) {\n    while ($item !== null) {\n        $item = null;\n    }\n}",
            "<?php\nfunction run(?\\stdClass $item) {\n    while ($item instanceof \\stdClass) {\n        $item = null;\n    }\n}",
        );
    }

    #[test]
    fn rewrites_a_parameter_before_another_value_only() {
        check(
            "<?php\nfunction run(?\\stdClass $item) {\n    if ($item) {}\n    $item = 5;\n    if ($item) {}\n}",
            "<?php\nfunction run(?\\stdClass $item) {\n    if ($item instanceof \\stdClass) {}\n    $item = 5;\n    if ($item) {}\n}",
        );
    }

    #[test]
    fn rewrites_a_do_while_null_compare() {
        check(
            "<?php\nfunction run(?\\stdClass $item) {\n    do {} while ($item !== null);\n}",
            "<?php\nfunction run(?\\stdClass $item) {\n    do {} while ($item instanceof \\stdClass);\n}",
        );
    }

    #[test]
    fn skips_a_nullable_scalar() {
        let source = "<?php\nfunction run(?string $item) {\n    if (!$item) {}\n    if ($item === null) {}\n}";
        check(source, source);
    }

    #[test]
    fn skips_a_docblock_only_type() {
        let source = "<?php\n/** @param \\stdClass|null $item */\nfunction run($item) {\n    if (!$item) {}\n}";
        check(source, source);
    }

    #[test]
    fn skips_empty_on_an_uninitialized_typed_property() {
        let source = "<?php\nfinal class Some {\n    private ?\\stdClass $id;\n    public function run() {\n        if (!empty($this->id)) {}\n    }\n}";
        check(source, source);
    }

    #[test]
    fn skips_a_truthiness_check_of_a_non_nullable_object() {
        let source = "<?php\nfunction run(\\stdClass $item) {\n    if (!$item) {}\n}";
        check(source, source);
    }

    #[test]
    fn skips_assignments_in_a_binary_operand_and_a_while_condition() {
        let source = "<?php\nclass Some {\n    private ?\\stdClass $item;\n    public function run(?\\stdClass $other) {\n        if (($this->item = $other) && $other) {}\n        while ($found = $this->get()) {}\n    }\n    private function get(): ?\\stdClass { return null; }\n}";
        check(source, source);
    }

    #[test]
    fn skips_a_short_ternary() {
        let source = "<?php\nfunction run(?\\stdClass $item) {\n    return $item ?: new \\stdClass();\n}";
        check(source, source);
    }

    #[test]
    fn skips_a_simple_xml_element_whose_empty_instance_is_falsy() {
        let source = "<?php\nfunction run(?\\SimpleXMLElement $xml) {\n    if (!$xml) {}\n}";
        check(source, source);
    }

    #[test]
    fn skips_a_gmp_or_bc_math_number_whose_zero_is_falsy() {
        let source = "<?php\nfunction run(?\\GMP $number, ?\\BcMath\\Number $decimal, ?\\stdClass $item) {\n    if ($decimal) {}\n    if ($number && $item) {}\n    return $number ? 1 : 0;\n}";
        check(
            source,
            &source.replace("$number && $item", "$number && $item instanceof \\stdClass"),
        );
    }

    #[test]
    fn rewrites_a_local_a_later_path_writes() {
        check(
            "<?php\nfunction run($name) {\n    $thrown = null;\n    try {\n        load($name);\n    } catch (\\Exception $e) {\n        $thrown = $e;\n    }\n    if ($thrown) {\n        throw $thrown;\n    }\n}",
            "<?php\nfunction run($name) {\n    $thrown = null;\n    try {\n        load($name);\n    } catch (\\Exception $e) {\n        $thrown = $e;\n    }\n    if ($thrown instanceof \\Exception) {\n        throw $thrown;\n    }\n}",
        );
    }

    #[test]
    fn keeps_an_empty_check_of_a_local_some_path_leaves_undefined() {
        let source = "<?php\nfunction run(?\\stdClass $item, $flag) {\n    if ($flag) {\n        $found = $item;\n    }\n    return empty($found);\n}";
        check(source, source);
    }
}
