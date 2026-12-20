//! Moves the root name of a TreeBuilder from `->root('name')` to its constructor - port of Rector's
//! RootNodeTreeBuilderRector.
//!
//! Rector swaps the arguments with the first `->root()` call on any TreeBuilder in the block; here the call must be
//! on the variable the TreeBuilder was assigned to, and a `new TreeBuilder(...)` already passing a name is left alone.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Arena, ExprMethodCall, ExprNew, Node, Vec};
use php_parser::token::Token;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::scope::{self, Scope};
use rustor_base::rule::internal::symfony::{is_instance_of_across_assignments, rename, statements};
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::types::Types;

const TREE_BUILDER: &str = "Symfony\\Component\\Config\\Definition\\Builder\\TreeBuilder";

/// Turns `new TreeBuilder(); $treeBuilder->root('name')` into `new TreeBuilder('name');
/// $treeBuilder->getRootNode()`.
#[derive(Default)]
pub struct RootNodeTreeBuilder {
    class_registry: Option<Arc<Registry>>,
}

impl RootNodeTreeBuilder {
    /// Proves TreeBuilder subclasses declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        RootNodeTreeBuilder {
            class_registry: Some(class_registry),
        }
    }
}

type Arguments<'a> = (Option<Vec<'a, Node<'a>>>, Option<Vec<'a, &'a Token<'a>>>);

impl Rule for RootNodeTreeBuilder {
    fn name(&self) -> &'static str {
        "symfony-root-node-tree-builder"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        // the address of each root() call, with the address of the new expression taking its arguments
        let mut moves: HashMap<usize, usize> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = context.object_types(tree, self.class_registry.as_deref());
            let mut filled: HashSet<usize> = HashSet::new();
            scope::walk(tree, &mut |node, scope| {
                let Some(statements) = statements(node) else {
                    return;
                };
                let mut scope = scope.clone();
                if matches!(node, Node::StmtFunction(_) | Node::ExprClosure(_)) {
                    scope.function = Some(node);
                }
                for statement in statements.iter().flatten() {
                    let Some((new_expr, variable_name)) = tree_builder_assign(statement, &resolver, &scope, &filled)
                    else {
                        continue;
                    };
                    let Some(call) = root_call(node, variable_name, &moves) else {
                        return;
                    };
                    let Some(var) = call.var.as_ref() else {
                        return;
                    };
                    if !is_instance_of_across_assignments(&resolver, var, &scope, &[TREE_BUILDER]) {
                        return;
                    }
                    let first = call.args.iter().flatten().next();
                    if !matches!(first, Some(Node::Argument(argument)) if matches!(argument.expr, Some(Node::ScalarString(_))))
                    {
                        return;
                    }
                    filled.insert(new_expr);
                    moves.insert(call_address(call), new_expr);
                    return;
                }
            });
        }
        if moves.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut taken: HashMap<usize, Arguments<'a>> = HashMap::new();
        inspect_mut(root, &mut |node| {
            if let Node::ExprMethodCall(call) = node
                && let Some(new_expr) = moves.get(&call_address(call))
            {
                taken.insert(*new_expr, (call.args.take(), call.separator_tkns.take()));
                if let Some(method) = call.method.as_mut() {
                    rename(arena, method, "getRootNode");
                }
            }
            true
        });
        inspect_mut(root, &mut |node| {
            let address = node_address(node);
            if let Node::ExprNew(new_expr) = node
                && let Some((arguments, separators)) = taken.remove(&address)
            {
                move_arguments(arena, new_expr, arguments, separators);
            }
            true
        });
        true
    }
}

fn call_address(call: &ExprMethodCall<'_>) -> usize {
    std::ptr::from_ref(&call.attributes) as usize
}

/// Reads `$variable = new TreeBuilder()`, giving the address of the new expression and the variable name.
fn tree_builder_assign<'t, 'a>(
    statement: &'t Node<'a>,
    resolver: &Types<'_>,
    scope: &Scope<'t, 'a>,
    filled: &HashSet<usize>,
) -> Option<(usize, &'a str)> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = expression.expr.as_ref() else {
        return None;
    };
    let new_node = assign.expr.as_ref()?;
    let Node::ExprNew(new_expr) = new_node else {
        return None;
    };
    let address = node_address(new_node);
    if !new_expr.args.as_ref().is_none_or(|arguments| arguments.is_empty())
        || filled.contains(&address)
        || !is_instance_of_across_assignments(resolver, new_node, scope, &[TREE_BUILDER])
    {
        return None;
    }
    Some((address, variable_name_of(assign.var.as_ref())?))
}

