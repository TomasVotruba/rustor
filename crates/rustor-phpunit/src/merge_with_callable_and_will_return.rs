//! Merges a mock's `->with($this->callback(function ($arg) { ...; return
//! true; }))->willReturn($value)` into the single
//! `->willReturnCallback(function ($arg) use ($value): T { ...; return $value; })`.
//!
//! willReturn() evaluates its value once, the callback on every call, so the
//! value must be one that reads the same each time: a literal, a constant, a
//! variable captured by value, or an array of those. The callback must end in
//! its only `return true;`, with() must take the callback alone, and the
//! closure return type is set only when the value's type is provable.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{
    Arena, Argument, ExprClosure, ExprClosureUse, ExprMethodCall, ExprVariable, IntoNode, Node, Vec,
};
use php_parser::token::TokenId;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::positional_arguments;
use rustor_base::rule::internal::classscope;
use rustor_base::rule::internal::funccall::is_constant;
use rustor_base::rule::internal::nodeutil::{identifier, identifier_name};
use rustor_base::rule::internal::nodewalk::{inspect, leading_token, replace, set_leading_trivia};
use rustor_base::rule::internal::phpunit::{TestClasses, array_items, rename_call, reprint_arguments};
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::variablescope::{count_variable, has_hidden_access};

/// Merges with(callback) and willReturn() into willReturnCallback().
#[derive(Default)]
pub struct MergeWithCallableAndWillReturn {
    class_registry: Option<Arc<Registry>>,
}

