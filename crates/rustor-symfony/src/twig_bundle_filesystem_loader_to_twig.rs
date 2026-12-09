//! Replaces TwigBundle's FilesystemLoader with Twig's own, passing the paths it was given through addPath() to the
//! constructor - port of Rector's TwigBundleFilesystemLoaderToTwigRector.
//!
//! Rector folds every `->addPath()` statement of the block, on any object. Here only single-argument calls on the
//! loader variable that follow its assignment are folded, up to the next assignment of that variable.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Arena, Argument, ExprArrayItem, ExprAssign, ExprNew, IntoNode, Node, Vec};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, identifier_name};
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token, remove_statements};
use rustor_base::rule::internal::objecttype::{self, Resolver, Scope};
use rustor_base::rule::internal::symfony::{
    is_instance_of_across_assignments, new_short_array, statements, statements_mut,
};
use rustor_base::rule::internal::tokens;

const BUNDLE_LOADER: &str = "Symfony\\Bundle\\TwigBundle\\Loader\\FilesystemLoader";
const TWIG_LOADER: &str = "Twig\\Loader\\FilesystemLoader";

/// What to rewrite in one statement list.
struct Plan {
    /// The index of the loader assignment.
    loader: usize,
    /// The indexes of the folded addPath() statements, in order.
    folded: std::vec::Vec<usize>,
    /// The index of the kept statement taking over the closing tag of a removed last statement.
    closing_tag_to: Option<usize>,
}

/// Turns `$loader = new FilesystemLoader($locator, $parser); $loader->addPath($path);` into
/// `$loader = new \Twig\Loader\FilesystemLoader([$path]);`.
#[derive(Default)]
pub struct TwigBundleFilesystemLoaderToTwig {
    class_registry: Option<Arc<Registry>>,
}

impl TwigBundleFilesystemLoaderToTwig {
    /// Proves FilesystemLoader subclasses declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        TwigBundleFilesystemLoaderToTwig {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for TwigBundleFilesystemLoaderToTwig {
    fn name(&self) -> &'static str {
        "symfony-twig-bundle-filesystem-loader-to-twig"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut plans: HashMap<usize, Plan> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Some(Some(list)) = statements(node) else {
                    return;
                };
                for (index, statement) in list.iter().enumerate() {
                    let Some(variable_name) = loader_assign(statement, &resolver, scope) else {
                        continue;
                    };
                    let folded = add_path_calls(&list[index + 1..], variable_name, index + 1);
                    if let Some(closing_tag_to) = closing_tag_keeper(list, &folded) {
                        plans.insert(
                            node_address(node),
                            Plan {
                                loader: index,
                                folded,
                                closing_tag_to,
                            },
                        );
                    }
                    return;
                }
            });
        }
        if plans.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Some(plan) = plans.get(&node_address(node)) else {
                return true;
            };
            if let Some(Some(list)) = statements_mut(node) {
                apply_plan(arena, list, plan);
                changed = true;
            }
            true
        });
        changed
    }
}

fn apply_plan<'a>(arena: &'a Arena, list: &mut Vec<'a, Node<'a>>, plan: &Plan) {
    if let Some(kept) = plan.closing_tag_to {
        let closing = list
            .last()
            .and_then(|last| match last {
                Node::StmtExpression(removed) => removed.semi_colon_tkn,
                _ => None,
            })
            .map(|token| token.value.unwrap_or_default());
        if let (Some(value), Some(Node::StmtExpression(statement))) = (closing, list.get_mut(kept))
            && let Some(token) = statement.semi_colon_tkn
        {
            statement.semi_colon_tkn = Some(tokens::with_value(
                arena,
                token,
                std::str::from_utf8(value).unwrap_or(";"),
            ));
        }
    }
    let mut paths = std::vec::Vec::new();
    let mut removed = HashSet::new();
    for &index in &plan.folded {
        let Some(statement) = list.get_mut(index) else {
            continue;
        };
        removed.insert(node_address(statement));
        if let Node::StmtExpression(expression) = statement
            && let Some(Node::ExprMethodCall(call)) = expression.expr.as_mut()
            && let Some(Node::Argument(argument)) = call.args.as_mut().and_then(|arguments| arguments.first_mut())
            && let Some(path) = argument.expr.take()
        {
            paths.push(path);
        }
    }
    if let Some(Node::StmtExpression(expression)) = list.get_mut(plan.loader)
        && let Some(Node::ExprAssign(assign)) = expression.expr.as_mut()
        && let Some(Node::ExprNew(new_expr)) = assign.expr.as_mut()
    {
        replace_loader(arena, new_expr, paths);
    }
    remove_statements(arena, list, &mut |candidate| removed.contains(&node_address(candidate)));
}

/// Reads `$variable = new FilesystemLoader(...)`, giving the variable name.
fn loader_assign<'t, 'a>(
    statement: &'t Node<'a>,
    resolver: &Resolver<'t, 'a, '_>,
    scope: &Scope<'t, 'a>,
) -> Option<&'a str> {
    let assign = assignment(statement)?;
    let new_expr = assign.expr.as_ref()?;
    if !matches!(new_expr, Node::ExprNew(_))
        || !is_instance_of_across_assignments(resolver, new_expr, scope, &[BUNDLE_LOADER])
    {
        return None;
    }
    variable_name_of(assign.var.as_ref())
}

fn assignment<'t, 'a>(statement: &'t Node<'a>) -> Option<&'t ExprAssign<'a>> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    match expression.expr.as_ref() {
        Some(Node::ExprAssign(assign)) => Some(assign),
        _ => None,
    }
}

