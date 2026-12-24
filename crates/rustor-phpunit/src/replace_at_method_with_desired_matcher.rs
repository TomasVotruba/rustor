//! Replaces the `at()` expectations of a mock with one matcher. `at($index)`
//! matches the call at that position among all calls on the mock, so all of
//! a mock's `at()` expectations change together, or none does.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, Node, Vec};
use php_parser::visitor::printer::Printer;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classmember::parse_members;
use rustor_base::rule::internal::nodeutil::{identifier_name, move_leading_trivia, text};
use rustor_base::rule::internal::nodewalk::{inspect_mut, remove_statements};
use rustor_base::rule::internal::phpstring;
use rustor_base::rule::internal::phpunit::{TestClasses, rename_call};

/// Collapses `$mock->expects($this->at(0..n-1))->method('x')` into a single
/// `exactly(n)` expectation with `withConsecutive()` and
/// `willReturnOnConsecutiveCalls()`, and a lone `at(0)` into `once()`.
#[derive(Default)]
pub struct ReplaceAtMethodWithDesiredMatcher {
    class_registry: Option<Arc<Registry>>,
}

impl ReplaceAtMethodWithDesiredMatcher {
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for ReplaceAtMethodWithDesiredMatcher {
    fn name(&self) -> &'static str {
        "replace-at-method-with-desired-matcher"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["expects"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if !test_classes.is_test_case(class) {
                return false;
            }
            for statement in class.stmts.iter_mut().flatten() {
                if let Node::StmtClassMethod(method) = statement
                    && let Some(Node::StmtStmtList(body)) = &mut method.stmt
                    && let Some(statements) = &mut body.stmts
                {
                    changed |= refactor_statements(arena, statements);
                }
            }
            false
        });
        changed
    }
}

/// One `$mock->expects(<at>)->...` statement.
struct Expectation {
    statement: usize,
    mock: String,
    /// `None` when the statement is no plain at() expectation the rule handles.
    at: Option<AtExpectation>,
}

struct AtExpectation {
    index: usize,
    /// `$this->` or `self::` - how the test case calls at().
    receiver: String,
    method: String,
    method_code: String,
    with: Option<std::vec::Vec<String>>,
    will_return: Option<String>,
}

/// Whether any statement changed.
fn refactor_statements<'a>(arena: &'a Arena, statements: &mut Vec<'a, Node<'a>>) -> bool {
    let mut expectations = std::vec::Vec::new();
    // a stubbed call shifts the at() indexes too
    let mut stubbed = HashSet::new();
    for (position, statement) in statements.iter().enumerate() {
        let Node::StmtExpression(expression) = statement else {
            continue;
        };
        let Some(chain) = expression.expr.as_ref().and_then(chain_of) else {
            continue;
        };
        match chain
            .calls
            .iter()
            .position(|call| call.name.eq_ignore_ascii_case("expects"))
        {
            Some(expects) => expectations.push(Expectation {
                statement: position,
                mock: chain.mock.to_string(),
                at: at_expectation(&chain, expects),
            }),
            None if chain.calls.iter().any(|call| call.name.eq_ignore_ascii_case("method")) => {
                stubbed.insert(chain.mock.to_string());
            }
            None => {}
        }
    }

    let mut mocks: std::vec::Vec<&str> = std::vec::Vec::new();
    for expectation in &expectations {
        if !mocks.contains(&expectation.mock.as_str()) {
            mocks.push(&expectation.mock);
        }
    }

    let mut changed = false;
    let mut removed = HashSet::new();
    for mock in mocks {
        if stubbed.contains(mock) {
            continue;
        }
        let own: std::vec::Vec<&Expectation> = expectations.iter().filter(|e| e.mock == mock).collect();
        let Some(sequence) = sequence(&own) else {
            continue;
        };
        let first = own[0].statement;
        if sequence.len() == 1 {
            replace_at_with_once(arena, &mut statements[first]);
            changed = true;
            continue;
        }
        let Some(mut replacement) = parse_statement(arena, &consecutive_code(mock, &sequence)) else {
            continue;
        };
        move_leading_trivia(arena, &statements[first], &mut replacement);
        statements[first] = replacement;
        changed = true;
        removed.extend(own.iter().skip(1).map(|expectation| expectation.statement));
    }

    if removed.is_empty() {
        return changed;
    }
    let mut position = 0;
    remove_statements(arena, statements, &mut |_| {
        position += 1;
        removed.contains(&(position - 1))
    });
    true
}