impl MergeWithCallableAndWillReturn {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

/// What a merge adds to the callback closure.
struct Merge {
    uses: std::vec::Vec<String>,
    return_type: String,
}

impl Rule for MergeWithCallableAndWillReturn {
    fn name(&self) -> &'static str {
        "merge-with-callable-and-will-return"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["willreturn"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let merges = plan(root, &test_classes);
        if merges.is_empty() {
            return false;
        }
        let arena = context.arena;
        replace(root, &mut |node| {
            let Node::ExprMethodCall(will_return) = node else {
                return None;
            };
            let merge = merges.get(&key(will_return))?;
            apply_merge(arena, will_return, merge)
        });
        true
    }
}

fn key(call: &ExprMethodCall<'_>) -> usize {
    call as *const _ as usize
}

/// The merges of the file, known by the willReturn() call's address.
fn plan(root: &Node<'_>, test_classes: &TestClasses) -> HashMap<usize, Merge> {
    let mut merges = HashMap::new();
    classscope::walk(root, &mut |node, scope| {
        let Node::StmtClassMethod(method) = node else {
            return true;
        };
        if !test_classes.in_test_case(scope) {
            return true;
        }
        if let Some(Node::StmtStmtList(body)) = &method.stmt {
            visit_function(body.stmts.as_deref().unwrap_or_default(), test_classes, &mut merges);
        }
        false
    });
    merges
}

/// Plans the merges in one function body; a nested closure is a body of its
/// own, as its variables are its own.
fn visit_function(body: &[Node<'_>], test_classes: &TestClasses, merges: &mut HashMap<usize, Merge>) {
    for statement in body {
        inspect(statement, &mut |node| match node {
            Node::ExprClosure(closure) => {
                visit_function(closure.stmts.as_deref().unwrap_or_default(), test_classes, merges);
                false
            }
            Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => false,
            Node::ExprMethodCall(call) => {
                if let Some(merge) = merge(call, body, test_classes) {
                    merges.insert(key(call), merge);
                }
                true
            }
            _ => true,
        });
    }
}

/// The closure of a `with($this->callback(closure))->willReturn(value)` chain
/// and the value.
fn chain<'t, 'a>(will_return: &'t ExprMethodCall<'a>) -> Option<(&'t ExprClosure<'a>, &'t Node<'a>)> {
    if identifier_name(will_return.method.as_ref()) != Some("willReturn") {
        return None;
    }
    let [returned] = positional_arguments(will_return.args.as_deref().unwrap_or_default())?[..] else {
        return None;
    };
    let Some(Node::ExprMethodCall(with)) = &will_return.var else {
        return None;
    };
    if identifier_name(with.method.as_ref()) != Some("with") {
        return None;
    }
    let [callback] = positional_arguments(with.args.as_deref().unwrap_or_default())?[..] else {
        return None;
    };
    let Some(Node::ExprMethodCall(callback_call)) = &callback.expr else {
        return None;
    };
    let [closure] = positional_arguments(callback_call.args.as_deref().unwrap_or_default())?[..] else {
        return None;
    };
    let Some(Node::ExprClosure(closure)) = &closure.expr else {
        return None;
    };
    Some((closure, returned.expr.as_ref()?))
}

fn callback_of<'t, 'a>(will_return: &'t ExprMethodCall<'a>) -> Option<&'t Node<'a>> {
    let Some(Node::ExprMethodCall(with)) = &will_return.var else {
        return None;
    };
    match with.args.as_deref()? {
        [Node::Argument(argument)] => argument.expr.as_ref(),
        _ => None,
    }
}

fn merge(will_return: &ExprMethodCall<'_>, body: &[Node<'_>], test_classes: &TestClasses) -> Option<Merge> {
    let (closure, returned) = chain(will_return)?;
    if test_classes.call_name(callback_of(will_return)?, true) != Some("callback") {
        return None;
    }
    let Some(Node::StmtReturn(last_return)) = closure.stmts.as_deref().unwrap_or_default().last() else {
        return None;
    };
    if !last_return.expr.as_ref().is_some_and(|expr| is_constant(expr, "true")) || count_returns(closure) != 1 {
        return None;
    }

    let variables = value_variables(returned)?;
    let closure_body = closure.stmts.as_deref().unwrap_or_default();
    let mut existing_uses: HashMap<&str, bool> = HashMap::new();
    for closure_use in closure.uses.iter().flatten() {
        if let Node::ExprClosureUse(closure_use) = closure_use
            && let Some(name) = variable_name(closure_use.var.as_ref())
        {
            existing_uses.insert(name, closure_use.ampersand_tkn.is_none());
        }
    }
    for name in &variables {
        // a parameter or local of the closure by that name would shadow the value
        let mentions: usize = closure_body
            .iter()
            .map(|statement| count_variable(statement, name))
            .sum();
        if is_param(closure, name) || mentions > 0 {
            return None;
        }
        if existing_uses.get(name.as_str()) == Some(&false) {
            return None;
        }
    }
    let return_type = value_type(returned, body)?;
    let uses = variables
        .into_iter()
        .filter(|name| !existing_uses.contains_key(name.as_str()))
        .collect();
    Some(Merge { uses, return_type })
}

/// Rewrites the planned willReturn() call into its with() call, now named
/// willReturnCallback() and taking the closure.
fn apply_merge<'a>(arena: &'a Arena, will_return: &mut ExprMethodCall<'a>, merge: &Merge) -> Option<Node<'a>> {
    let Some(Node::Argument(returned_argument)) = will_return.args.as_mut()?.first_mut() else {
        return None;
    };
    let mut returned = returned_argument.expr.take()?;
    let mut with = will_return.var.take()?;
    let Node::ExprMethodCall(with_call) = &mut with else {
        return None;
    };
    let Some(Node::Argument(callback_argument)) = with_call.args.as_mut()?.first_mut() else {
        return None;
    };
    let Some(Node::ExprMethodCall(callback)) = &mut callback_argument.expr else {
        return None;
    };
    let Some(Node::Argument(closure_argument)) = callback.args.as_mut()?.first_mut() else {
        return None;
    };
    let mut closure = closure_argument.expr.take()?;
    let Node::ExprClosure(closure_node) = &mut closure else {
        return None;
    };

    for name in &merge.uses {
        add_use(arena, closure_node, name);
    }
    set_leading_trivia(arena, &mut returned, tokens::whitespace(arena, " "));
    if let Some(Node::StmtReturn(last_return)) = closure_node.stmts.as_mut().and_then(|stmts| stmts.last_mut()) {
        last_return.expr = Some(returned);
    }
    set_return_type(arena, closure_node, &merge.return_type);

    rename_call(arena, &mut with, "willReturnCallback");
    let Node::ExprMethodCall(with_call) = &mut with else {
        return None;
    };
    let mut arguments = Vec::new_in(arena);
    arguments.push(
        Argument {
            expr: Some(closure),
            ..Default::default()
        }
        .node(arena),
    );
    with_call.separator_tkns = Some(reprint_arguments(
        arena,
        &mut arguments,
        &mut with_call.close_parenthesis_tkn,
    ));
    with_call.args = Some(arguments);
    Some(with)
}

/// Counts the closure's own return statements.
fn count_returns(closure: &ExprClosure<'_>) -> usize {
    let mut count = 0;
    for statement in closure.stmts.iter().flatten() {
        inspect(statement, &mut |node| match node {
            Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => false,
            Node::StmtReturn(_) => {
                count += 1;
                true
            }
            _ => true,
        });
    }
    count
}

/// The variables of a value that reads the same on every evaluation, or none
/// for any other expression.
fn value_variables(expr: &Node<'_>) -> Option<std::vec::Vec<String>> {
    fn visit(node: &Node<'_>, names: &mut std::vec::Vec<String>) -> bool {
        match node {
            Node::ScalarString(_) | Node::ScalarLnumber(_) | Node::ScalarDnumber(_) | Node::ExprConstFetch(_) => true,
            Node::ExprClassConstFetch(fetch) => {
                identifier_name(fetch.r#const.as_ref()).is_some()
                    && matches!(
                        fetch.class,
                        Some(Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_) | Node::Identifier(_))
                    )
            }
            Node::ExprUnaryMinus(minus) => minus.expr.as_ref().is_some_and(|expr| visit(expr, names)),
            Node::ExprVariable(_) => {
                let Some(name) = variable_name(Some(node)) else {
                    return false;
                };
                if name == "$this" {
                    return false;
                }
                if !names.iter().any(|seen| seen == name) {
                    names.push(name.to_string());
                }
                true
            }
            Node::ExprArray(array) => array_items(array).iter().all(|item| {
                let Node::ExprArrayItem(item) = item else {
                    return false;
                };
                if item.ellipsis_tkn.is_some() || item.ampersand_tkn.is_some() {
                    return false;
                }
                let Some(value) = &item.val else {
                    return false;
                };
                item.key.as_ref().is_none_or(|key| visit(key, names)) && visit(value, names)
            }),
            _ => false,
        }
    }
    let mut names = std::vec::Vec::new();
    visit(expr, &mut names).then_some(names)
}

/// The native type name a value provably has: its literal type, or the
/// literal type of a variable its function body assigns once, by a top-level
/// statement, and reads only here.
fn value_type(expr: &Node<'_>, body: &[Node<'_>]) -> Option<String> {
    match expr {
        Node::ScalarString(_) => Some("string".to_string()),
        Node::ScalarLnumber(_) => Some("int".to_string()),
        Node::ScalarDnumber(_) => Some("float".to_string()),
        Node::ExprArray(_) => Some("array".to_string()),
        Node::ExprConstFetch(_) if is_constant(expr, "true") || is_constant(expr, "false") => Some("bool".to_string()),
        Node::ExprUnaryMinus(minus) => {
            let kind = value_type(minus.expr.as_ref()?, body)?;
            matches!(kind.as_str(), "int" | "float").then_some(kind)
        }
        Node::ExprVariable(_) => assigned_literal_type(expr, body),
        _ => None,
    }
}

