//! Turns a parameterless function whose body opens with
//! `$args = func_get_args();` into one taking `...$args`. Any other leading
//! assignment target keeps the statement and reads a new `...$args` parameter,
//! when the body does not use that name. A method qualifies only when no
//! subclass can override it.

use std::collections::HashSet;

use php_parser::ast::{Arena, ExprVariable, Identifier, IntoNode, Node, Parameter, Vec};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{self, comment_text, leading_token, set_leading_trivia};
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::variablescope::{count_variable, has_hidden_access};
use rustor_base::rule::internal::{funccall, localcallee};

/// The parameter a func_get_args() read outside a plain variable assignment
/// is replaced with.
const ARGS_NAME: &str = "$args";

/// Replaces a leading `$args = func_get_args();` with a `...$args` param.
#[derive(Default)]
pub struct FuncGetArgsToVariadicParam {
    pub php_version: Option<Version>,
}

impl FuncGetArgsToVariadicParam {
    pub fn new(php_version: Option<Version>) -> Self {
        FuncGetArgsToVariadicParam { php_version }
    }
}

impl Rule for FuncGetArgsToVariadicParam {
    fn name(&self) -> &'static str {
        "func-get-args-to-variadic-param"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(5, 6)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            match node {
                Node::StmtFunction(function) if function.params.as_deref().unwrap_or_default().is_empty() => {
                    changed |= convert(arena, &mut function.params, &mut function.stmts, &HashSet::new());
                }
                Node::ExprClosure(closure) if closure.params.as_deref().unwrap_or_default().is_empty() => {
                    let reserved = closure_use_names(closure.uses.as_deref().unwrap_or_default());
                    changed |= convert(arena, &mut closure.params, &mut closure.stmts, &reserved);
                }
                _ => {}
            }
            true
        });

        nodewalk::inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            let sealed: std::vec::Vec<bool> = class
                .stmts
                .iter()
                .flatten()
                .map(|statement| match statement {
                    Node::StmtClassMethod(method) => localcallee::sealed(class, method),
                    _ => false,
                })
                .collect();
            for (statement, sealed) in class.stmts.iter_mut().flatten().zip(sealed) {
                let Node::StmtClassMethod(method) = statement else {
                    continue;
                };
                if !sealed || !method.params.as_deref().unwrap_or_default().is_empty() {
                    continue;
                }
                let Some(Node::StmtStmtList(body)) = &mut method.stmt else {
                    continue;
                };
                changed |= convert(arena, &mut method.params, &mut body.stmts, &HashSet::new());
            }
            true
        });
        changed
    }
}

/// Moves a leading func_get_args() assignment into a variadic parameter. An
/// assignment to anything but a plain variable stays, reading a new `$args`. Tells whether it converted.
fn convert<'a>(
    arena: &'a Arena,
    params: &mut Option<Vec<'a, Node<'a>>>,
    statements: &mut Option<Vec<'a, Node<'a>>>,
    reserved_names: &HashSet<String>,
) -> bool {
    let Some(statements) = statements.as_mut() else {
        return false;
    };
    let Some(first) = statements.first() else {
        return false;
    };
    let Some(target) = func_get_args_target(first) else {
        return false;
    };

    let Node::ExprVariable(variable) = target else {
        if !args_name_free(statements, reserved_names) {
            return false;
        }
        let Some(Node::StmtExpression(expression)) = statements.first_mut() else {
            return false;
        };
        let Some(Node::ExprAssign(assign)) = &mut expression.expr else {
            return false;
        };
        let trivia = assign
            .expr
            .as_ref()
            .and_then(leading_token)
            .and_then(|leading| leading.free_floating);
        let mut args_variable = variable_named(arena, ARGS_NAME);
        set_leading_trivia(arena, &mut args_variable, trivia);
        assign.expr = Some(args_variable);
        *params = Some(variadic_parameter(arena, variable_named(arena, ARGS_NAME)));
        return true;
    };
    let Some(name) = identifier_name(variable.name.as_ref()) else {
        return false;
    };
    if name == "$this" || reserved_names.contains(name) {
        return false;
    }

    let mut variable = nodewalk::clone(arena, target);
    let mut index = 0;
    nodewalk::remove_statements(arena, statements, &mut |_| {
        index += 1;
        index == 1
    });
    set_leading_trivia(arena, &mut variable, None);
    *params = Some(variadic_parameter(arena, variable));
    true
}

fn variable_named<'a>(arena: &'a Arena, name: &str) -> Node<'a> {
    let token = tokens::token(arena, TokenId::T_VARIABLE, name);
    ExprVariable {
        name: Some(
            Identifier {
                identifier_tkn: Some(token),
                value: token.value,
                ..Default::default()
            }
            .node(arena),
        ),
        ..Default::default()
    }
    .node(arena)
}

fn variadic_parameter<'a>(arena: &'a Arena, variable: Node<'a>) -> Vec<'a, Node<'a>> {
    let mut params = Vec::new_in(arena);
    params.push(
        Parameter {
            variadic_tkn: Some(tokens::token(arena, TokenId::T_ELLIPSIS, "...")),
            var: Some(variable),
            ..Default::default()
        }
        .node(arena),
    );
    params
}

