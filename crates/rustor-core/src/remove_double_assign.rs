//! Drops an assignment that the very next statement overwrites, like
//! `$value = 1; $value = 2;`. The first value must be free of side effects and
//! the second must not read the target, a plain variable, a property fetch or
//! a static property fetch. The second value may hold calls only when the
//! target is a local variable no call can see, never a superglobal.

use std::cell::Cell;
use std::collections::HashSet;

use php_parser::ast::{ExprAssign, Node, Vec};
use php_parser::token::TokenId;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::single_name_part;
use rustor_base::rule::internal::nativefunction;
use rustor_base::rule::internal::nodeutil::{identifier_name, is_superglobal, text};
use rustor_base::rule::internal::nodewalk::{
    comment_text, inspect, inspect_mut, leading_token, remove_statements, token_text,
};
use rustor_base::rule::internal::sideeffect;

/// Functions that see the caller's local variables.
const SCOPE_READING_FUNCTIONS: &[&str] = &["compact", "extract", "get_defined_vars", "parse_str"];

/// Removes an assignment overwritten by the next statement.
#[derive(Default)]
pub struct RemoveDoubleAssign;

impl RemoveDoubleAssign {
    pub fn new() -> Self {
        RemoveDoubleAssign
    }
}

impl Rule for RemoveDoubleAssign {
    fn name(&self) -> &'static str {
        "remove-double-assign"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        // one variable scope per visit: the file, a function, a method, a closure
        inspect_mut(root, &mut |node| {
            match node {
                // the file scope, whose variables are globals any call can reach
                Node::Root(file) => {
                    let scope = Scope {
                        unsafe_names: None,
                        trimmed: Cell::new(false),
                    };
                    scope.trim_tree(arena, &mut file.stmts, false);
                    changed |= scope.trimmed.get();
                }
                Node::StmtFunction(function) => {
                    let scope = Scope::new(slice(&function.params), &[], slice(&function.stmts));
                    scope.trim_tree(arena, &mut function.stmts, false);
                    changed |= scope.trimmed.get();
                }
                Node::StmtClassMethod(method) => {
                    if let Some(Node::StmtStmtList(body)) = &mut method.stmt {
                        let scope = Scope::new(slice(&method.params), &[], slice(&body.stmts));
                        scope.trim_tree(arena, &mut body.stmts, false);
                        changed |= scope.trimmed.get();
                    }
                }
                Node::ExprClosure(closure) => {
                    let scope = Scope::new(slice(&closure.params), slice(&closure.uses), slice(&closure.stmts));
                    scope.trim_tree(arena, &mut closure.stmts, false);
                    changed |= scope.trimmed.get();
                }
                _ => {}
            }
            true
        });
        changed
    }
}

/// What one variable scope knows about its variables. No unsafe set marks
/// the file scope, where no variable is private to the code.
struct Scope {
    unsafe_names: Option<HashSet<String>>,
    /// Whether an assignment was dropped
    trimmed: Cell<bool>,
}