fn assigned_literal_type(variable: &Node<'_>, body: &[Node<'_>]) -> Option<String> {
    let name = variable_name(Some(variable))?;
    let Node::ExprVariable(variable) = variable else {
        return None;
    };
    let mentions: usize = body.iter().map(|statement| count_variable(statement, name)).sum();
    if body.iter().any(has_hidden_access) || mentions != 2 {
        return None;
    }
    for statement in body {
        let Node::StmtExpression(expression) = statement else {
            continue;
        };
        let Some(Node::ExprAssign(assign)) = &expression.expr else {
            continue;
        };
        if variable_name(assign.var.as_ref()) != Some(name) {
            continue;
        }
        if matches!(assign.expr, Some(Node::ExprVariable(_))) {
            return None;
        }
        let (Some(variable_position), Some(assign_position)) = (variable.position, assign.position) else {
            return None;
        };
        if assign_position.end_pos > variable_position.start_pos {
            return None;
        }
        return value_type(assign.expr.as_ref()?, body);
    }
    None
}

fn is_param(closure: &ExprClosure<'_>, name: &str) -> bool {
    closure.params.iter().flatten().any(|parameter| {
        matches!(parameter, Node::Parameter(parameter) if variable_name(parameter.var.as_ref()) == Some(name))
    })
}