/// Whether a new `$args` parameter clashes with nothing: the body neither
/// names it, nor reaches variables by a runtime name, nor imports it into a
/// closure.
fn args_name_free(statements: &[Node<'_>], reserved_names: &HashSet<String>) -> bool {
    if reserved_names.contains(ARGS_NAME) {
        return false;
    }
    statements
        .iter()
        .all(|statement| count_variable(statement, ARGS_NAME) == 0 && !has_hidden_access(statement))
}

/// The target of a comment-free `<target> = func_get_args();` statement.
fn func_get_args_target<'t, 'a>(statement: &'t Node<'a>) -> Option<&'t Node<'a>> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    if !comment_text(statement).is_empty() {
        return None;
    }
    let Some(Node::ExprAssign(assign)) = &expression.expr else {
        return None;
    };
    funccall::named(assign.expr.as_ref()?, "func_get_args", 0)?;
    assign.var.as_ref()
}

/// The variables a closure imports, which a parameter may not share a name
/// with.
fn closure_use_names(uses: &[Node<'_>]) -> HashSet<String> {
    let mut names = HashSet::new();
    for closure_use in uses {
        nodewalk::inspect(closure_use, &mut |node| {
            if let Node::ExprVariable(variable) = node
                && let Some(name) = identifier_name(variable.name.as_ref())
            {
                names.insert(name.to_string());
            }
            true
        });
    }
    names
}

#[cfg(test)]
mod tests {
    use super::FuncGetArgsToVariadicParam;
    use php_parser::version::Version;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&FuncGetArgsToVariadicParam::default(), source, expected);
    }

    #[test]
    fn skips_before_php_56() {
        let source = "<?php\nfunction run() {\n    $args = func_get_args();\n}";
        assert_rule(
            &FuncGetArgsToVariadicParam::new(Some(Version::new(5, 5))),
            source,
            source,
        );
    }

    #[test]
    fn converts_a_function() {
        check(
            "<?php\nfunction run()\n{\n    $args = \\func_get_args();\n    echo $args[0];\n}",
            "<?php\nfunction run(...$args)\n{\n    echo $args[0];\n}",
        );
    }

    #[test]
    fn converts_a_closure() {
        check(
            "<?php\n$run = function () {\n    $items = func_get_args();\n    return $items;\n};",
            "<?php\n$run = function (...$items) {\n    return $items;\n};",
        );
    }

    #[test]
    fn converts_a_method_of_a_final_class() {
        check(
            "<?php\nfinal class Runner\n{\n    public function run()\n    {\n        $args = func_get_args();\n    }\n}",
            "<?php\nfinal class Runner\n{\n    public function run(...$args)\n    {\n    }\n}",
        );
    }

    #[test]
    fn converts_a_private_method() {
        check(
            "<?php\nclass Runner\n{\n    private function run()\n    {\n        $args = func_get_args();\n        return $args;\n    }\n}",
            "<?php\nclass Runner\n{\n    private function run(...$args)\n    {\n        return $args;\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_method_a_subclass_may_override() {
        let source =
            "<?php\nclass Runner\n{\n    public function run()\n    {\n        $args = func_get_args();\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_assignment_that_is_not_the_first_statement() {
        let source = "<?php\nfunction run()\n{\n    $args = [];\n    $args = func_get_args();\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_function_with_parameters() {
        let source = "<?php\nfunction run($first)\n{\n    $args = func_get_args();\n}";
        check(source, source);
    }

    #[test]
    fn reads_a_new_parameter_into_a_property_target() {
        check(
            "<?php\nfinal class Runner\n{\n    public function run()\n    {\n        $this->args = \\func_get_args();\n    }\n}",
            "<?php\nfinal class Runner\n{\n    public function run(...$args)\n    {\n        $this->args = $args;\n    }\n}",
        );
    }

    #[test]
    fn reads_a_new_parameter_into_an_array_append_in_a_closure() {
        check(
            "<?php\n$run = function () use (&$calls): void {\n    $calls[] = func_get_args();\n};",
            "<?php\n$run = function (...$args) use (&$calls): void {\n    $calls[] = $args;\n};",
        );
    }

    #[test]
    fn keeps_a_property_target_when_the_body_already_uses_args() {
        let source = "<?php\nfunction run()\n{\n    $GLOBALS['calls'] = func_get_args();\n    $args = 1;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_property_target_when_a_closure_imports_args() {
        let source = "<?php\n$run = function () use ($args) {\n    $this->calls = func_get_args();\n};";
        check(source, source);
    }

    #[test]
    fn keeps_a_property_target_when_the_body_reads_variables_by_name() {
        let source =
            "<?php\nfunction run()\n{\n    $GLOBALS['calls'] = func_get_args();\n    return get_defined_vars();\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_closure_importing_the_same_name() {
        let source = "<?php\n$run = function () use ($args) {\n    $args = func_get_args();\n};";
        check(source, source);
    }

    #[test]
    fn keeps_an_assignment_carrying_a_comment() {
        let source = "<?php\nfunction run()\n{\n    // every argument\n    $args = func_get_args();\n}";
        check(source, source);
    }
}
