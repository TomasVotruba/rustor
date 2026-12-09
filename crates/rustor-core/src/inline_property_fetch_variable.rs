//! Removes a local variable that only aliases a plain `$this->name` property
//! fetch, reading the property directly at every use, only when nothing in
//! the function body can make the fetch differ from the aliased value.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Arena, ExprPropertyFetch, ExprVariable, Identifier, IntoNode, Node, Vec};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::walk::for_each_child;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token, replace, set_leading_trivia};
use rustor_base::rule::internal::tokens;

/// Superglobals live outside every function scope, so a write to one is
/// never a removable alias.
const SUPERGLOBALS: &[&str] = &[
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

/// Inlines a variable that only aliases a `$this` property fetch.
#[derive(Default)]
pub struct InlinePropertyFetchVariable;

impl InlinePropertyFetchVariable {
    pub fn new() -> Self {
        InlinePropertyFetchVariable
    }
}

impl Rule for InlinePropertyFetchVariable {
    fn name(&self) -> &'static str {
        "inline-property-fetch-variable"
    }

    /// Handles one function-like body per visit; nested ones are reached by
    /// the walk, each analysed in its own variable scope.
    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            match node {
                Node::StmtClassMethod(method) => {
                    let escaping = reference_names(method.params.iter().flatten());
                    if let Some(Node::StmtStmtList(body)) = method.stmt.as_mut()
                        && let Some(statements) = body.stmts.as_mut()
                    {
                        changed |= inline_scope(arena, statements, &escaping);
                    }
                }
                Node::StmtFunction(function) => {
                    let escaping = reference_names(function.params.iter().flatten());
                    if let Some(statements) = function.stmts.as_mut() {
                        changed |= inline_scope(arena, statements, &escaping);
                    }
                }
                Node::ExprClosure(closure) => {
                    let escaping =
                        reference_names(closure.params.iter().flatten().chain(closure.uses.iter().flatten()));
                    if let Some(statements) = closure.stmts.as_mut() {
                        changed |= inline_scope(arena, statements, &escaping);
                    }
                }
                _ => {}
            }
            true
        });
        changed
    }
}

/// The by-reference parameters and closure uses of a function-like, whose
/// writes reach the caller's variable.
fn reference_names<'t, 'a: 't>(params: impl Iterator<Item = &'t Node<'a>>) -> HashSet<String> {
    let mut names = HashSet::new();
    for param in params {
        let (variable, ampersand) = match param {
            Node::Parameter(parameter) => (parameter.var.as_ref(), parameter.ampersand_tkn),
            Node::ExprClosureUse(closure_use) => (closure_use.var.as_ref(), closure_use.ampersand_tkn),
            _ => continue,
        };
        if let Some(name) = variable.and_then(variable_name)
            && ampersand.is_some()
        {
            names.insert(name.to_string());
        }
    }
    names
}

/// Drops every inlinable alias assignment from a function body and rewrites
/// the variable's reads into the property fetch. A variable named in
/// escaping is visible outside the body and is left alone. Tells whether it dropped any.
fn inline_scope<'a>(arena: &'a Arena, statements: &mut Vec<'a, Node<'a>>, escaping: &HashSet<String>) -> bool {
    let mut dropped = HashSet::new();
    let mut property_by_variable: HashMap<String, String> = HashMap::new();
    for (index, statement) in statements.iter().enumerate() {
        let Some((variable, property)) = alias_assignment(statement) else {
            continue;
        };
        if property_by_variable.contains_key(variable)
            || SUPERGLOBALS.contains(&variable)
            || escaping.contains(variable)
            // a docblock or `@var` above the alias narrows the property's type
            // for static analysis; inlining would drop it and orphan the doc
            || has_type_doc(statement)
            || !is_inlinable(statements, index, variable, property)
        {
            continue;
        }
        dropped.insert(index);
        property_by_variable.insert(variable.to_string(), property.to_string());
    }
    if dropped.is_empty() {
        return false;
    }

    let all = std::mem::replace(statements, Vec::new_in(arena));
    let mut pending_leading: std::vec::Vec<Token<'a>> = std::vec::Vec::new();
    for (index, mut statement) in all.into_iter().enumerate() {
        if dropped.contains(&index) {
            // a comment above the dropped assignment documents the code that
            // follows, so it moves onto the next kept statement; an alias opening
            // the body hands its line break on, so no blank line is left after
            // the opening brace
            if let Some(trivia) = leading_token(&statement).and_then(|leading| leading.free_floating)
                && (has_comment(trivia) || (statements.is_empty() && pending_leading.is_empty()))
            {
                pending_leading.extend_from_slice(trivia);
            }
            continue;
        }
        replace(&mut statement, &mut |node| {
            let property = property_by_variable.get(variable_name(node)?)?;
            let trivia = leading_token(node).and_then(|leading| leading.free_floating);
            Some(property_fetch(arena, property, trivia))
        });
        if !pending_leading.is_empty() {
            prepend_leading(arena, &mut statement, &pending_leading);
            pending_leading.clear();
        }
        statements.push(statement);
    }
    true
}