/// Appends `$name` to the closure's use list, opening one when missing.
fn add_use<'a>(arena: &'a Arena, closure: &mut ExprClosure<'a>, name: &str) {
    let mut variable = ExprVariable {
        name: Some(identifier(arena, TokenId::T_VARIABLE, name)),
        ..Default::default()
    }
    .node(arena);
    if closure.uses.as_ref().is_none_or(|uses| uses.is_empty()) {
        let space = tokens::whitespace(arena, " ");
        closure.use_tkn = Some(tokens::with_trivia(
            arena,
            tokens::token(arena, TokenId::T_USE, "use"),
            space,
        ));
        closure.use_open_parenthesis_tkn = Some(tokens::with_trivia(arena, tokens::char_token(arena, b'('), space));
        closure.use_close_parenthesis_tkn = Some(tokens::char_token(arena, b')'));
        let mut uses = Vec::new_in(arena);
        uses.push(closure_use(arena, variable));
        closure.uses = Some(uses);
        return;
    }
    set_leading_trivia(arena, &mut variable, tokens::whitespace(arena, " "));
    closure
        .use_separator_tkns
        .get_or_insert_with(|| Vec::new_in(arena))
        .push(tokens::char_token(arena, b','));
    if let Some(uses) = closure.uses.as_mut() {
        uses.push(closure_use(arena, variable));
    }
}

fn closure_use<'a>(arena: &'a Arena, variable: Node<'a>) -> Node<'a> {
    ExprClosureUse {
        var: Some(variable),
        ..Default::default()
    }
    .node(arena)
}

/// Declares the closure's return type, replacing any it had.
fn set_return_type<'a>(arena: &'a Arena, closure: &mut ExprClosure<'a>, type_name: &str) {
    let mut leading = tokens::whitespace(arena, " ");
    match &closure.return_type {
        Some(return_type) => {
            if let Some(leading_token) = leading_token(return_type) {
                leading = leading_token.free_floating;
            }
        }
        None => closure.colon_tkn = Some(tokens::char_token(arena, b':')),
    }
    let mut return_type = identifier(arena, TokenId::T_STRING, type_name);
    set_leading_trivia(arena, &mut return_type, leading);
    closure.return_type = Some(return_type);
}

fn variable_name<'a>(expr: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = expr else {
        return None;
    };
    identifier_name(variable.name.as_ref()).filter(|name| name.starts_with('$'))
}

#[cfg(test)]
mod tests {
    use super::MergeWithCallableAndWillReturn;
    use rustor_base::testing::assert_rule;

    const TEST_CASE_TEMPLATE: &str = "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test()\n    {\n        BODY\n    }\n}\n";

    fn assert_body(body: &str, expected: &str) {
        assert_rule(
            &MergeWithCallableAndWillReturn::default(),
            &TEST_CASE_TEMPLATE.replacen("BODY", body, 1),
            &TEST_CASE_TEMPLATE.replacen("BODY", expected, 1),
        );
    }