impl Scope {
    /// Collects the variables of a function-like scope a call could reach:
    /// by-reference parameters and uses, globals, statics, and every variable
    /// bound by reference anywhere in the body.
    fn new(params: &[Node<'_>], uses: &[Node<'_>], statements: &[Node<'_>]) -> Self {
        let mut unsafe_names = HashSet::new();
        for param in params {
            if let Node::Parameter(parameter) = param
                && parameter.ampersand_tkn.is_some()
            {
                mark_variable(&mut unsafe_names, parameter.var.as_ref());
            }
        }
        for using in uses {
            if let Node::ExprClosureUse(closure_use) = using
                && closure_use.ampersand_tkn.is_some()
            {
                mark_variable(&mut unsafe_names, closure_use.var.as_ref());
            }
        }
        for statement in statements {
            // nested closures too, as their by-reference uses bind the outer variable
            inspect(statement, &mut |node| {
                match node {
                    Node::StmtGlobal(global) => {
                        for variable in global.vars.iter().flatten() {
                            mark_variable(&mut unsafe_names, Some(variable));
                        }
                    }
                    Node::StmtStaticVar(static_var) => mark_variable(&mut unsafe_names, static_var.var.as_ref()),
                    Node::ExprAssignReference(assign) => {
                        mark_variable(&mut unsafe_names, assign.var.as_ref());
                        mark_variable(&mut unsafe_names, assign.expr.as_ref());
                    }
                    Node::ExprClosureUse(closure_use) if closure_use.ampersand_tkn.is_some() => {
                        mark_variable(&mut unsafe_names, closure_use.var.as_ref());
                    }
                    Node::StmtForeach(foreach) if foreach.ampersand_tkn.is_some() => {
                        mark_variable(&mut unsafe_names, foreach.var.as_ref());
                    }
                    Node::ExprArrayItem(item) if item.ampersand_tkn.is_some() => {
                        mark_variable(&mut unsafe_names, item.val.as_ref());
                    }
                    _ => {}
                }
                true
            });
        }
        Scope {
            unsafe_names: Some(unsafe_names),
            trimmed: Cell::new(false),
        }
    }

    /// Trims one statement list, then every block nested in it within the
    /// same scope, stopping at nested functions, closures and classes.
    fn trim_tree<'a>(
        &self,
        arena: &'a php_parser::ast::Arena,
        statements: &mut Option<Vec<'a, Node<'a>>>,
        in_try: bool,
    ) {
        let Some(statements) = statements else {
            return;
        };
        self.trim(arena, statements, in_try);
        for statement in statements.iter_mut() {
            self.trim_nested(arena, statement, in_try);
        }
    }