fn has_comment(trivia: &[Token<'_>]) -> bool {
    trivia
        .iter()
        .any(|item| item.id == TokenId::T_COMMENT || item.id == TokenId::T_DOC_COMMENT)
}

/// Whether a statement's leading trivia carries a docblock or a comment with
/// an `@var` tag.
fn has_type_doc(statement: &Node<'_>) -> bool {
    let Some(trivia) = leading_token(statement).and_then(|leading| leading.free_floating) else {
        return false;
    };
    trivia.iter().any(|item| {
        item.id == TokenId::T_DOC_COMMENT
            || (item.id == TokenId::T_COMMENT && item.bytes().windows(4).any(|window| window == b"@var"))
    })
}

/// Replaces the leading whitespace of a kept statement with the trivia of a
/// dropped one, which already ends with its own separator.
fn prepend_leading<'a>(arena: &'a Arena, statement: &mut Node<'a>, leading_trivia: &[Token<'a>]) {
    let Some(target) = leading_token(statement) else {
        return;
    };
    let mut remainder = target.free_floating.unwrap_or_default();
    while remainder.first().is_some_and(|first| first.id == TokenId::T_WHITESPACE) {
        remainder = &remainder[1..];
    }
    let mut combined = leading_trivia.to_vec();
    combined.extend_from_slice(remainder);
    let combined: &'a [Token<'a>] = arena.alloc_slice_copy(&combined);
    set_leading_trivia(arena, statement, Some(combined));
}

/// Builds a `$this->name` fetch whose leading token carries the trivia.
fn property_fetch<'a>(arena: &'a Arena, property: &str, trivia: tokens::Trivia<'a>) -> Node<'a> {
    let this_token = tokens::with_trivia(arena, tokens::token(arena, TokenId::T_VARIABLE, "$this"), trivia);
    let property_token = tokens::token(arena, TokenId::T_STRING, property);
    ExprPropertyFetch {
        var: Some(
            ExprVariable {
                name: Some(
                    Identifier {
                        identifier_tkn: Some(this_token),
                        value: this_token.value,
                        ..Default::default()
                    }
                    .node(arena),
                ),
                ..Default::default()
            }
            .node(arena),
        ),
        object_operator_tkn: Some(tokens::token(arena, TokenId::T_OBJECT_OPERATOR, "->")),
        prop: Some(
            Identifier {
                identifier_tkn: Some(property_token),
                value: property_token.value,
                ..Default::default()
            }
            .node(arena),
        ),
        ..Default::default()
    }
    .node(arena)
}

/// The variable and property names of an `$var = $this->name;` statement.
fn alias_assignment<'a>(statement: &Node<'a>) -> Option<(&'a str, &'a str)> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = &expression.expr else {
        return None;
    };
    let variable = variable_name(assign.var.as_ref()?)?;
    let Some(Node::ExprPropertyFetch(fetch)) = &assign.expr else {
        return None;
    };
    if !fetch.var.as_ref().is_some_and(is_this_variable) {
        return None;
    }
    Some((variable, identifier_name(fetch.prop.as_ref())?))
}

/// Whether the alias assigned at alias_index can be removed: no earlier use
/// of the variable, and no later write, reference or property reassignment
/// that would make the inlined fetch differ from the value the alias held.
fn is_inlinable(statements: &[Node<'_>], alias_index: usize, variable: &str, property: &str) -> bool {
    if statements[..alias_index]
        .iter()
        .any(|earlier| contains_variable(Some(earlier), variable))
    {
        return false;
    }
    let Node::StmtExpression(expression) = &statements[alias_index] else {
        return false;
    };
    let Some(candidate) = expression.expr.as_ref().map(address) else {
        return false;
    };
    let mut analysis = ScopeAnalysis {
        variable,
        property,
        candidate,
        unsafe_use: false,
    };
    for statement in &statements[alias_index..] {
        analysis.scan(statement);
        if analysis.unsafe_use {
            return false;
        }
    }
    true
}

/// Walks a function body from the alias onward, raising unsafe_use as soon
/// as it meets a use of the variable that inlining could not preserve.
struct ScopeAnalysis<'s> {
    variable: &'s str,
    property: &'s str,
    candidate: usize,
    unsafe_use: bool,
}

