//! Replaces call_user_func_array() with the direct variadic call, a port of Rector's
//! CallUserFuncArrayToVariadicRector: `call_user_func_array('name', $items)` becomes `name(...$items)`,
//! `call_user_func_array([$object, 'run'], $items)` becomes `$object->run(...$items)` when the object is known to be
//! of one class, and `call_user_func_array($object->run(...), $items)` becomes `$object->run(...$items)`.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, Argument, ExprMethodCall, IntoNode, Node, Vec as ArenaVec};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{identifier, identifier_name, text};
use rustor_base::rule::internal::nodewalk::{self, leading_token, set_leading_trivia};
use rustor_base::rule::internal::scope;
use rustor_base::rule::internal::{arraycallable, funccall, phpstring, tokens};

/// Replaces call_user_func_array() with a variadic call.
#[derive(Default)]
pub struct CallUserFuncArrayToVariadic {
    pub php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

/// What the callable of a call to replace is.
enum Callable {
    Function(String),
    Method(String),
    FirstClass,
}

struct Plan {
    callable: Callable,
    callable_index: usize,
    values_index: usize,
}

impl CallUserFuncArrayToVariadic {
    pub fn new(php_version: Option<Version>) -> Self {
        CallUserFuncArrayToVariadic {
            php_version,
            class_registry: None,
        }
    }

    /// Resolves object types against the project-wide registry.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        CallUserFuncArrayToVariadic {
            php_version,
            class_registry: Some(class_registry),
        }
    }

    fn plan(&self, root: &Node<'_>, context: &FileContext<'_>) -> HashMap<usize, Plan> {
        let object_types = context.object_types(root, self.class_registry.as_deref());
        let callables = arraycallable::Resolver::new(root, &object_types);
        let mut plans = HashMap::new();
        scope::walk(root, &mut |node, scope| {
            let Node::ExprFunctionCall(call) = node else {
                return;
            };
            if !funccall::single_name_part(call.function.as_ref())
                .is_some_and(|part| text(part.value).eq_ignore_ascii_case("call_user_func_array"))
            {
                return;
            }
            let arguments = call.args.as_deref().unwrap_or_default();
            if is_first_class_callable(arguments) {
                return;
            }
            let (Some(callable_index), Some(values_index)) =
                (argument(arguments, "callback", 0), argument(arguments, "args", 1))
            else {
                return;
            };
            let Some(Node::Argument(callable_argument)) = arguments.get(callable_index) else {
                return;
            };
            let callable = match callable_argument.expr.as_ref() {
                Some(Node::ScalarString(literal)) => {
                    let Some((name, _)) = phpstring::decode(literal.value.unwrap_or_default()) else {
                        return;
                    };
                    let Ok(name) = String::from_utf8(name) else {
                        return;
                    };
                    if name.is_empty() {
                        return;
                    }
                    Callable::Function(name)
                }
                Some(array @ Node::ExprArray(_)) => {
                    let Some((_, method_name)) = callables.method_call(array, scope) else {
                        return;
                    };
                    Callable::Method(method_name)
                }
                Some(Node::ExprMethodCall(method_call))
                    if is_first_class_callable(method_call.args.as_deref().unwrap_or_default()) =>
                {
                    Callable::FirstClass
                }
                _ => return,
            };
            plans.insert(
                address(node),
                Plan {
                    callable,
                    callable_index,
                    values_index,
                },
            );
        });
        plans
    }
}

impl Rule for CallUserFuncArrayToVariadic {
    fn name(&self) -> &'static str {
        "call-user-func-array-to-variadic"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 4)))
        {
            return false;
        }
        let plans = self.plan(root, context);
        if plans.is_empty() {
            return false;
        }
        let arena = context.arena;
        nodewalk::replace(root, &mut |node| {
            let plan = plans.get(&address(node))?;
            let call_trivia = leading_token(node).map(|token| token.free_floating);
            let Node::ExprFunctionCall(call) = node else {
                return None;
            };
            let mut arguments = call.args.take()?;
            let values = take_expression(&mut arguments, plan.values_index)?;
            let callable = take_expression(&mut arguments, plan.callable_index)?;
            let mut replacement = match (&plan.callable, callable) {
                (Callable::Function(name), _) => {
                    let mut function = funccall::new(arena, name, Vec::new());
                    if let Node::ExprFunctionCall(function) = &mut function {
                        function.args = Some(spread(arena, values));
                    }
                    function
                }
                (Callable::Method(method_name), Node::ExprArray(array)) => {
                    let Some(Node::ExprArrayItem(first)) = array.items.as_mut().and_then(|items| items.first_mut())
                    else {
                        return None;
                    };
                    let mut object = first.val.take()?;
                    set_leading_trivia(arena, &mut object, None);
                    ExprMethodCall {
                        var: Some(object),
                        object_operator_tkn: Some(tokens::token(arena, TokenId::T_OBJECT_OPERATOR, "->")),
                        method: Some(identifier(arena, TokenId::T_STRING, method_name)),
                        open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
                        args: Some(spread(arena, values)),
                        close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
                        ..Default::default()
                    }
                    .node(arena)
                }
                (Callable::FirstClass, mut method_call @ Node::ExprMethodCall(_)) => {
                    if let Node::ExprMethodCall(typed) = &mut method_call {
                        typed.args = Some(spread(arena, values));
                        typed.separator_tkns = None;
                    }
                    set_leading_trivia(arena, &mut method_call, None);
                    method_call
                }
                _ => return None,
            };
            if let Some(call_trivia) = call_trivia {
                set_leading_trivia(arena, &mut replacement, call_trivia);
            }
            Some(replacement)
        });
        true
    }
}