/// The at() expectations sorted by index, when they run 0..n-1 without a gap,
/// all on the same method, each using with() and willReturn() as all others do.
fn sequence<'e>(expectations: &[&'e Expectation]) -> Option<std::vec::Vec<&'e AtExpectation>> {
    let mut sequence = std::vec::Vec::new();
    for expectation in expectations {
        sequence.push(expectation.at.as_ref()?);
    }
    sequence.sort_by_key(|at| at.index);
    if sequence.iter().enumerate().any(|(index, at)| at.index != index) {
        return None;
    }
    let first = sequence[0];
    let uniform = sequence.iter().all(|at| {
        at.method.eq_ignore_ascii_case(&first.method)
            && at.with.is_some() == first.with.is_some()
            && at.will_return.is_some() == first.will_return.is_some()
    });
    uniform.then_some(sequence)
}

fn consecutive_code(mock: &str, sequence: &[&AtExpectation]) -> String {
    let first = sequence[0];
    let mut code = format!(
        "${mock}->expects({}exactly({}))->method({})",
        first.receiver,
        sequence.len(),
        first.method_code
    );
    if first.with.is_some() {
        let rows: std::vec::Vec<String> = sequence
            .iter()
            .map(|at| format!("[{}]", at.with.as_deref().unwrap_or_default().join(", ")))
            .collect();
        code.push_str(&format!("->withConsecutive({})", rows.join(", ")));
    }
    if first.will_return.is_some() {
        let values: std::vec::Vec<&str> = sequence.iter().filter_map(|at| at.will_return.as_deref()).collect();
        code.push_str(&format!("->willReturnOnConsecutiveCalls({})", values.join(", ")));
    }
    code.push(';');
    code
}

fn parse_statement<'a>(arena: &'a Arena, code: &str) -> Option<Node<'a>> {
    let mut members = parse_members(arena, &format!("function f() {{ {code} }}"))?;
    let Some(Node::StmtClassMethod(method)) = members.first_mut() else {
        return None;
    };
    let Some(Node::StmtStmtList(body)) = &mut method.stmt else {
        return None;
    };
    let mut statements = body.stmts.take()?;
    (statements.len() == 1).then(|| statements.remove(0))
}

/// Turns the `at(0)` argument of the expects() call into `once()`.
fn replace_at_with_once<'a>(arena: &'a Arena, statement: &mut Node<'a>) {
    let Node::StmtExpression(expression) = statement else {
        return;
    };
    let mut current = expression.expr.as_mut();
    while let Some(Node::ExprMethodCall(call)) = current {
        if identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("expects")) {
            if let Some(Node::Argument(argument)) = call.args.as_mut().and_then(|args| args.first_mut())
                && let Some(at) = &mut argument.expr
            {
                rename_call(arena, at, "once");
                match at {
                    Node::ExprMethodCall(at) => clear_arguments(&mut at.args, &mut at.separator_tkns),
                    Node::ExprStaticCall(at) => clear_arguments(&mut at.args, &mut at.separator_tkns),
                    _ => {}
                }
            }
            return;
        }
        current = call.var.as_mut();
    }
}

fn clear_arguments<'a, T>(args: &mut Option<Vec<'a, Node<'a>>>, separators: &mut Option<T>) {
    if let Some(args) = args {
        args.clear();
    }
    *separators = None;
}

/// A fluent call chain on a local variable: `$mock->a(..)->b(..)`.
struct Chain<'t, 'a> {
    mock: &'a str,
    /// The calls from the innermost one out.
    calls: std::vec::Vec<ChainCall<'t, 'a>>,
}

