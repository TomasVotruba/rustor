//! Replaces `PhpToken::tokenize()`, which PHP 8.0 added, with `token_get_all()`, and the reads of the tokens it
//! returns with their array or string forms.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use php_parser::ast::{Arena, ExprFunctionCall, IntoNode, Name, NamePart, Node, Vec};
use php_parser::token::TokenId;
use php_parser::visitor::nsresolver::resolved_name;
use php_parser::visitor::walk::for_each_child;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::node_id;
use rustor_base::rule::internal::funccall::single_name_part;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect, leading_token, replace_with_parent};
use rustor_base::rule::internal::precedence;
use rustor_base::rule::internal::snippet::{parse_expression, replacement};
use rustor_base::rule::internal::tokens;

/// Functions that read a token out of the array, or only look at it.
const POINTER_FUNCTIONS: &[&str] = &["current", "next", "reset", "end", "prev"];
const ARRAY_READERS: &[&str] = &["key", "count"];

/// Downgrades `PhpToken::tokenize()` to `token_get_all()`.
#[derive(Default)]
pub struct DowngradePhpToken;

/// What a node is replaced with.
enum Replacement {
    /// A token read, by the code of its ternary.
    Read(String),
    /// A `PhpToken::tokenize()` call, by `token_get_all()`.
    Tokenize,
}

type Parents<'t, 'a> = HashMap<usize, &'t Node<'a>>;

impl Rule for DowngradePhpToken {
    fn name(&self) -> &'static str {
        "downgrade-php-token"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["tokenize"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut replacements = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let mut parents = HashMap::new();
            collect_parents(tree, &mut parents);

            let mut scopes: HashMap<Option<usize>, Scope<'_, 'a>> = HashMap::new();
            let mut order = std::vec::Vec::new();
            inspect(tree, &mut |node| {
                match node {
                    Node::ExprStaticCall(call) if is_tokenize(call) => {
                        scope_for(&mut scopes, &mut order, node, &parents)
                            .tokenize_calls
                            .push(node);
                    }
                    Node::ExprVariable(variable) => {
                        let current = scope_for(&mut scopes, &mut order, node, &parents);
                        match identifier_name(variable.name.as_ref()) {
                            Some(name) => current.variables.push((node, name.trim_start_matches('$').to_string())),
                            None => current.dynamic = true,
                        }
                    }
                    _ => {}
                }
                true
            });
            for owner in order {
                if let Some(current) = scopes.get(&owner) {
                    current.plan(&parents, &mut replacements);
                }
            }
        }
        if replacements.is_empty() {
            return false;
        }

        let arena = context.arena;
        // whether each picked node needs brackets, by node id
        let picked = RefCell::new(HashMap::new());
        let mut changed = false;
        replace_with_parent(
            root,
            &mut |child, parent| {
                let Some(found) = replacements.remove(&node_id(child)) else {
                    return false;
                };
                let bracketed =
                    matches!(found, Replacement::Read(_)) && precedence::needs_brackets(parent, precedence::TERNARY);
                picked.borrow_mut().insert(node_id(child), (found, bracketed));
                true
            },
            &mut |node| {
                let (found, bracketed) = picked.borrow_mut().remove(&node_id(node))?;
                changed = true;
                match found {
                    Replacement::Read(code) => {
                        let ternary = replacement(arena, parse_expression(arena, &code)?, node);
                        if bracketed {
                            return Some(precedence::wrap(arena, ternary));
                        }
                        Some(ternary)
                    }
                    Replacement::Tokenize => token_get_all(arena, node),
                }
            },
        );
        changed
    }
}

fn collect_parents<'t, 'a>(node: &'t Node<'a>, parents: &mut Parents<'t, 'a>) {
    for_each_child(node, &mut |child| {
        parents.insert(node_id(child), node);
        collect_parents(child, parents);
    });
}

#[derive(Default)]
struct Scope<'t, 'a> {
    tokenize_calls: std::vec::Vec<&'t Node<'a>>,
    variables: std::vec::Vec<(&'t Node<'a>, String)>,
    dynamic: bool,
}

fn scope_for<'s, 't, 'a>(
    scopes: &'s mut HashMap<Option<usize>, Scope<'t, 'a>>,
    order: &mut std::vec::Vec<Option<usize>>,
    node: &Node<'a>,
    parents: &Parents<'t, 'a>,
) -> &'s mut Scope<'t, 'a> {
    let owner = scope_owner(node, parents);
    if !scopes.contains_key(&owner) {
        order.push(owner);
    }
    scopes.entry(owner).or_default()
}

/// The function or closure whose variables the node reads, none for the file's top level. An arrow function
/// reads its parent's, and a closure's `use` list belongs to the scope it captures from.
fn scope_owner(node: &Node<'_>, parents: &Parents<'_, '_>) -> Option<usize> {
    let direct = parents.get(&node_id(node)).copied();
    let mut current = direct;
    while let Some(ancestor) = current {
        match ancestor {
            Node::StmtFunction(_) | Node::StmtClassMethod(_) => return Some(node_id(ancestor)),
            Node::ExprClosure(_) => {
                let in_use = direct.is_some_and(|direct| {
                    matches!(direct, Node::ExprClosureUse(_))
                        && parents
                            .get(&node_id(direct))
                            .is_some_and(|grandparent| node_id(grandparent) == node_id(ancestor))
                });
                if !in_use {
                    return Some(node_id(ancestor));
                }
            }
            _ => {}
        }
        current = parents.get(&node_id(ancestor)).copied();
    }
    None
}