    fn trim_nested<'a>(&self, arena: &'a php_parser::ast::Arena, statement: &mut Node<'a>, in_try: bool) {
        let nested = |scope: &Self, node: &mut Option<Node<'a>>, in_try: bool| {
            if let Some(node) = node {
                scope.trim_nested(arena, node, in_try);
            }
        };
        match statement {
            Node::StmtStmtList(n) => self.trim_tree(arena, &mut n.stmts, in_try),
            Node::StmtIf(n) => {
                nested(self, &mut n.stmt, in_try);
                for else_if in n.else_if.iter_mut().flatten() {
                    self.trim_nested(arena, else_if, in_try);
                }
                nested(self, &mut n.r#else, in_try);
            }
            Node::StmtElseIf(n) => nested(self, &mut n.stmt, in_try),
            Node::StmtElse(n) => nested(self, &mut n.stmt, in_try),
            Node::StmtFor(n) => nested(self, &mut n.stmt, in_try),
            Node::StmtForeach(n) => nested(self, &mut n.stmt, in_try),
            Node::StmtWhile(n) => nested(self, &mut n.stmt, in_try),
            Node::StmtDo(n) => nested(self, &mut n.stmt, in_try),
            Node::StmtDeclare(n) => nested(self, &mut n.stmt, in_try),
            Node::StmtNamespace(n) => self.trim_tree(arena, &mut n.stmts, in_try),
            Node::StmtSwitch(n) => {
                for one_case in n.cases.iter_mut().flatten() {
                    self.trim_nested(arena, one_case, in_try);
                }
            }
            Node::StmtCase(n) => self.trim_tree(arena, &mut n.stmts, in_try),
            Node::StmtDefault(n) => self.trim_tree(arena, &mut n.stmts, in_try),
            Node::StmtTry(n) => {
                self.trim_tree(arena, &mut n.stmts, true);
                for catch in n.catches.iter_mut().flatten() {
                    self.trim_nested(arena, catch, true);
                }
                nested(self, &mut n.finally, true);
            }
            Node::StmtCatch(n) => self.trim_tree(arena, &mut n.stmts, true),
            Node::StmtFinally(n) => self.trim_tree(arena, &mut n.stmts, true),
            _ => {}
        }
    }

    /// Drops every assignment the next statement overwrites.
    fn trim<'a>(&self, arena: &'a php_parser::ast::Arena, statements: &mut Vec<'a, Node<'a>>, in_try: bool) {
        let dropped: HashSet<usize> = statements
            .windows(2)
            .filter(|pair| self.is_overwritten(&pair[0], &pair[1], in_try))
            .map(|pair| address(&pair[0]))
            .collect();
        if dropped.is_empty() {
            return;
        }
        self.trimmed.set(true);
        remove_statements(arena, statements, &mut |statement| {
            dropped.contains(&address(statement))
        });
    }

    /// Whether statement is a side-effect-free assignment that next assigns
    /// again, without anything observing it in between.
    fn is_overwritten(&self, statement: &Node<'_>, next: &Node<'_>, in_try: bool) -> bool {
        let Some(assign) = plain_assign(statement) else {
            return false;
        };
        if !comment_text(statement).is_empty() {
            return false;
        }
        if opens_with_trailing_comment(next) {
            return false;
        }
        let Some(next_assign) = plain_assign(next) else {
            return false;
        };
        if !is_target(assign.var.as_ref())
            || !(self.is_pure(assign.expr.as_ref()) || assign.expr.as_ref().is_some_and(is_closure))
        {
            return false;
        }
        let target_text = assign.var.as_ref().map(token_text).unwrap_or_default();
        if target_text != next_assign.var.as_ref().map(token_text).unwrap_or_default() {
            return false;
        }
        if next_assign
            .expr
            .as_ref()
            .is_some_and(|expr| mentions(expr, &target_text))
        {
            return false;
        }
        if next_assign.expr.as_ref().is_some_and(reads_scope) {
            return false;
        }
        self.is_pure(next_assign.expr.as_ref()) || !in_try && self.is_private_variable(assign.var.as_ref())
    }

    /// Whether a target is a local variable of a function scope that nothing
    /// outside the plain flow of the function can reach.
    fn is_private_variable(&self, target: Option<&Node<'_>>) -> bool {
        let Some(unsafe_names) = &self.unsafe_names else {
            return false;
        };
        let Some(Node::ExprVariable(variable)) = target else {
            return false;
        };
        identifier_name(variable.name.as_ref())
            .is_some_and(|name| name != "$this" && !is_superglobal(name) && !unsafe_names.contains(name))
    }

    /// Whether evaluating an expression has no side effect, as Rector reads it: operators, fetches and calls of
    /// native functions PHPStan knows to have none, or a php-parser node or an array built from those.
    fn is_pure(&self, node: Option<&Node<'_>>) -> bool {
        let Some(node) = node else {
            return false;
        };
        if sideeffect::pure_with(Some(node), &is_native_without_side_effects) {
            return true;
        }
        match node {
            Node::ExprArray(array) => array.items.iter().flatten().all(|item| {
                let Node::ExprArrayItem(item) = item else {
                    return false;
                };
                item.ampersand_tkn.is_none()
                    && item.ellipsis_tkn.is_none()
                    && (item.key.is_none() || self.is_pure(item.key.as_ref()))
                    && (item.val.is_none() || self.is_pure(item.val.as_ref()))
            }),
            Node::ExprNew(new) => {
                let Some(class_name) = new.class.as_ref().and_then(resolved_name) else {
                    return false;
                };
                if !class_name.trim_start_matches('\\').starts_with("PhpParser\\") {
                    return false;
                }
                new.args.iter().flatten().all(|item| {
                    matches!(item, Node::Argument(argument)
                        if argument.name.is_none()
                            && argument.variadic_tkn.is_none()
                            && self.is_pure(argument.expr.as_ref()))
                })
            }
            _ => false,
        }
    }
}

/// Whether a function name is one of a native function without side effects.
fn is_native_without_side_effects(name: &str) -> bool {
    nativefunction::has_no_side_effects(name)
}

/// Whether the value is a closure or arrow function, whose body does not run on assign.
fn is_closure(node: &Node<'_>) -> bool {
    matches!(node, Node::ExprClosure(_) | Node::ExprArrowFunction(_))
}