/// Finds the first `$variable->root('name')` call under node, outside nested functions and classes. A call whose
/// arguments were already moved has none left.
fn root_call<'t, 'a>(
    node: &'t Node<'a>,
    variable_name: &str,
    moves: &HashMap<usize, usize>,
) -> Option<&'t ExprMethodCall<'a>> {
    let mut found = None;
    let root_address = node_address(node);
    inspect(node, &mut |child| {
        if found.is_some() {
            return false;
        }
        if node_address(child) == root_address {
            return true;
        }
        match child {
            Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => false,
            Node::ExprMethodCall(call) => {
                if is_root_call(call, variable_name) && !moves.contains_key(&call_address(call)) {
                    found = Some(&**call);
                    return false;
                }
                true
            }
            _ => true,
        }
    });
    found
}

fn is_root_call(call: &ExprMethodCall<'_>, variable_name: &str) -> bool {
    let Some(arguments) = call.args.as_ref().filter(|arguments| !arguments.is_empty()) else {
        return false;
    };
    if !identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("root")) {
        return false;
    }
    if variable_name_of(call.var.as_ref()) != Some(variable_name) {
        return false;
    }
    arguments.iter().all(|argument| {
        matches!(argument, Node::Argument(argument) if argument.name.is_none() && argument.variadic_tkn.is_none())
    })
}

fn move_arguments<'a>(
    arena: &'a Arena,
    new_expr: &mut ExprNew<'a>,
    arguments: Option<Vec<'a, Node<'a>>>,
    separators: Option<Vec<'a, &'a Token<'a>>>,
) {
    if new_expr.open_parenthesis_tkn.is_none() {
        new_expr.open_parenthesis_tkn = Some(tokens::char_token(arena, b'('));
        new_expr.close_parenthesis_tkn = Some(tokens::char_token(arena, b')'));
    }
    new_expr.args = arguments;
    new_expr.separator_tkns = separators;
}

fn variable_name_of<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = node else {
        return None;
    };
    identifier_name(variable.name.as_ref())
}

#[cfg(test)]
mod tests {
    use super::RootNodeTreeBuilder;
    use rustor_base::testing::assert_rule;

    #[test]
    fn moves_the_root_name_to_the_constructor() {
        assert_rule(
            &RootNodeTreeBuilder::default(),
            r#"<?php
use Symfony\Component\Config\Definition\Builder\TreeBuilder;
class SomeConfiguration
{
    public function configure()
    {
        $treeBuilder = new TreeBuilder();
        $rootNode = $treeBuilder->root('acme_root');
        $rootNode->someCall();

        $treeBuilder = new TreeBuilder('already_root');
        $rootNode = $treeBuilder->root();
    }
}"#,
            r#"<?php
use Symfony\Component\Config\Definition\Builder\TreeBuilder;
class SomeConfiguration
{
    public function configure()
    {
        $treeBuilder = new TreeBuilder('acme_root');
        $rootNode = $treeBuilder->getRootNode();
        $rootNode->someCall();

        $treeBuilder = new TreeBuilder('already_root');
        $rootNode = $treeBuilder->root();
    }
}"#,
        );
    }

    #[test]
    fn moves_every_argument() {
        assert_rule(
            &RootNodeTreeBuilder::default(),
            r#"<?php
use Symfony\Component\Config\Definition\Builder\TreeBuilder;
function configure()
{
    $treeBuilder = new TreeBuilder;
    $treeBuilder->root('override', 'array', new \stdClass());
}"#,
            r#"<?php
use Symfony\Component\Config\Definition\Builder\TreeBuilder;
function configure()
{
    $treeBuilder = new TreeBuilder('override', 'array', new \stdClass());
    $treeBuilder->getRootNode();
}"#,
        );
    }

    #[test]
    fn leaves_a_dynamic_root_name_untouched() {
        assert_rule(
            &RootNodeTreeBuilder::default(),
            r#"<?php
use Symfony\Component\Config\Definition\Builder\TreeBuilder;
function configure($name)
{
    $treeBuilder = new TreeBuilder();
    $treeBuilder->root($name);
}"#,
            r#"<?php
use Symfony\Component\Config\Definition\Builder\TreeBuilder;
function configure($name)
{
    $treeBuilder = new TreeBuilder();
    $treeBuilder->root($name);
}"#,
        );
    }

    #[test]
    fn leaves_root_on_another_variable_untouched() {
        assert_rule(
            &RootNodeTreeBuilder::default(),
            r#"<?php
use Symfony\Component\Config\Definition\Builder\TreeBuilder;
function configure($other)
{
    $treeBuilder = new TreeBuilder();
    $other->root('acme_root');
}"#,
            r#"<?php
use Symfony\Component\Config\Definition\Builder\TreeBuilder;
function configure($other)
{
    $treeBuilder = new TreeBuilder();
    $other->root('acme_root');
}"#,
        );
    }
}
