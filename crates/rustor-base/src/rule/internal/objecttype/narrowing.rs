//! Narrows a local to the class an `instanceof` check, an `assert()` of one or a PHPUnit
//! `assertInstanceOf()` proves, as PHPStan does: within the guarded `if` branch, or in the statements
//! following an early exit or the assertion. A region that may write the local is left out.

use std::collections::HashMap;

use php_parser::ast::{Node, is_reserved_type};
use php_parser::visitor::nsresolver::resolved_name;
use php_parser::visitor::walk::for_each_child;

use super::{collect_assigned, node_id, normalize, variable_name_of};
use crate::rule::internal::funccall::single_name_part;
use crate::rule::internal::nodeutil::{identifier_name, text};
use crate::rule::internal::nodewalk::inspect;
use crate::rule::internal::variablescope::has_hidden_access;

/// The classes each narrowed variable read, by node id, is an instance of.
pub(super) fn narrowings(root: &Node<'_>) -> HashMap<usize, Vec<String>> {
    let mut narrowed = HashMap::new();
    inspect(root, &mut |node| {
        match node {
            Node::StmtStmtList(list) => scan(list.stmts.as_deref().unwrap_or_default(), &mut narrowed),
            Node::StmtFunction(function) => scan(function.stmts.as_deref().unwrap_or_default(), &mut narrowed),
            Node::ExprClosure(closure) => scan(closure.stmts.as_deref().unwrap_or_default(), &mut narrowed),
            Node::StmtCatch(catch) => scan(catch.stmts.as_deref().unwrap_or_default(), &mut narrowed),
            _ => {}
        }
        true
    });
    narrowed
}

/// Records the narrowings one statement list proves.
fn scan(statements: &[Node<'_>], narrowed: &mut HashMap<usize, Vec<String>>) {
    for (index, statement) in statements.iter().enumerate() {
        match statement {
            Node::StmtIf(if_statement) => {
                let Some(condition) = if_statement.cond.as_ref() else {
                    continue;
                };
                if let Some(body) = if_statement.stmt.as_ref() {
                    for (name, class) in conjunct_checks(condition) {
                        narrow(name, class, std::slice::from_ref(body), narrowed);
                    }
                }
                let exits = if_statement.stmt.as_ref().is_some_and(always_exits);
                let alone =
                    if_statement.else_if.as_deref().unwrap_or_default().is_empty() && if_statement.r#else.is_none();
                if exits
                    && alone
                    && let Some((name, class)) = negated_check(condition)
                {
                    narrow(name, class, &statements[index + 1..], narrowed);
                }
            }
            Node::StmtExpression(expression) => {
                if let Some((name, class)) = expression.expr.as_ref().and_then(asserted_instance) {
                    narrow(name, class, &statements[index + 1..], narrowed);
                }
            }
            _ => {}
        }
    }
}

/// Marks the reads of the variable within region as instances of class, unless region may write it.
fn narrow<'a>(name: &'a str, class: String, region: &[Node<'a>], narrowed: &mut HashMap<usize, Vec<String>>) {
    if region.is_empty() || region.iter().any(has_hidden_access) {
        return;
    }
    for statement in region {
        let mut values = Vec::new();
        let mut written = false;
        collect_assigned(statement, None, name, false, &mut values, &mut written);
        if written || !values.is_empty() || passes_variable(statement, name) {
            return;
        }
    }
    let mut reads = Vec::new();
    for statement in region {
        collect_reads(statement, name, &mut reads);
    }
    for read in reads {
        narrowed.insert(read, vec![class.clone()]);
    }
}

/// The reads of a variable, skipping nested functions, closures, classes and arrow functions shadowing it.
fn collect_reads(node: &Node<'_>, name: &str, reads: &mut Vec<usize>) {
    match node {
        Node::StmtFunction(_)
        | Node::ExprClosure(_)
        | Node::StmtClass(_)
        | Node::StmtTrait(_)
        | Node::StmtInterface(_)
        | Node::StmtEnum(_) => return,
        Node::ExprArrowFunction(arrow)
            if arrow
                .params
                .iter()
                .flatten()
                .any(|parameter| matches!(parameter, Node::Parameter(declared) if variable_name_of(declared.var.as_ref()) == name)) =>
        {
            return;
        }
        Node::ExprVariable(variable) if identifier_name(variable.name.as_ref()) == Some(name) => {
            reads.push(node_id(node));
        }
        _ => {}
    }
    for_each_child(node, &mut |child| collect_reads(child, name, reads));
}

/// Whether the variable is passed as an argument, which a by-reference parameter may write, other than to a
/// PHPUnit `assert*()` method or `assert()`, which take it by value.
fn passes_variable(node: &Node<'_>, name: &str) -> bool {
    let mut found = false;
    inspect(node, &mut |child| {
        let arguments = match child {
            Node::ExprFunctionCall(call) => {
                if single_name_part(call.function.as_ref())
                    .is_some_and(|part| text(part.value).eq_ignore_ascii_case("assert"))
                {
                    return true;
                }
                &call.args
            }
            Node::ExprMethodCall(call) => {
                if is_assert_method(call.method.as_ref()) {
                    return true;
                }
                &call.args
            }
            Node::ExprStaticCall(call) => {
                if is_assert_method(call.call.as_ref()) {
                    return true;
                }
                &call.args
            }
            Node::ExprNew(new) => &new.args,
            _ => return !found,
        };
        found |= arguments.iter().flatten().any(
            |argument| matches!(argument, Node::Argument(argument) if variable_name_of(argument.expr.as_ref()) == name),
        );
        !found
    });
    found
}

fn is_assert_method(method: Option<&Node<'_>>) -> bool {
    identifier_name(method).is_some_and(|name| name.starts_with("assert"))
}

/// The `$var instanceof Foo` checks a condition proves true: itself, or each side of an `&&`.
fn conjunct_checks<'a>(condition: &Node<'a>) -> Vec<(&'a str, String)> {
    match condition {
        Node::ExprBrackets(brackets) => brackets.expr.as_ref().map(conjunct_checks).unwrap_or_default(),
        Node::ExprBinaryBooleanAnd(and) => {
            let mut checks = and.left.as_ref().map(conjunct_checks).unwrap_or_default();
            checks.extend(and.right.as_ref().map(conjunct_checks).unwrap_or_default());
            checks
        }
        _ => instance_check(condition).into_iter().collect(),
    }
}

