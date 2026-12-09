//! Replaces the integer exit codes a console command's execute() returns with the Command constants Symfony 5.1
//! added.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope::Kind;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodeutil::{identifier_name, move_leading_trivia, text};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::snippet::parse_expression;

const COMMAND_CLASS: &str = "Symfony\\Component\\Console\\Command\\Command";

/// Turns `return 0;` in the execute() of a Command subclass into
/// `return \Symfony\Component\Console\Command\Command::SUCCESS;`, 1 into FAILURE and 2 into INVALID.
#[derive(Default)]
pub struct CommandConstantReturnCode {
    class_registry: Option<Arc<Registry>>,
}

impl CommandConstantReturnCode {
    pub fn new() -> Self {
        Self::default()
    }

    /// Proves a class extends Command through project classes.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        CommandConstantReturnCode {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for CommandConstantReturnCode {
    fn name(&self) -> &'static str {
        "command-constant-return-code"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut methods = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::StmtClassMethod(method) = node else {
                    return;
                };
                if scope.kind != Kind::Class
                    || !identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("execute"))
                {
                    return;
                }
                if resolver.is_subtype(&scope.class_name, COMMAND_CLASS) {
                    methods.insert(node_address(node));
                }
            });
        }
        if methods.is_empty() {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if !methods.contains(&node_address(node)) {
                return true;
            }
            if let Node::StmtClassMethod(method) = node
                && let Some(body) = method.stmt.as_mut()
            {
                inspect_mut(body, &mut |inner| match inner {
                    Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => {
                        false
                    }
                    Node::StmtReturn(returned) => {
                        changed |= replace_code(arena, &mut returned.expr);
                        true
                    }
                    _ => true,
                });
            }
            true
        });
        changed
    }
}

fn replace_code<'a>(arena: &'a php_parser::ast::Arena, expr: &mut Option<Node<'a>>) -> bool {
    let Some(number @ Node::ScalarLnumber(literal)) = expr.as_ref() else {
        return false;
    };
    let constant = match text(literal.value) {
        "0" => "SUCCESS",
        "1" => "FAILURE",
        "2" => "INVALID",
        _ => return false,
    };
    let Some(mut fetch) = parse_expression(arena, &format!("\\{COMMAND_CLASS}::{constant}")) else {
        return false;
    };
    move_leading_trivia(arena, number, &mut fetch);
    *expr = Some(fetch);
    true
}

#[cfg(test)]
mod tests {
    use super::CommandConstantReturnCode;
    use rustor_base::testing::assert_rule;

    /// replaces exit codes
    #[test]
    fn replaces_exit_codes() {
        assert_rule(
            &CommandConstantReturnCode::new(),
            "<?php
use Symfony\\Component\\Console\\Command\\Command;
class SomeCommand extends Command
{
    protected function execute($input, $output): int
    {
        if ($input) {
            return 1;
        }
        return 0;
    }
}",
            "<?php
use Symfony\\Component\\Console\\Command\\Command;
class SomeCommand extends Command
{
    protected function execute($input, $output): int
    {
        if ($input) {
            return \\Symfony\\Component\\Console\\Command\\Command::FAILURE;
        }
        return \\Symfony\\Component\\Console\\Command\\Command::SUCCESS;
    }
}",
        );
    }

    /// leaves constants, closures and other classes untouched
    #[test]
    fn leaves_constants_closures_and_other_classes_untouched() {
        assert_rule(
            &CommandConstantReturnCode::new(),
            "<?php
use Symfony\\Component\\Console\\Command\\Command;
class SomeCommand extends Command
{
    protected function execute($input, $output): int
    {
        $callback = function () {
            return 2;
        };
        return Command::SUCCESS;
    }
}
class NotCommand
{
    protected function execute($input, $output): int
    {
        return 0;
    }
}",
            "<?php
use Symfony\\Component\\Console\\Command\\Command;
class SomeCommand extends Command
{
    protected function execute($input, $output): int
    {
        $callback = function () {
            return 2;
        };
        return Command::SUCCESS;
    }
}
class NotCommand
{
    protected function execute($input, $output): int
    {
        return 0;
    }
}",
        );
    }
}