struct ChainCall<'t, 'a> {
    name: &'a str,
    arguments: &'t [Node<'a>],
}

fn chain_of<'t, 'a>(expr: &'t Node<'a>) -> Option<Chain<'t, 'a>> {
    let mut calls = std::vec::Vec::new();
    let mut current = expr;
    loop {
        match current {
            Node::ExprMethodCall(call) => {
                calls.push(ChainCall {
                    name: identifier_name(call.method.as_ref())?,
                    arguments: call.args.as_deref().unwrap_or_default(),
                });
                current = call.var.as_ref()?;
            }
            Node::ExprVariable(variable) => {
                let mock = identifier_name(variable.name.as_ref())?.strip_prefix('$')?;
                calls.reverse();
                return Some(Chain { mock, calls });
            }
            _ => return None,
        }
    }
}

/// The expectation, when the chain is `->expects(<at(n)>)` followed only by
/// one `->method('literal')`, at most one `->with(..)` and at most one
/// `->willReturn(x)`.
fn at_expectation(chain: &Chain<'_, '_>, expects: usize) -> Option<AtExpectation> {
    if expects != 0 {
        return None;
    }
    let [argument] = chain.calls[0].arguments else {
        return None;
    };
    let (index, receiver) = at_call(plain_argument(argument)?)?;

    let mut method = None;
    let mut with = None;
    let mut will_return = None;
    for call in &chain.calls[1..] {
        let arguments = call
            .arguments
            .iter()
            .map(|argument| plain_argument(argument).map(print))
            .collect::<Option<std::vec::Vec<String>>>()?;
        if call.name.eq_ignore_ascii_case("method") && method.is_none() {
            let [Node::Argument(argument)] = call.arguments else {
                return None;
            };
            let Some(Node::ScalarString(string)) = &argument.expr else {
                return None;
            };
            let (name, _) = phpstring::decode(string.value?)?;
            method = Some((String::from_utf8(name).ok()?, arguments.into_iter().next()?));
        } else if call.name.eq_ignore_ascii_case("with") && with.is_none() {
            with = Some(arguments);
        } else if call.name.eq_ignore_ascii_case("willReturn") && will_return.is_none() && arguments.len() == 1 {
            will_return = arguments.into_iter().next();
        } else {
            return None;
        }
    }
    let (method, method_code) = method?;
    Some(AtExpectation {
        index,
        receiver,
        method,
        method_code,
        with,
        will_return,
    })
}

/// The expression of a positional, non-spread argument.
fn plain_argument<'t, 'a>(argument: &'t Node<'a>) -> Option<&'t Node<'a>> {
    match argument {
        Node::Argument(argument)
            if argument.name.is_none() && argument.variadic_tkn.is_none() && argument.ampersand_tkn.is_none() =>
        {
            argument.expr.as_ref()
        }
        _ => None,
    }
}

/// The index of `$this->at(n)`, `self::at(n)` or `static::at(n)`, with the
/// receiver the test case calls it on.
fn at_call(node: &Node<'_>) -> Option<(usize, String)> {
    let (receiver, name, arguments) = match node {
        Node::ExprMethodCall(call) => {
            let Some(Node::ExprVariable(variable)) = &call.var else {
                return None;
            };
            if identifier_name(variable.name.as_ref()) != Some("$this") {
                return None;
            }
            ("$this->".to_string(), &call.method, &call.args)
        }
        Node::ExprStaticCall(call) => {
            let class = match &call.class {
                Some(Node::Identifier(name)) => text(name.value),
                Some(Node::Name(name)) => match name.parts.as_deref().unwrap_or_default() {
                    [Node::NamePart(part)] => text(part.value),
                    _ => return None,
                },
                _ => return None,
            }
            .to_ascii_lowercase();
            if class != "self" && class != "static" {
                return None;
            }
            (format!("{class}::"), &call.call, &call.args)
        }
        _ => return None,
    };
    if !identifier_name(name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("at")) {
        return None;
    }
    let [argument] = arguments.as_deref().unwrap_or_default() else {
        return None;
    };
    let Some(Node::ScalarLnumber(number)) = plain_argument(argument) else {
        return None;
    };
    let index = text(number.value).parse().ok()?;
    Some((index, receiver))
}