/// The index of the argument passed by name, or else at the position, or none when there is none to read.
fn argument(arguments: &[Node<'_>], name: &str, position: usize) -> Option<usize> {
    for (index, each) in arguments.iter().enumerate() {
        let Node::Argument(argument) = each else {
            return None;
        };
        argument.expr.as_ref()?;
        if argument.name.is_some() {
            if identifier_name(argument.name.as_ref()) == Some(name) {
                return Some(index);
            }
            continue;
        }
        if index == position && argument.variadic_tkn.is_none() {
            return Some(index);
        }
    }
    None
}

fn take_expression<'a>(arguments: &mut ArenaVec<'a, Node<'a>>, index: usize) -> Option<Node<'a>> {
    match arguments.get_mut(index) {
        Some(Node::Argument(argument)) => argument.expr.take(),
        _ => None,
    }
}

/// The single `...$values` argument list.
fn spread<'a>(arena: &'a Arena, mut values: Node<'a>) -> ArenaVec<'a, Node<'a>> {
    set_leading_trivia(arena, &mut values, None);
    let mut arguments = ArenaVec::new_in(arena);
    arguments.push(
        Argument {
            variadic_tkn: Some(tokens::token(arena, TokenId::T_ELLIPSIS, "...")),
            expr: Some(values),
            ..Default::default()
        }
        .node(arena),
    );
    arguments
}

fn is_first_class_callable(arguments: &[Node<'_>]) -> bool {
    matches!(arguments, [Node::Argument(argument)] if argument.variadic_tkn.is_some() && argument.expr.is_none())
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&CallUserFuncArrayToVariadic::default(), source, expected);
    }

    #[test]
    fn spreads_into_a_private_method() {
        check(
            "<?php\nclass Runner {\n    public function go($items) {\n        return call_user_func_array([$this, 'run'], $items);\n    }\n    private function run($value) {}\n}",
            "<?php\nclass Runner {\n    public function go($items) {\n        return $this->run(...$items);\n    }\n    private function run($value) {}\n}",
        );
    }

    #[test]
    fn spreads_into_a_first_class_callable() {
        check(
            "<?php\nfinal class Runner {\n    public function go() {\n        \\call_user_func_array($this->run(...), func_get_args());\n    }\n    public function run(...$values) {}\n}",
            "<?php\nfinal class Runner {\n    public function go() {\n        $this->run(...func_get_args());\n    }\n    public function run(...$values) {}\n}",
        );
    }

    #[test]
    fn spreads_into_a_method_whatever_its_signature_as_rector_does() {
        check(
            "<?php\ndeclare(strict_types=1);\nclass Runner {\n    public function go($items) {\n        call_user_func_array([$this, 'run'], $items);\n        call_user_func_array([$this, 'magic'], $items);\n    }\n    protected function run(string &$value) {}\n}",
            "<?php\ndeclare(strict_types=1);\nclass Runner {\n    public function go($items) {\n        $this->run(...$items);\n        $this->magic(...$items);\n    }\n    protected function run(string &$value) {}\n}",
        );
    }

    #[test]
    fn spreads_into_a_function_named_by_a_string() {
        check(
            "<?php\ncall_user_func_array('some_function', $items);",
            "<?php\nsome_function(...$items);",
        );
    }

    #[test]
    fn spreads_into_a_property_assigned_one_class() {
        check(
            "<?php\nfinal class Runner {\n    private $redirector;\n    public function __construct() {\n        $this->redirector = new Redirector();\n    }\n    public function go($items) {\n        call_user_func_array([&$this->redirector, 'redirect'], $items);\n    }\n}",
            "<?php\nfinal class Runner {\n    private $redirector;\n    public function __construct() {\n        $this->redirector = new Redirector();\n    }\n    public function go($items) {\n        $this->redirector->redirect(...$items);\n    }\n}",
        );
    }

    #[test]
    fn keeps_an_object_of_unknown_class_and_a_static_method_context() {
        let source = "<?php\nfinal class Runner {\n    public function go($items, $other) {\n        call_user_func_array([$this->redirector, 'run'], $items);\n        call_user_func_array([$other, 'run'], $items);\n    }\n    public static function run($items) {\n        call_user_func_array([$this, 'run'], $items);\n    }\n}";
        check(source, source);
    }

    #[test]
    fn apply_skips_before_php74() {
        let source = "<?php\nclass Runner {\n    public function go($items) {\n        call_user_func_array([$this, 'run'], $items);\n    }\n    private function run($value) {}\n}";
        assert_rule(
            &CallUserFuncArrayToVariadic::new(Some(Version::new(7, 3))),
            source,
            source,
        );
    }
}