/// Collects the indexes of the `$variable->addPath($path);` statements, stopping at the next assignment of the
/// variable; offset is the index of the first statement given.
fn add_path_calls(statements: &[Node<'_>], variable_name: &str, offset: usize) -> std::vec::Vec<usize> {
    let mut folded = std::vec::Vec::new();
    for (index, statement) in statements.iter().enumerate() {
        if let Some(assign) = assignment(statement)
            && variable_name_of(assign.var.as_ref()) == Some(variable_name)
        {
            break;
        }
        let Node::StmtExpression(expression) = statement else {
            continue;
        };
        let Some(Node::ExprMethodCall(call)) = expression.expr.as_ref() else {
            continue;
        };
        let arguments = call.args.as_deref().unwrap_or_default();
        if arguments.len() != 1 {
            continue;
        }
        if !identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("addPath")) {
            continue;
        }
        if variable_name_of(call.var.as_ref()) != Some(variable_name) {
            continue;
        }
        let Node::Argument(argument) = &arguments[0] else {
            continue;
        };
        if argument.name.is_some() || argument.variadic_tkn.is_some() || argument.expr.is_none() {
            continue;
        }
        folded.push(offset + index);
    }
    folded
}

/// Whether what follows the `;` of a removed last statement - a `?>` closing tag the parser folds into it - can go
/// to the last statement kept: `Some(None)` when there is nothing to hand over, `Some(Some(index))` naming the kept
/// statement, none when that statement cannot take it.
fn closing_tag_keeper(statements: &[Node<'_>], folded: &[usize]) -> Option<Option<usize>> {
    let Some(last_index) = statements.len().checked_sub(1) else {
        return Some(None);
    };
    if !folded.contains(&last_index) {
        return Some(None);
    }
    let Node::StmtExpression(removed) = &statements[last_index] else {
        return Some(None);
    };
    if removed
        .semi_colon_tkn
        .is_none_or(|token| token.value.unwrap_or_default().len() <= 1)
    {
        return Some(None);
    }
    for index in (0..statements.len()).rev() {
        if folded.contains(&index) {
            continue;
        }
        let Node::StmtExpression(kept) = &statements[index] else {
            return None;
        };
        return match kept.semi_colon_tkn {
            Some(token) if token.value == Some(b";".as_slice()) => Some(Some(index)),
            _ => None,
        };
    }
    None
}

fn replace_loader<'a>(arena: &'a Arena, new_expr: &mut ExprNew<'a>, paths: std::vec::Vec<Node<'a>>) {
    let trivia = new_expr
        .class
        .as_ref()
        .and_then(leading_token)
        .and_then(|token| token.free_floating);
    new_expr.class = Some(fully_qualified_name(arena, TWIG_LOADER, trivia));
    if new_expr.open_parenthesis_tkn.is_none() {
        new_expr.open_parenthesis_tkn = Some(tokens::char_token(arena, b'('));
        new_expr.close_parenthesis_tkn = Some(tokens::char_token(arena, b')'));
    }
    let items = paths
        .into_iter()
        .map(|path| {
            ExprArrayItem {
                val: Some(path),
                ..Default::default()
            }
            .node(arena)
        })
        .collect();
    let mut arguments = Vec::new_in(arena);
    arguments.push(
        Argument {
            expr: Some(new_short_array(arena, items)),
            ..Default::default()
        }
        .node(arena),
    );
    new_expr.args = Some(arguments);
    new_expr.separator_tkns = None;
}

fn variable_name_of<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = node else {
        return None;
    };
    identifier_name(variable.name.as_ref())
}

#[cfg(test)]
mod tests {
    use super::TwigBundleFilesystemLoaderToTwig;
    use rustor_base::testing::assert_rule;

    #[test]
    fn folds_the_paths_into_the_twig_loader() {
        assert_rule(
            &TwigBundleFilesystemLoaderToTwig::default(),
            r#"<?php
use Symfony\Bundle\TwigBundle\Loader\FilesystemLoader;
$filesystemLoader = new FilesystemLoader(new TemplateLocator(), new TemplateParser());
$filesystemLoader->addPath(__DIR__ . '/some-directory');
$filesystemLoader->addPath(__DIR__ . '/another-directory');
"#,
            r#"<?php
use Symfony\Bundle\TwigBundle\Loader\FilesystemLoader;
$filesystemLoader = new \Twig\Loader\FilesystemLoader([__DIR__ . '/some-directory', __DIR__ . '/another-directory']);
"#,
        );
    }

    #[test]
    fn keeps_a_namespaced_path_and_a_call_on_another_object() {
        assert_rule(
            &TwigBundleFilesystemLoaderToTwig::default(),
            r#"<?php
use Symfony\Bundle\TwigBundle\Loader\FilesystemLoader;
function load($other)
{
    $loader = new FilesystemLoader($locator, $parser);
    $loader->addPath(__DIR__ . '/one');
    $loader->addPath(__DIR__ . '/two', 'admin');
    $other->addPath(__DIR__ . '/three');
}"#,
            r#"<?php
use Symfony\Bundle\TwigBundle\Loader\FilesystemLoader;
function load($other)
{
    $loader = new \Twig\Loader\FilesystemLoader([__DIR__ . '/one']);
    $loader->addPath(__DIR__ . '/two', 'admin');
    $other->addPath(__DIR__ . '/three');
}"#,
        );
    }

    #[test]
    fn leaves_a_dynamic_class_untouched() {
        assert_rule(
            &TwigBundleFilesystemLoaderToTwig::default(),
            r#"<?php
function run($class)
{
    $classInstance = new $class();
}"#,
            r#"<?php
function run($class)
{
    $classInstance = new $class();
}"#,
        );
    }
}