fn is_tokenize(call: &php_parser::ast::ExprStaticCall<'_>) -> bool {
    if !identifier_name(call.call.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("tokenize")) {
        return false;
    }
    call.class
        .as_ref()
        .and_then(resolved_name)
        .is_some_and(|name| name.strip_prefix('\\').unwrap_or(name).eq_ignore_ascii_case("PhpToken"))
}

fn same(slot: Option<&Node<'_>>, node: &Node<'_>) -> bool {
    slot.is_some_and(|slot| node_id(slot) == node_id(node))
}

impl<'t, 'a> Scope<'t, 'a> {
    /// Checks the scope reads its tokens only in the forms it can rewrite and records the rewrites.
    fn plan(&self, parents: &Parents<'t, 'a>, replacements: &mut HashMap<usize, Replacement>) {
        if self.tokenize_calls.is_empty() || self.dynamic {
            return;
        }
        let mut arrays = HashSet::new();
        let mut token_names = HashSet::new();
        let mut sources = HashSet::new();
        for call in &self.tokenize_calls {
            match parents.get(&node_id(call)) {
                Some(Node::ExprAssign(parent)) => {
                    let Some(name) = variable_name(parent.var.as_ref()) else {
                        return;
                    };
                    if !same(parent.expr.as_ref(), call) {
                        return;
                    }
                    arrays.insert(name);
                    if let Some(var) = &parent.var {
                        sources.insert(node_id(var));
                    }
                }
                Some(Node::StmtForeach(parent)) => {
                    let Some(name) = variable_name(parent.var.as_ref()) else {
                        return;
                    };
                    token_names.insert(name);
                    if let Some(var) = &parent.var {
                        sources.insert(node_id(var));
                    }
                }
                _ => return,
            }
        }

        // the reads of an array that yield tokens
        for (variable, name) in &self.variables {
            if !arrays.contains(name) || sources.contains(&node_id(variable)) {
                continue;
            }
            match parents.get(&node_id(variable)) {
                Some(Node::StmtForeach(parent)) => {
                    let Some(name) = variable_name(parent.var.as_ref()) else {
                        return;
                    };
                    if !same(parent.expr.as_ref(), variable) {
                        return;
                    }
                    token_names.insert(name);
                    if let Some(var) = &parent.var {
                        sources.insert(node_id(var));
                    }
                }
                Some(argument @ Node::Argument(_)) => {
                    let Some(call_node @ Node::ExprFunctionCall(call)) = parents.get(&node_id(argument)).copied()
                    else {
                        return;
                    };
                    if call.args.as_ref().map_or(0, |args| args.len()) != 1 {
                        return;
                    }
                    let Some(part) = single_name_part(call.function.as_ref()) else {
                        return;
                    };
                    let function = text(part.value).to_lowercase();
                    if ARRAY_READERS.contains(&function.as_str()) {
                        continue;
                    }
                    let discarded = matches!(parents.get(&node_id(call_node)), Some(Node::StmtExpression(_)));
                    if discarded && POINTER_FUNCTIONS.contains(&function.as_str()) {
                        continue;
                    }
                    if !POINTER_FUNCTIONS.contains(&function.as_str())
                        || !mark_assigned_token(call_node, parents, &mut token_names, &mut sources)
                    {
                        return;
                    }
                }
                Some(fetch_node @ Node::ExprArrayDimFetch(fetch)) => {
                    if !same(fetch.var.as_ref(), variable)
                        || !mark_assigned_token(fetch_node, parents, &mut token_names, &mut sources)
                    {
                        return;
                    }
                }
                _ => return,
            }
        }

        if token_names.iter().any(|name| arrays.contains(name)) {
            return;
        }
        let mut reads = std::vec::Vec::new();
        for (variable, name) in &self.variables {
            if !token_names.contains(name) || sources.contains(&node_id(variable)) {
                continue;
            }
            let Some(read) = token_read(variable, name, parents) else {
                return;
            };
            reads.push(read);
        }
        for (target, code) in reads {
            replacements.insert(target, Replacement::Read(code));
        }
        for call in &self.tokenize_calls {
            replacements.insert(node_id(call), Replacement::Tokenize);
        }
    }
}

/// Records the variable a token read is assigned to.
fn mark_assigned_token(
    read: &Node<'_>,
    parents: &Parents<'_, '_>,
    token_names: &mut HashSet<String>,
    sources: &mut HashSet<usize>,
) -> bool {
    let Some(Node::ExprAssign(assign)) = parents.get(&node_id(read)) else {
        return false;
    };
    if !same(assign.expr.as_ref(), read) {
        return false;
    }
    let Some(name) = variable_name(assign.var.as_ref()) else {
        return false;
    };
    token_names.insert(name);
    if let Some(var) = &assign.var {
        sources.insert(node_id(var));
    }
    true
}