fn mark_variable(unsafe_names: &mut HashSet<String>, node: Option<&Node<'_>>) {
    if let Some(Node::ExprVariable(variable)) = node
        && let Some(name) = identifier_name(variable.name.as_ref())
    {
        unsafe_names.insert(name.to_string());
    }
}

/// Whether the first comment before a statement sits on the line the previous
/// statement ends at, like `$url = '...'; // rss 2.0`.
fn opens_with_trailing_comment(statement: &Node<'_>) -> bool {
    leading_token(statement)
        .and_then(|token| token.free_floating)
        .unwrap_or_default()
        .iter()
        .find(|trivia| trivia.id != TokenId::T_WHITESPACE || trivia.bytes().contains(&b'\n'))
        .is_some_and(|trivia| trivia.id != TokenId::T_WHITESPACE)
}

/// The plain `=` assignment a statement consists of.
fn plain_assign<'t, 'a>(statement: &'t Node<'a>) -> Option<&'t ExprAssign<'a>> {
    match statement {
        Node::StmtExpression(expression) => match &expression.expr {
            Some(Node::ExprAssign(assign)) => Some(assign),
            _ => None,
        },
        _ => None,
    }
}

/// Whether an assignment target is a named variable, a named property of a
/// side-effect-free object, or a named static property of a named class.
fn is_target(node: Option<&Node<'_>>) -> bool {
    match node {
        Some(Node::ExprVariable(variable)) => matches!(variable.name, Some(Node::Identifier(_))),
        Some(target @ Node::ExprPropertyFetch(_)) => sideeffect::free(target),
        Some(Node::ExprStaticPropertyFetch(fetch)) => {
            single_name_part(fetch.class.as_ref()).is_some()
                && matches!(&fetch.prop, Some(Node::ExprVariable(variable))
                    if matches!(variable.name, Some(Node::Identifier(_))))
        }
        _ => false,
    }
}

/// Whether any node of a subtree is written as text.
fn mentions(node: &Node<'_>, text: &str) -> bool {
    let mut found = false;
    inspect(node, &mut |child| {
        if !found && token_text(child) == text {
            found = true;
        }
        !found
    });
    found
}

/// Whether an expression can see the local variables of the scope it runs
/// in: an include, an eval, or a call like compact().
fn reads_scope(node: &Node<'_>) -> bool {
    let mut reads = false;
    inspect(node, &mut |child| {
        if !reads && is_scope_reader(child) {
            reads = true;
        }
        !reads
    });
    reads
}

fn is_scope_reader(node: &Node<'_>) -> bool {
    match node {
        Node::ExprInclude(_)
        | Node::ExprIncludeOnce(_)
        | Node::ExprRequire(_)
        | Node::ExprRequireOnce(_)
        | Node::ExprEval(_) => true,
        Node::ExprFunctionCall(call) => match single_name_part(call.function.as_ref()) {
            // a dynamic call could name any function
            None => true,
            Some(part) => SCOPE_READING_FUNCTIONS.contains(&text(part.value).to_lowercase().as_str()),
        },
        _ => false,
    }
}