impl ScopeAnalysis<'_> {
    /// Inspects one node, then descends into its children. A nested function
    /// or class is a separate variable scope: any use of the name inside it
    /// stops the rewrite.
    fn scan(&mut self, node: &Node<'_>) {
        if self.unsafe_use {
            return;
        }
        match node {
            Node::ExprClosure(_)
            | Node::ExprArrowFunction(_)
            | Node::StmtFunction(_)
            | Node::StmtClass(_)
            | Node::StmtInterface(_)
            | Node::StmtTrait(_) => {
                self.unsafe_use = contains_variable(Some(node), self.variable);
                return;
            }
            // a method call on `$this` can reassign the aliased property
            Node::ExprMethodCall(call) if call.var.as_ref().is_some_and(is_this_variable) => {
                self.unsafe_use = true;
                return;
            }
            Node::ExprNullsafeMethodCall(call) if call.var.as_ref().is_some_and(is_this_variable) => {
                self.unsafe_use = true;
                return;
            }
            // `$alias(...)` would become `$this->name(...)`, a method call
            Node::ExprFunctionCall(call) if call.function.as_ref().and_then(variable_name) == Some(self.variable) => {
                self.unsafe_use = true;
                return;
            }
            Node::StmtForeach(foreach) => {
                if contains_variable(foreach.key.as_ref(), self.variable)
                    || contains_variable(foreach.var.as_ref(), self.variable)
                {
                    self.unsafe_use = true;
                    return;
                }
            }
            Node::ExprPreInc(n) => self.flag_write(n.var.as_ref()),
            Node::ExprPreDec(n) => self.flag_write(n.var.as_ref()),
            Node::ExprPostInc(n) => self.flag_write(n.var.as_ref()),
            Node::ExprPostDec(n) => self.flag_write(n.var.as_ref()),
            Node::StmtUnset(n) => n.vars.iter().flatten().for_each(|var| self.flag_write(Some(var))),
            Node::StmtGlobal(n) => n.vars.iter().flatten().for_each(|var| self.flag_write(Some(var))),
            Node::StmtStaticVar(n) => self.flag_write(n.var.as_ref()),
            Node::Argument(argument) => {
                if argument.ampersand_tkn.is_some() {
                    self.flag_write(argument.expr.as_ref());
                }
                // handing `$this` to a call lets the callee reassign the property
                if argument.expr.as_ref().is_some_and(is_this_variable) {
                    self.unsafe_use = true;
                    return;
                }
            }
            _ => {}
        }
        if self.unsafe_use {
            return;
        }
        if let Some((target, value, is_reference)) = assign_parts(node)
            && ((address(node) != self.candidate && contains_variable(target, self.variable))
                || (is_reference && contains_variable(value, self.variable))
                || contains_this_property_write(target, self.property))
        {
            self.unsafe_use = true;
            return;
        }
        for_each_child(node, &mut |child| self.scan(child));
    }

    fn flag_write(&mut self, target: Option<&Node<'_>>) {
        if contains_variable(target, self.variable) {
            self.unsafe_use = true;
        }
    }
}

/// The target and value of an assignment of any operator, and whether it
/// assigns by reference.
fn assign_parts<'t, 'a>(node: &'t Node<'a>) -> Option<(Option<&'t Node<'a>>, Option<&'t Node<'a>>, bool)> {
    let (target, value, is_reference) = match node {
        Node::ExprAssign(n) => (&n.var, &n.expr, false),
        Node::ExprAssignReference(n) => (&n.var, &n.expr, true),
        Node::ExprAssignBitwiseAnd(n) => (&n.var, &n.expr, false),
        Node::ExprAssignBitwiseOr(n) => (&n.var, &n.expr, false),
        Node::ExprAssignBitwiseXor(n) => (&n.var, &n.expr, false),
        Node::ExprAssignCoalesce(n) => (&n.var, &n.expr, false),
        Node::ExprAssignConcat(n) => (&n.var, &n.expr, false),
        Node::ExprAssignDiv(n) => (&n.var, &n.expr, false),
        Node::ExprAssignMinus(n) => (&n.var, &n.expr, false),
        Node::ExprAssignMod(n) => (&n.var, &n.expr, false),
        Node::ExprAssignMul(n) => (&n.var, &n.expr, false),
        Node::ExprAssignPlus(n) => (&n.var, &n.expr, false),
        Node::ExprAssignPow(n) => (&n.var, &n.expr, false),
        Node::ExprAssignShiftLeft(n) => (&n.var, &n.expr, false),
        Node::ExprAssignShiftRight(n) => (&n.var, &n.expr, false),
        _ => return None,
    };
    Some((target.as_ref(), value.as_ref(), is_reference))
}