/// The check a `!($var instanceof Foo)` condition negates.
fn negated_check<'a>(condition: &Node<'a>) -> Option<(&'a str, String)> {
    match condition {
        Node::ExprBrackets(brackets) => negated_check(brackets.expr.as_ref()?),
        Node::ExprBooleanNot(not) => instance_check(unwrap_brackets(not.expr.as_ref()?)),
        _ => None,
    }
}

fn unwrap_brackets<'t, 'a>(node: &'t Node<'a>) -> &'t Node<'a> {
    match node {
        Node::ExprBrackets(brackets) => brackets.expr.as_ref().map_or(node, unwrap_brackets),
        _ => node,
    }
}

/// A `$var instanceof Foo` check of a local against a plainly named class.
fn instance_check<'a>(node: &Node<'a>) -> Option<(&'a str, String)> {
    let Node::ExprInstanceOf(check) = unwrap_brackets(node) else {
        return None;
    };
    let name = local_name(check.expr.as_ref()?)?;
    Some((name, class_name(check.class.as_ref()?)?))
}

/// The variable and class an `assert($var instanceof Foo)` or `assertInstanceOf(Foo::class, $var)` proves.
fn asserted_instance<'a>(expr: &Node<'a>) -> Option<(&'a str, String)> {
    let (method, arguments) = match expr {
        Node::ExprFunctionCall(call) => {
            let part = single_name_part(call.function.as_ref())?;
            if !text(part.value).eq_ignore_ascii_case("assert") {
                return None;
            }
            let [Node::Argument(argument), ..] = call.args.as_deref()? else {
                return None;
            };
            return instance_check(argument.expr.as_ref()?);
        }
        Node::ExprMethodCall(call) if variable_name_of(call.var.as_ref()) == "$this" => {
            (call.method.as_ref(), &call.args)
        }
        Node::ExprStaticCall(call) => {
            let class = call.class.as_ref()?;
            let receiver = match class {
                Node::Identifier(identifier) => text(identifier.value).to_string(),
                _ => resolved_name(class)?.to_string(),
            };
            if !matches!(receiver.to_lowercase().as_str(), "self" | "static" | "parent") {
                return None;
            }
            (call.call.as_ref(), &call.args)
        }
        _ => return None,
    };
    if !identifier_name(method)?.eq_ignore_ascii_case("assertInstanceOf") {
        return None;
    }
    let [Node::Argument(expected), Node::Argument(actual), ..] = arguments.as_deref()? else {
        return None;
    };
    if expected.name.is_some() || actual.name.is_some() || expected.variadic_tkn.is_some() {
        return None;
    }
    let Some(Node::ExprClassConstFetch(fetch)) = expected.expr.as_ref() else {
        return None;
    };
    if !identifier_name(fetch.r#const.as_ref())?.eq_ignore_ascii_case("class") {
        return None;
    }
    Some((local_name(actual.expr.as_ref()?)?, class_name(fetch.class.as_ref()?)?))
}