fn variable_name(node: Option<&Node<'_>>) -> Option<String> {
    let Some(Node::ExprVariable(variable)) = node else {
        return None;
    };
    identifier_name(variable.name.as_ref()).map(|name| name.trim_start_matches('$').to_string())
}

/// Matches `$token->id`, `$token->text` and `$token->getTokenName()`, returning the read, by node id, and the
/// code to replace it with.
fn token_read(variable: &Node<'_>, name: &str, parents: &Parents<'_, '_>) -> Option<(usize, String)> {
    let parent = parents.get(&node_id(variable)).copied()?;
    let code = match parent {
        Node::ExprPropertyFetch(fetch) => {
            let property = identifier_name(fetch.prop.as_ref())?;
            if !same(fetch.var.as_ref(), variable) || is_written(parent, parents) {
                return None;
            }
            match property {
                "id" => format!("is_array(${name}) ? ${name}[0] : ${name}"),
                "text" => format!("is_array(${name}) ? ${name}[1] : ${name}"),
                _ => return None,
            }
        }
        Node::ExprMethodCall(call) => {
            let method = identifier_name(call.method.as_ref())?;
            if !method.eq_ignore_ascii_case("getTokenName")
                || call.args.as_ref().is_some_and(|args| !args.is_empty())
                || !same(call.var.as_ref(), variable)
            {
                return None;
            }
            format!("is_array(${name}) ? token_name(${name}[0]) : null")
        }
        _ => return None,
    };
    Some((node_id(parent), code))
}

/// Whether a property fetch is assigned, unset or checked by `isset()`, where a ternary cannot stand.
fn is_written(fetch: &Node<'_>, parents: &Parents<'_, '_>) -> bool {
    match parents.get(&node_id(fetch)) {
        Some(Node::ExprAssign(assign)) => same(assign.var.as_ref(), fetch),
        Some(
            Node::ExprIsset(_)
            | Node::ExprEmpty(_)
            | Node::StmtUnset(_)
            | Node::ExprAssignReference(_)
            | Node::ExprPreInc(_)
            | Node::ExprPostInc(_)
            | Node::ExprPreDec(_)
            | Node::ExprPostDec(_)
            | Node::ExprAssignCoalesce(_)
            | Node::ExprAssignConcat(_)
            | Node::ExprAssignPlus(_),
        ) => true,
        _ => false,
    }
}

fn token_get_all<'a>(arena: &'a Arena, node: &mut Node<'a>) -> Option<Node<'a>> {
    let leading = leading_token(node).and_then(|leading| leading.free_floating);
    let Node::ExprStaticCall(call) = node else {
        return None;
    };
    let name = tokens::with_trivia(arena, tokens::token(arena, TokenId::T_STRING, "token_get_all"), leading);
    let mut parts = Vec::new_in(arena);
    parts.push(
        NamePart {
            string_tkn: Some(name),
            value: name.value,
            ..Default::default()
        }
        .node(arena),
    );
    Some(
        ExprFunctionCall {
            function: Some(
                Name {
                    parts: Some(parts),
                    ..Default::default()
                }
                .node(arena),
            ),
            open_parenthesis_tkn: call.open_parenthesis_tkn,
            args: call.args.take(),
            separator_tkns: call.separator_tkns.take(),
            close_parenthesis_tkn: call.close_parenthesis_tkn,
            ..Default::default()
        }
        .node(arena),
    )
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradePhpToken;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradePhpToken, Version::new(8, 4), source, expected);
    }

    #[test]
    fn foreach_over_tokens() {
        check(
            r"<?php

$tokens = \PhpToken::tokenize($code);

foreach ($tokens as $token) {
   $name = $token->getTokenName();
   $text = $token->text;
}",
            "<?php

$tokens = token_get_all($code);

foreach ($tokens as $token) {
   $name = is_array($token) ? token_name($token[0]) : null;
   $text = is_array($token) ? $token[1] : $token;
}",
        );
    }

    #[test]
    fn current_and_id() {
        check(
            r"<?php

$tokens = \PhpToken::tokenize($code, TOKEN_PARSE);

while ($token = current($tokens)) {
   next($tokens);
   switch ($token->id) {
   }
}",
            "<?php

$tokens = token_get_all($code, TOKEN_PARSE);

while ($token = current($tokens)) {
   next($tokens);
   switch (is_array($token) ? $token[0] : $token) {
   }
}",
        );
    }

    #[test]
    fn skip_token_passed_on() {
        let source = r"<?php

function run($code)
{
    $tokens = \PhpToken::tokenize($code);
    foreach ($tokens as $token) {
        handle($token);
    }
}";
        check(source, source);
    }

    #[test]
    fn skip_other_classes() {
        let source = r"<?php

class Token extends \PhpParser\Internal\TokenPolyfill
{
    public function run()
    {
        return $this->text;
    }
}";
        check(source, source);
    }
}
