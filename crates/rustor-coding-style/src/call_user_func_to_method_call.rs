//! Replaces `call_user_func([$object, 'run'], $value)` with the direct call `$object->run($value)`, a port of
//! Rector's CallUserFuncToMethodCallRector: the callable is an array of a variable or property fetch known to hold an
//! object of one class and a method name literal.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{ExprMethodCall, IntoNode, Node, Vec as ArenaVec};
use php_parser::token::TokenId;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{identifier, node_id, text};
use rustor_base::rule::internal::nodewalk::{self, leading_token, set_leading_trivia};
use rustor_base::rule::internal::scope;
use rustor_base::rule::internal::{arraycallable, funccall, tokens};

/// Replaces `call_user_func([$object, 'run'])` with `$object->run()`.
#[derive(Default)]
pub struct CallUserFuncToMethodCall {
    class_registry: Option<Arc<Registry>>,
}

impl CallUserFuncToMethodCall {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves object types against the project-wide registry.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        CallUserFuncToMethodCall {
            class_registry: Some(class_registry),
        }
    }

    /// The calls to replace, by address, each with its method name.
    fn plan(&self, root: &Node<'_>, context: &FileContext<'_>) -> HashMap<usize, String> {
        let object_types = context.object_types(root, self.class_registry.as_deref());
        let callables = arraycallable::Resolver::new(root, &object_types);
        let mut plans = HashMap::new();
        scope::walk(root, &mut |node, scope| {
            let Node::ExprFunctionCall(call) = node else {
                return;
            };
            if !funccall::single_name_part(call.function.as_ref())
                .is_some_and(|part| text(part.value).eq_ignore_ascii_case("call_user_func"))
            {
                return;
            }
            let Some(Node::Argument(callable_argument)) = call.args.as_deref().and_then(<[Node<'_>]>::first) else {
                return;
            };
            if callable_argument.variadic_tkn.is_some() || callable_argument.name.is_some() {
                return;
            }
            let Some((_, method_name)) = callable_argument
                .expr
                .as_ref()
                .and_then(|expr| callables.method_call(expr, scope))
            else {
                return;
            };
            plans.insert(node_id(node), method_name);
        });
        plans
    }
}

impl Rule for CallUserFuncToMethodCall {
    fn name(&self) -> &'static str {
        "call-user-func-to-method-call"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let plans = self.plan(root, context);
        if plans.is_empty() {
            return false;
        }
        let arena = context.arena;
        nodewalk::replace(root, &mut |node| {
            let method_name = plans.get(&node_id(node))?;
            let call_trivia = leading_token(node)?.free_floating;
            let Node::ExprFunctionCall(call) = node else {
                return None;
            };
            let mut arguments = call.args.take()?;
            let mut callable_argument = arguments.remove(0);
            let callable_trivia = leading_token(&callable_argument).map(|token| token.free_floating);
            let Node::Argument(callable) = &mut callable_argument else {
                return None;
            };
            let Some(Node::ExprArray(array)) = callable.expr.as_mut() else {
                return None;
            };
            let Some(Node::ExprArrayItem(first)) = array.items.as_mut().and_then(|items| items.first_mut()) else {
                return None;
            };
            let mut object = first.val.take()?;

            let mut separators = None;
            if let Some(first_remaining) = arguments.first_mut() {
                let mut kept = ArenaVec::new_in(arena);
                kept.extend(call.separator_tkns.iter().flatten().skip(1).copied());
                separators = Some(kept);
                // the first kept argument takes the layout of the dropped callable
                if leading_token(first_remaining).is_some()
                    && let Some(callable_trivia) = callable_trivia
                {
                    set_leading_trivia(arena, first_remaining, callable_trivia);
                }
            }
            set_leading_trivia(arena, &mut object, call_trivia);

            Some(
                ExprMethodCall {
                    var: Some(object),
                    object_operator_tkn: Some(tokens::token(arena, TokenId::T_OBJECT_OPERATOR, "->")),
                    method: Some(identifier(arena, TokenId::T_STRING, method_name)),
                    open_parenthesis_tkn: call.open_parenthesis_tkn,
                    args: (!arguments.is_empty()).then_some(arguments),
                    separator_tkns: separators,
                    close_parenthesis_tkn: call.close_parenthesis_tkn,
                    ..Default::default()
                }
                .node(arena),
            )
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&CallUserFuncToMethodCall::new(), source, expected);
    }