fn local_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    let name = variable_name_of(Some(unwrap_brackets(node)));
    (!name.is_empty() && name != "$this").then_some(name)
}

/// A plainly named class, `self`, `static`, `parent` and reserved types declined.
fn class_name(node: &Node<'_>) -> Option<String> {
    if !matches!(
        node,
        Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)
    ) {
        return None;
    }
    let name = normalize(resolved_name(node)?);
    if is_reserved_type(name) || matches!(name.to_lowercase().as_str(), "self" | "static" | "parent") {
        return None;
    }
    Some(name.to_string())
}

/// Whether a statement never completes normally: it returns, throws, exits, breaks or continues, alone or as
/// the last statement of a block.
fn always_exits(statement: &Node<'_>) -> bool {
    match statement {
        Node::StmtStmtList(list) => list
            .stmts
            .as_deref()
            .unwrap_or_default()
            .last()
            .is_some_and(always_exits),
        Node::StmtReturn(_) | Node::StmtThrow(_) | Node::StmtBreak(_) | Node::StmtContinue(_) => true,
        Node::StmtExpression(expression) => matches!(expression.expr, Some(Node::ExprThrow(_) | Node::ExprExit(_))),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Node;

    use super::*;
    use crate::testing::with_root;

    /// The class each read of `$x` is narrowed to, in source order.
    fn narrowed_reads(source: &str) -> Vec<Option<String>> {
        with_root(source, |_, root| {
            let root = &*root;
            let narrowed = narrowings(root);
            let mut reads = Vec::new();
            inspect(root, &mut |node| {
                if let Node::ExprVariable(variable) = node
                    && identifier_name(variable.name.as_ref()) == Some("$x")
                {
                    reads.push(narrowed.get(&node_id(node)).map(|classes| classes.join("|")));
                }
                true
            });
            reads
        })
    }

    #[test]
    fn narrows_inside_an_instanceof_branch() {
        let source = r#"<?php
use App\ForeignKey;
function run($x, $other) {
    if ($x instanceof ForeignKey) {
        $x->setColumns(array_merge((array)$x->getReferencedColumns(), []));
    }
    if ($other && $x instanceof ForeignKey) {
        $x->run();
    } else {
        $x->run();
    }
    $x->run();
}
"#;
        let foreign_key = Some("App\\ForeignKey".to_string());
        assert_eq!(
            narrowed_reads(source),
            vec![
                None,
                None,
                foreign_key.clone(),
                foreign_key.clone(),
                None,
                foreign_key,
                None,
                None
            ]
        );
    }

    #[test]
    fn narrows_after_an_early_exit() {
        let source = r#"<?php
function run($x) {
    if (!$x instanceof \Foo) {
        throw new \Exception();
    }
    $x->run();
}
function other($x) {
    if (!($x instanceof \Foo)) {
        return;
    } else {
        $x->run();
    }
    $x->run();
}
"#;
        let foo = Some("Foo".to_string());
        assert_eq!(narrowed_reads(source), vec![None, None, foo, None, None, None, None]);
    }

    #[test]
    fn narrows_after_an_assertion() {
        let source = r#"<?php
class FooTest {
    public function testAssertInstanceOf() {
        $x = make();
        $this->assertInstanceOf(\Foo::class, $x);
        $this->assertSame('tag', $x->getName());
    }
    public function testStaticAssert() {
        $x = make();
        self::assertInstanceOf(\Foo::class, $x);
        $x->run();
    }
    public function testAssert() {
        $x = make();
        assert($x instanceof \Foo);
        $x->run();
    }
    public function testOtherObject() {
        $x = make();
        $other->assertInstanceOf(\Foo::class, $x);
        $x->run();
    }
}
"#;
        let foo = Some("Foo".to_string());
        assert_eq!(
            narrowed_reads(source),
            vec![
                None,
                None,
                foo.clone(),
                None,
                None,
                foo.clone(),
                None,
                None,
                foo,
                None,
                None,
                None
            ]
        );
    }

    #[test]
    fn leaves_a_region_that_may_write_the_variable() {
        let source = r#"<?php
function run($x, $other) {
    if ($x instanceof \Foo) {
        $x->run();
        $x = $other;
    }
    if ($x instanceof \Foo) {
        preg_match('/a/', 'a', $x);
    }
    if ($x instanceof \Foo) {
        $closure = function () use (&$x) {};
    }
    if (!$x instanceof \Foo) {
        $x->run();
    }
    $x->run();
    if ($x instanceof \Foo) {
        extract([]);
        $x->run();
    }
    if ($x instanceof \Foo) {
        $closure = function () use ($x) { return $x; };
        $arrow = fn($x) => $x;
    }
}
"#;
        assert!(narrowed_reads(source).iter().all(Option::is_none));
    }
}