/// The source of a node, without the whitespace before it and the open tag
/// the printer puts ahead of a standalone node.
fn print(node: &Node<'_>) -> String {
    let mut printer = Printer::new(std::vec::Vec::new());
    if printer.print(node).is_err() {
        return String::new();
    }
    let printed = String::from_utf8_lossy(&printer.into_inner()).into_owned();
    let printed = printed.trim_start();
    printed
        .strip_prefix("<?php")
        .unwrap_or(printed)
        .trim_start()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::ReplaceAtMethodWithDesiredMatcher;
    use rustor_base::testing::assert_rule;

    fn check(body: &str, expected: &str) {
        let wrap = |body: &str| {
            format!(
                "<?php\n\nuse PHPUnit\\Framework\\TestCase;\n\nfinal class SomeTest extends TestCase\n{{\n    public function test()\n    {{\n        $mock = $this->createMock(\\stdClass::class);\n{body}\n    }}\n}}\n"
            )
        };
        let expected = if expected.is_empty() { body } else { expected };
        assert_rule(
            &ReplaceAtMethodWithDesiredMatcher::default(),
            &wrap(body),
            &wrap(expected),
        );
    }

    #[test]
    fn turns_a_lone_at_zero_into_once() {
        check(
            "        $mock->expects($this->at(0))\n             ->method('foo')\n             ->willReturn('1');",
            "        $mock->expects($this->once())\n             ->method('foo')\n             ->willReturn('1');",
        );
    }

    #[test]
    fn collapses_consecutive_calls() {
        check(
            r"        $mock->expects($this->at(0))
            ->method('foo')
            ->with(1)
            ->willReturn('a');

        $mock->expects($this->at(1))
            ->method('foo')
            ->with(2)
            ->willReturn('b');

        $mock->expects(self::at(2))
            ->method('foo')
            ->with(3)
            ->willReturn('c');",
            r"        $mock->expects($this->exactly(3))->method('foo')->withConsecutive([1], [2], [3])->willReturnOnConsecutiveCalls('a', 'b', 'c');",
        );
    }

    #[test]
    fn collapses_calls_with_several_arguments() {
        check(
            "        $mock->expects($this->at(1))->method('save')->with($this->equalTo(2), 'b');\n        $mock->expects($this->at(0))->method('save')->with(new \\DateTime(), 'a');",
            "        $mock->expects($this->exactly(2))->method('save')->withConsecutive([new \\DateTime(), 'a'], [$this->equalTo(2), 'b']);",
        );
    }

    #[test]
    fn skips_an_index_gap() {
        check(
            "        $mock->expects($this->at(1))->method('foo')->willReturn('1');",
            "",
        );
    }

    #[test]
    fn skips_different_methods() {
        check(
            "        $mock->expects($this->at(0))->method('foo')->willReturn('1');\n        $mock->expects($this->at(1))->method('bar')->willReturn('2');",
            "",
        );
    }

    #[test]
    fn skips_another_expectation_on_the_mock() {
        check(
            "        $mock->expects($this->at(0))->method('foo')->willReturn('1');\n        $mock->expects($this->once())->method('bar');",
            "",
        );
    }

    #[test]
    fn skips_a_stubbed_call_on_the_mock() {
        check(
            "        $mock->method('bar')->willReturn('2');\n        $mock->expects($this->at(0))->method('foo')->willReturn('1');",
            "",
        );
    }

    #[test]
    fn skips_with_used_by_only_some() {
        check(
            "        $mock->expects($this->at(0))->method('foo')->with(1);\n        $mock->expects($this->at(1))->method('foo');",
            "",
        );
    }

    #[test]
    fn skips_a_property_mock() {
        check(
            "        $this->mock->expects($this->at(0))->method('foo')->willReturn('1');",
            "",
        );
    }
}