    #[test]
    fn merges_with_callback_and_willreturn_into_willreturncallback() {
        assert_body(
            "$this->createMock('SomeClass')\n            ->method('someMethod')\n            ->with($this->callback(function ($arg): bool {\n                return true;\n            }))\n            ->willReturn('someValue');",
            "$this->createMock('SomeClass')\n            ->method('someMethod')\n            ->willReturnCallback(function ($arg): string {\n                return 'someValue';\n            });",
        );
    }

    #[test]
    fn captures_the_returned_variable_and_types_it_from_its_literal() {
        assert_body(
            "$value = 1000;\n        $mock->with($this->callback(function ($arg) {\n            return true;\n        }))->willReturn($value);",
            "$value = 1000;\n        $mock->willReturnCallback(function ($arg) use ($value): int {\n            return $value;\n        });",
        );
    }

    #[test]
    fn returns_an_array_of_captured_variables() {
        assert_body(
            "$mock->with($this->callback(function ($arg) use ($other) {\n            return true;\n        }))->willReturn([$items, []]);",
            "$mock->willReturnCallback(function ($arg) use ($other, $items): array {\n            return [$items, []];\n        });",
        );
    }

    #[test]
    fn keeps_a_callback_not_ending_in_return_true() {
        assert_body(
            "$mock->with($this->callback(function ($arg) {\n            return $arg === 100;\n        }))->willReturn('someValue');",
            "$mock->with($this->callback(function ($arg) {\n            return $arg === 100;\n        }))->willReturn('someValue');",
        );
    }

    #[test]
    fn keeps_a_callback_with_an_earlier_return() {
        assert_body(
            "$mock->with($this->callback(function ($arg) {\n            if ($arg === null) {\n                return false;\n            }\n            return true;\n        }))->willReturn('someValue');",
            "$mock->with($this->callback(function ($arg) {\n            if ($arg === null) {\n                return false;\n            }\n            return true;\n        }))->willReturn('someValue');",
        );
    }

    #[test]
    fn keeps_a_value_evaluated_on_each_call() {
        assert_body(
            "$mock->with($this->callback(function ($arg) {\n            return true;\n        }))->willReturn(new Foo());",
            "$mock->with($this->callback(function ($arg) {\n            return true;\n        }))->willReturn(new Foo());",
        );
    }

    #[test]
    fn keeps_a_variable_of_unknown_type() {
        assert_body(
            "$mock->with($this->callback(function ($arg) {\n            return true;\n        }))->willReturn($value);",
            "$mock->with($this->callback(function ($arg) {\n            return true;\n        }))->willReturn($value);",
        );
    }

    #[test]
    fn keeps_a_variable_the_closure_shadows() {
        assert_body(
            "$arg = 'x';\n        $mock->with($this->callback(function ($arg) {\n            return true;\n        }))->willReturn($arg);",
            "$arg = 'x';\n        $mock->with($this->callback(function ($arg) {\n            return true;\n        }))->willReturn($arg);",
        );
    }

    #[test]
    fn keeps_with_checking_more_arguments() {
        assert_body(
            "$mock->with($this->callback(function ($arg) {\n            return true;\n        }), 2)->willReturn('someValue');",
            "$mock->with($this->callback(function ($arg) {\n            return true;\n        }), 2)->willReturn('someValue');",
        );
    }

    #[test]
    fn skips_non_test_class() {
        let source = TEST_CASE_TEMPLATE.replacen(" extends \\PHPUnit\\Framework\\TestCase", "", 1).replacen("BODY", "$this->createMock('SomeClass')\n            ->method('someMethod')\n            ->with($this->callback(function ($arg): bool {\n                return true;\n            }))\n            ->willReturn('someValue');", 1);
        assert_rule(&MergeWithCallableAndWillReturn::default(), &source, &source);
    }
}