fn slice<'t, 'a>(nodes: &'t Option<Vec<'a, Node<'a>>>) -> &'t [Node<'a>] {
    nodes.as_deref().unwrap_or_default()
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

#[cfg(test)]
mod tests {
    use super::RemoveDoubleAssign;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveDoubleAssign::new(), source, expected);
    }

    #[test]
    fn drops_a_repeated_variable_assign() {
        check(
            "<?php
function run()
{
    $value = 1;
    $value = 1;
    return $value;
}",
            "<?php
function run()
{
    $value = 1;
    return $value;
}",
        );
    }

    #[test]
    fn drops_an_overwritten_closure() {
        for closure in ["function () use ($i) {\n        $i++;\n    }", "fn () => $i++"] {
            check(
                &format!(
                    "<?php\nfunction run(int $i)\n{{\n    $value = {closure};\n    $value = 5;\n    return $value;\n}}"
                ),
                "<?php\nfunction run(int $i)\n{\n    $value = 5;\n    return $value;\n}",
            );
        }
    }

    #[test]
    fn keeps_the_blank_line_after_a_namespace_declaration() {
        check(
            "<?php

namespace App;

$value = 1;
$value = 2;",
            "<?php

namespace App;

$value = 2;",
        );
    }

    #[test]
    fn drops_a_variable_assign_overwritten_by_another_value() {
        check(
            "<?php
function run($other)
{
    $value = [];
    $value = $other;
    return $value;
}",
            "<?php
function run($other)
{
    $value = $other;
    return $value;
}",
        );
    }

    #[test]
    fn drops_a_php_parser_node_assign_overwritten_by_another() {
        check(
            "<?php
use PhpParser\\Node\\Identifier;
function run($node, $name)
{
    $node->name = new Identifier($name);
    $node->name = new Identifier($name);
}",
            "<?php
use PhpParser\\Node\\Identifier;
function run($node, $name)
{
    $node->name = new Identifier($name);
}",
        );
    }

    #[test]
    fn keeps_a_new_of_another_class_whose_constructor_may_act() {
        let source = "<?php
use App\\Identifier;
function run($node, $name)
{
    $node->name = new Identifier($name);
    $node->name = new Identifier($name);
}";
        check(source, source);
    }

    #[test]
    fn drops_a_property_assign_overwritten_next() {
        check(
            "<?php
class SomeClass
{
    public function run($items)
    {
        $this->items = [];
        $this->items = $items;
    }
}",
            "<?php
class SomeClass
{
    public function run($items)
    {
        $this->items = $items;
    }
}",
        );
    }

    #[test]
    fn drops_a_static_property_assign_overwritten_next() {
        check(
            "<?php
function run()
{
    Registry::$count = 0;
    Registry::$count = -1;
}",
            "<?php
function run()
{
    Registry::$count = -1;
}",
        );
    }

    #[test]
    fn drops_every_assign_of_a_chain_but_the_last() {
        check(
            "<?php
function run()
{
    $value = 1;
    $value = 2;
    $value = 3;
    return $value;
}",
            "<?php
function run()
{
    $value = 3;
    return $value;
}",
        );
    }

    #[test]
    fn keeps_an_assign_whose_value_is_a_call() {
        let source = "<?php
function run($items)
{
    $value = array_pop($items);
    $value = 1;
    return $value;
}";
        check(source, source);
    }

    #[test]
    fn drops_a_pure_built_in_call_over_literals_overwritten_next() {
        check(
            "<?php
function run()
{
    $value = strlen('test');
    $value = strlen('test');
    return $value;
}",
            "<?php
function run()
{
    $value = strlen('test');
    return $value;
}",
        );
    }

    #[test]
    fn drops_nested_built_in_calls_without_side_effects() {
        check(
            "<?php
function run(array $row, string $name)
{
    $title = trim(strtolower($row['title'] . $name));
    $title = trim((string) $name);

    return $title;
}",
            "<?php
function run(array $row, string $name)
{
    $title = trim((string) $name);

    return $title;
}",
        );
    }

    #[test]
    fn keeps_a_value_with_a_nested_side_effect() {
        let source = "<?php
function run($file, array $parts)
{
    $date = $year = null;
    $date = 1;
    $line = trim(fgets($file));
    $line = trim(fgets($file));
    $version = (int) array_shift($parts);
    $version = 5;

    return [$date, $year, $line, $version, $parts];
}";
        check(source, source);
    }

    #[test]
    fn drops_a_local_variable_assign_overwritten_by_a_call() {
        check(
            "<?php
class SomeClass
{
    public function create($input)
    {
        $items = $input;
        $items = $this->getItems();
        return $items;
    }
}",
            "<?php
class SomeClass
{
    public function create($input)
    {
        $items = $this->getItems();
        return $items;
    }
}",
        );
    }

    #[test]
    fn drops_a_repeated_assign_in_a_nested_block() {
        check(
            "<?php
function run($flag)
{
    if ($flag) {
        $value = null;
        $value = compute();
        return $value;
    }
}",
            "<?php
function run($flag)
{
    if ($flag) {
        $value = compute();
        return $value;
    }
}",
        );
    }

    #[test]
    fn keeps_a_local_variable_assign_overwritten_by_a_call_inside_a_try() {
        let source = "<?php
function run()
{
    try {
        if (true) {
            $value = null;
            $value = compute();
        }
    } catch (Exception $exception) {
    }
    return $value;
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_by_reference_parameter_overwritten_by_a_call() {
        let source = "<?php
function run(&$value)
{
    $value = null;
    $value = compute();
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_global_overwritten_by_a_call() {
        let source = "<?php
function run()
{
    global $value;
    $value = null;
    $value = compute();
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_file_scope_variable_overwritten_by_a_call() {
        let source = "<?php\n$value = null;\n$value = compute();";
        check(source, source);
    }

    #[test]
    fn keeps_a_variable_captured_by_reference_overwritten_by_a_call() {
        let source = "<?php
function run()
{
    $read = function () use (&$value) {
        return $value;
    };
    $value = 1;
    $value = $read();
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_variable_overwritten_by_compact() {
        let source = "<?php
function run()
{
    $value = 1;
    $value = compact('value');
    return $value;
}";
        check(source, source);
    }

    #[test]
    fn keeps_an_assign_overwritten_by_a_call() {
        let source = "<?php
class SomeClass
{
    public function run()
    {
        $this->value = 1;
        $this->value = $this->compute();
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_superglobal_assign_overwritten_by_a_call_that_can_read_it() {
        let source = "<?php
class UserTest
{
    public function testCookieLogin(): void
    {
        $_SESSION = [];
        $_SESSION = Craft::$app->getSession()->restore();
    }
}";
        check(source, source);
    }

    #[test]
    fn drops_a_superglobal_assign_overwritten_by_a_side_effect_free_value() {
        check(
            "<?php
function run()
{
    $_SESSION = [];
    $_SESSION = ['id' => 1];
}",
            "<?php
function run()
{
    $_SESSION = ['id' => 1];
}",
        );
    }

    #[test]
    fn keeps_an_assign_the_next_value_reads() {
        let source = "<?php
function run()
{
    $value = [1];
    $value = [$value];
    return $value;
}";
        check(source, source);
    }

    #[test]
    fn keeps_assigns_to_different_targets() {
        let source = "<?php
function run()
{
    $first = 1;
    $second = 1;
    return $first + $second;
}";
        check(source, source);
    }

    #[test]
    fn keeps_an_array_dim_assign() {
        let source = "<?php
function run()
{
    $items['key'] = 1;
    $items['key'] = 2;
    return $items;
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_property_assign_on_a_call_result() {
        let source = "<?php
function run($object)
{
    $object->getService()->property = 1;
    $object->getService()->property = 2;
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_compound_assign() {
        let source = "<?php
function run()
{
    $value = 1;
    $value += 1;
    return $value;
}";
        check(source, source);
    }

    #[test]
    fn keeps_an_assign_carrying_a_comment() {
        let source = "<?php
function run()
{
    // default
    $value = 1;
    $value = 2;
    return $value;
}";
        check(source, source);
    }

    #[test]
    fn keeps_the_blank_line_before_a_dropped_assign() {
        check(
            "<?php
function run()
{
    foo();

    $list = [];
    $list = bar();
    return $list;
}",
            "<?php
function run()
{
    foo();

    $list = bar();
    return $list;
}",
        );
    }

    /// rss-bridge: alternative feed urls.
    #[test]
    fn keeps_an_assign_with_a_trailing_comment() {
        let source = "<?php
function run()
{
    $url = 'https://example.com/rss-1.xml'; // rss 1.0
    $url = 'https://example.com/rss-2.xml'; // rss 2.0
    $url = 'https://example.com/atom.xml'; // atom
    return $url;
}";
        check(source, source);
    }
}