/// Whether a subtree reads or writes a variable of the given name, nested
/// scopes included.
fn contains_variable(node: Option<&Node<'_>>, name: &str) -> bool {
    let Some(node) = node else {
        return false;
    };
    let mut found = false;
    inspect(node, &mut |node| {
        if variable_name(node) == Some(name) {
            found = true;
        }
        !found
    });
    found
}

/// Whether an assignment target writes `$this->name`.
fn contains_this_property_write(target: Option<&Node<'_>>, property: &str) -> bool {
    let Some(target) = target else {
        return false;
    };
    let mut found = false;
    inspect(target, &mut |node| {
        if let Node::ExprPropertyFetch(fetch) = node
            && fetch.var.as_ref().is_some_and(is_this_variable)
            && identifier_name(fetch.prop.as_ref()) == Some(property)
        {
            found = true;
        }
        !found
    });
    found
}

/// The name a variable is written with, `$` included.
fn variable_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    let Node::ExprVariable(variable) = node else {
        return None;
    };
    identifier_name(variable.name.as_ref())
}

fn is_this_variable(node: &Node<'_>) -> bool {
    variable_name(node) == Some("$this")
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&InlinePropertyFetchVariable::new(), source, expected);
    }

    fn unchanged(source: &str) {
        check(source, source);
    }

    #[test]
    fn inlines_a_single_method_call() {
        check(
            "<?php class A {\n    function run() {\n        $service = $this->service;\n        $service->handle();\n    }\n}",
            "<?php class A {\n    function run() {\n        $this->service->handle();\n    }\n}",
        );
    }

    #[test]
    fn inlines_every_read() {
        check(
            "<?php class A {\n    function run() {\n        $service = $this->service;\n        $service->handle();\n        return $service->version();\n    }\n}",
            "<?php class A {\n    function run() {\n        $this->service->handle();\n        return $this->service->version();\n    }\n}",
        );
    }

    #[test]
    fn inlines_an_alias_used_as_a_value_argument() {
        check(
            "<?php class A {\n    function run() {\n        $service = $this->service;\n        do_thing($service);\n    }\n}",
            "<?php class A {\n    function run() {\n        do_thing($this->service);\n    }\n}",
        );
    }

    #[test]
    fn keeps_an_alias_called_as_a_closure() {
        unchanged(
            "<?php class A {\n    function run($v) {\n        $callback = $this->_callback;\n        return $callback($v);\n    }\n}",
        );
    }

    #[test]
    fn drops_an_unused_alias() {
        check(
            "<?php class A {\n    function run() {\n        $service = $this->service;\n        return 1;\n    }\n}",
            "<?php class A {\n    function run() {\n        return 1;\n    }\n}",
        );
    }

    #[test]
    fn inlines_inside_a_closure_scope() {
        check(
            "<?php $callback = function () {\n    $service = $this->service;\n    return $service->version();\n};",
            "<?php $callback = function () {\n    return $this->service->version();\n};",
        );
    }

    #[test]
    fn leaves_an_alias_of_another_object() {
        unchanged(
            "<?php class A {\n    function run() {\n        $service = $other->service;\n        $service->handle();\n    }\n}",
        );
    }

    #[test]
    fn leaves_an_alias_of_a_chained_fetch() {
        unchanged(
            "<?php class A {\n    function run() {\n        $config = $this->service->config;\n        return $config;\n    }\n}",
        );
    }

    #[test]
    fn leaves_a_reassigned_variable() {
        unchanged(
            "<?php class A {\n    function run() {\n        $service = $this->service;\n        $service = $this->other;\n        return $service;\n    }\n}",
        );
    }

    #[test]
    fn leaves_a_variable_taken_by_reference() {
        unchanged(
            "<?php class A {\n    function run() {\n        $service = $this->service;\n        $alias = &$service;\n        return $service;\n    }\n}",
        );
    }

    #[test]
    fn leaves_a_variable_modified_with_a_compound_assignment() {
        unchanged(
            "<?php class A {\n    function run() {\n        $count = $this->count;\n        $count += 1;\n        return $count;\n    }\n}",
        );
    }

    #[test]
    fn leaves_a_variable_incremented_after_the_alias() {
        unchanged(
            "<?php class A {\n    function run() {\n        $count = $this->count;\n        $count++;\n        return $count;\n    }\n}",
        );
    }

    #[test]
    fn leaves_a_variable_used_as_a_foreach_target() {
        unchanged(
            "<?php class A {\n    function run() {\n        $item = $this->item;\n        foreach ($this->items as $item) {\n            echo $item;\n        }\n    }\n}",
        );
    }

    #[test]
    fn leaves_a_property_reassigned_after_the_alias() {
        unchanged(
            "<?php class A {\n    function run() {\n        $service = $this->service;\n        $this->service = null;\n        return $service;\n    }\n}",
        );
    }

    #[test]
    fn leaves_a_variable_read_before_the_alias() {
        unchanged(
            "<?php class A {\n    function run() {\n        echo $service;\n        $service = $this->service;\n        return $service;\n    }\n}",
        );
    }

    #[test]
    fn leaves_a_variable_captured_by_a_nested_closure() {
        unchanged(
            "<?php class A {\n    function run() {\n        $service = $this->service;\n        return function () use ($service) {\n            return $service;\n        };\n    }\n}",
        );
    }

    #[test]
    fn leaves_an_alias_that_is_not_a_top_level_statement() {
        unchanged(
            "<?php class A {\n    function run() {\n        if ($flag) {\n            $service = $this->service;\n        }\n        return $service;\n    }\n}",
        );
    }

    #[test]
    fn leaves_a_dynamic_property_fetch() {
        unchanged(
            "<?php class A {\n    function run() {\n        $service = $this->$name;\n        return $service;\n    }\n}",
        );
    }

    #[test]
    fn leaves_an_alias_when_a_this_method_call_may_change_the_property() {
        unchanged(
            "<?php class A {\n    function run() {\n        $errors = $this->errors;\n        $this->clearErrors();\n        return $errors;\n    }\n}",
        );
    }

    #[test]
    fn leaves_an_alias_when_a_nullsafe_this_method_call_may_change_the_property() {
        unchanged(
            "<?php class A {\n    function run() {\n        $errors = $this->errors;\n        $this?->clearErrors();\n        return $errors;\n    }\n}",
        );
    }

    #[test]
    fn leaves_an_alias_when_this_is_handed_to_a_call() {
        unchanged(
            "<?php class A {\n    function run() {\n        $errors = $this->errors;\n        reset_state($this);\n        return $errors;\n    }\n}",
        );
    }

    #[test]
    fn leaves_a_superglobal_assigned_from_a_property() {
        unchanged("<?php class A {\n    function tearDown() {\n        $_REQUEST = $this->originalRequest;\n    }\n}");
    }

    #[test]
    fn leaves_a_by_reference_parameter_assigned_from_a_property() {
        unchanged("<?php class A {\n    function fill(&$service) {\n        $service = $this->service;\n    }\n}");
    }

    #[test]
    fn leaves_a_by_reference_closure_use_assigned_from_a_property() {
        unchanged("<?php $callback = function () use (&$service) {\n    $service = $this->service;\n};");
    }

    #[test]
    fn keeps_a_comment_written_above_the_dropped_alias() {
        check(
            "<?php class A {\n    function run() {\n        // keep this note\n        $service = $this->service;\n        return $service->version();\n    }\n}",
            "<?php class A {\n    function run() {\n        // keep this note\n        return $this->service->version();\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_block_comment_and_its_blank_line_above_the_dropped_alias() {
        check(
            "<?php class A {\n    function run() {\n        /* important */\n\n        $email = $this->email;\n        return $email->getSubject();\n    }\n}",
            "<?php class A {\n    function run() {\n        /* important */\n\n        return $this->email->getSubject();\n    }\n}",
        );
    }

    #[test]
    fn leaves_no_blank_line_after_the_brace_when_the_first_statement_is_dropped() {
        check(
            "<?php class A {\n    function run() {\n        $classes = $this->types;\n\n        if ($classes === []) {\n            return [];\n        }\n        return $classes;\n    }\n}",
            "<?php class A {\n    function run() {\n        if ($this->types === []) {\n            return [];\n        }\n        return $this->types;\n    }\n}",
        );
    }

    #[test]
    fn leaves_an_alias_narrowed_by_a_var_docblock() {
        unchanged(
            "<?php class A {\n    function run() {\n        /** @var YiiQuery $query */\n        $query = $this->query;\n\n        $this->totalResults = $query->count('*', $this->db);\n    }\n}",
        );
    }

    #[test]
    fn leaves_an_alias_narrowed_by_a_var_comment() {
        unchanged(
            "<?php class A {\n    function run() {\n        /* @var Logger $logger */\n        $logger = $this->logger;\n        $logger->setTimezone($zone);\n    }\n}",
        );
    }
}