    #[test]
    fn calls_a_private_method_directly() {
        check(
            "<?php\nclass Runner {\n    public function go($value) {\n        return call_user_func([$this, 'run'], $value, 2);\n    }\n    private function run($value, $times) {}\n}",
            "<?php\nclass Runner {\n    public function go($value) {\n        return $this->run($value, 2);\n    }\n    private function run($value, $times) {}\n}",
        );
    }

    #[test]
    fn calls_a_method_of_a_final_class_without_arguments() {
        check(
            "<?php\nfinal class Runner {\n    public function go() {\n        \\call_user_func(array($this, \"run\"));\n    }\n    public function run() {}\n}",
            "<?php\nfinal class Runner {\n    public function go() {\n        $this->run();\n    }\n    public function run() {}\n}",
        );
    }

    #[test]
    fn calls_a_scalar_typed_method_in_a_non_strict_file() {
        check(
            "<?php\nclass Runner {\n    public function go() {\n        call_user_func([$this, 'run'], '5');\n    }\n    final public function run(int $value) {}\n}",
            "<?php\nclass Runner {\n    public function go() {\n        $this->run('5');\n    }\n    final public function run(int $value) {}\n}",
        );
    }

    #[test]
    fn calls_a_method_whatever_its_signature_as_rector_does() {
        check(
            "<?php\ndeclare(strict_types=1);\nclass Runner {\n    public function go($value) {\n        call_user_func([$this, 'run'], $value);\n        call_user_func([$this, 'magic']);\n    }\n    public function run(int &$value) {}\n}",
            "<?php\ndeclare(strict_types=1);\nclass Runner {\n    public function go($value) {\n        $this->run($value);\n        $this->magic();\n    }\n    public function run(int &$value) {}\n}",
        );
    }

    #[test]
    fn calls_a_method_on_a_property_assigned_one_class() {
        check(
            "<?php\nfinal class Runner {\n    private $handler;\n    public function __construct(Handler $handler) {\n        $this->handler = $handler;\n    }\n    public function go() {\n        call_user_func([$this->handler, 'run'], 1);\n    }\n}",
            "<?php\nfinal class Runner {\n    private $handler;\n    public function __construct(Handler $handler) {\n        $this->handler = $handler;\n    }\n    public function go() {\n        $this->handler->run(1);\n    }\n}",
        );
    }

    #[test]
    fn calls_a_method_inside_a_closure() {
        check(
            "<?php\nfinal class Runner {\n    public function closure() {\n        return function () { return call_user_func([$this, 'run']); };\n    }\n}",
            "<?php\nfinal class Runner {\n    public function closure() {\n        return function () { return $this->run(); };\n    }\n}",
        );
    }

    #[test]
    fn keeps_an_object_of_unknown_class() {
        let source = "<?php\nfinal class Runner {\n    public function go($other) {\n        call_user_func([$other, 'run']);\n        call_user_func([$this->other, 'run']);\n        call_user_func(['Runner', 'run']);\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_invalid_method_name() {
        let source = "<?php\nfinal class Runner {\n    public function go($items) {\n        call_user_func([$this, 'parent::run'], $items);\n        call_user_func([$this, 'some method'], $items);\n        call_user_func([$this, 'some-method'], $items);\n        call_user_func([$this, ''], $items);\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_static_method_context() {
        let source = "<?php\nfinal class Runner {\n    public static function go() {\n        call_user_func([$this, 'run']);\n    }\n}";
        check(source, source);
    }
}
