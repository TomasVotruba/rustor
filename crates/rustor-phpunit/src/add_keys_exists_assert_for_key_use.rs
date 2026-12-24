//! Adds `assertArrayHasKey()` ahead of a test's `assertSame(...,
//! $data['key'])`, called the same way as that assert, so a missing key fails with the keys that exist rather than
//! an undefined index warning. Like Rector, the variable's type is not checked,
//! and only a string key counts: a missing list item is clear from the assert.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, Argument, Node, StmtClass, StmtClassMethod};
use php_parser::token::TokenId;
use php_parser::version::Version;
use php_parser::visitor::leading::leading_token_mut;
use php_parser::visitor::nsresolver::resolved_name;
use php_parser::visitor::printer::{Printer, PrinterState};
use php_parser::{Config, parse};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::flow::{Atom, TypeMap};
use rustor_base::rule::internal::nodeutil::{has_attribute, has_modifier, identifier_name, text};
use rustor_base::rule::internal::nodewalk::{indentation, inspect_mut, set_leading_trivia, token_text};
use rustor_base::rule::internal::phpunit::TestClasses;
use rustor_base::rule::internal::tokens;

const ASSERT_CLASS: &str = "PHPUnit\\Framework\\Assert";
const TEST_ATTRIBUTE: &str = "PHPUnit\\Framework\\Attributes\\Test";

/// Adds assertArrayHasKey() before asserting an array item.
#[derive(Default)]
pub struct AddKeysExistsAssertForKeyUse {
    class_registry: Option<Arc<Registry>>,
}

impl AddKeysExistsAssertForKeyUse {
    /// Judges test cases by the project-wide class hierarchy.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for AddKeysExistsAssertForKeyUse {
    fn name(&self) -> &'static str {
        "add-keys-exists-assert-for-key-use"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["assertsame"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let types = context.types(root, None);
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node
                && test_classes.is_test_case(class)
            {
                changed |= refactor_class(arena, class, &types);
            }
            true
        });
        changed
    }
}

/// Whether the class changed.
fn refactor_class<'a>(arena: &'a Arena, class: &mut StmtClass<'a>, types: &TypeMap) -> bool {
    let mut changed = false;
    for statement in class.stmts.iter_mut().flatten() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        if !is_test_method(method) {
            continue;
        }
        let Some(body @ Node::StmtStmtList(_)) = &mut method.stmt else {
            continue;
        };
        let insertions = {
            let Node::StmtStmtList(list) = &*body else {
                continue;
            };
            let statements = list.stmts.as_deref().unwrap_or_default();
            if statements.len() < 2 {
                continue;
            }
            key_asserts(arena, statements, types)
        };
        let Node::StmtStmtList(list) = body else {
            continue;
        };
        let Some(statements) = list.stmts.as_mut() else {
            continue;
        };
        for (index, mut inserted) in insertions.into_iter().rev() {
            take_trailing_comment(arena, &mut statements[index], &mut inserted);
            statements.insert(index, inserted);
            changed = true;
        }
    }
    changed
}

/// The assertArrayHasKey() statements to insert, each with the index of the
/// statement it goes ahead of, in statement order.
fn key_asserts<'a>(arena: &'a Arena, statements: &[Node<'a>], types: &TypeMap) -> Vec<(usize, Node<'a>)> {
    let mut known: HashSet<(String, String)> = HashSet::new();
    let mut insertions = Vec::new();
    for (index, statement) in statements.iter().enumerate() {
        let Node::StmtExpression(expression) = statement else {
            continue;
        };
        let Some(expr) = expression.expr.as_ref() else {
            continue;
        };
        // a new value needs its keys checked again
        if let Node::ExprAssign(assign) = expr
            && let Some(variable) = assign.var.as_ref()
            && let Some(name) = plain_variable_name(variable)
        {
            known.retain(|(known_name, _)| known_name != name);
            continue;
        }
        if let Some(arguments) = assert_arguments(expr, "assertArrayHasKey") {
            if let Some((variable, key)) = has_key_arguments(&arguments) {
                known.insert((variable.to_string(), key));
            }
            continue;
        }
        let Some(arguments) = assert_arguments(expr, "assertSame") else {
            continue;
        };
        if arguments.len() < 2 {
            continue;
        }
        let Some(Node::ExprArrayDimFetch(dim_fetch)) = &arguments[1].expr else {
            continue;
        };
        let Some(dim) = dim_fetch.dim.as_ref() else {
            continue;
        };
        if !is_string(dim, types) {
            continue;
        }
        let Some(variable @ Node::ExprVariable(_)) = dim_fetch.var.as_ref() else {
            continue;
        };
        let Some(name) = plain_variable_name(variable) else {
            continue;
        };
        if !known.insert((name.to_string(), key_text(dim))) {
            continue;
        }
        let Some(mut has_key) = has_key_statement(arena, &caller(expr), dim, name) else {
            continue;
        };
        set_leading_trivia(
            arena,
            &mut has_key,
            tokens::whitespace(arena, &format!("\n{}", indentation(statement))),
        );
        insertions.push((index, has_key));
    }
    insertions
}

/// Moves a comment ending the previous line, which the parser hangs ahead of
/// the statement, onto the inserted one, so it stays on its line.
fn take_trailing_comment<'a>(arena: &'a Arena, statement: &mut Node<'a>, inserted: &mut Node<'a>) {
    let Some(slot) = leading_token_mut(statement) else {
        return;
    };
    let trivia = slot.free_floating.unwrap_or_default();
    let Some(line_end) = trivia.iter().position(|token| token.bytes().contains(&b'\n')) else {
        return;
    };
    let comment_ends_line = trivia[line_end].id != TokenId::T_WHITESPACE;
    let split = if comment_ends_line { line_end + 1 } else { line_end };
    let (same_line, rest) = trivia.split_at(split);
    if !same_line.iter().any(|token| token.id != TokenId::T_WHITESPACE) {
        return;
    }
    let indent = indentation(statement);
    let break_and_indent = if comment_ends_line {
        indent
    } else {
        format!("\n{indent}")
    };
    let mut moved = same_line.to_vec();
    moved.extend_from_slice(tokens::whitespace(arena, &break_and_indent).unwrap_or_default());
    set_leading_trivia(arena, inserted, Some(arena.alloc_slice_copy(&moved)));
    // a line comment holds its line break, which went with it
    let mut kept = if comment_ends_line {
        tokens::whitespace(arena, "\n").unwrap_or_default().to_vec()
    } else {
        std::vec::Vec::new()
    };
    kept.extend_from_slice(rest);
    if let Some(slot) = leading_token_mut(statement) {
        *slot = tokens::with_trivia(arena, slot, Some(arena.alloc_slice_copy(&kept)));
    }
}

fn is_test_method(method: &StmtClassMethod<'_>) -> bool {
    if has_modifier(method, "private") || has_modifier(method, "protected") || has_modifier(method, "static") {
        return false;
    }
    let Some(name) = identifier_name(method.name.as_ref()) else {
        return false;
    };
    if name.starts_with("test") || has_attribute(method.attr_groups.as_deref().unwrap_or_default(), TEST_ATTRIBUTE) {
        return true;
    }
    docblock::doc_comment(docblock::method_leading_token(method))
        .is_some_and(|(_, comment)| docblock::count_tags(comment, "@test") > 0)
}

/// The positional arguments of a named assertion called on `$this`, `self`,
/// `static` or the Assert class.
fn assert_arguments<'t, 'a>(expr: &'t Node<'a>, name: &str) -> Option<Vec<&'t Argument<'a>>> {
    let (method, arguments) = match expr {
        Node::ExprMethodCall(call) => {
            let variable = call.var.as_ref().filter(|var| matches!(var, Node::ExprVariable(_)))?;
            if plain_variable_name(variable) != Some("this") {
                return None;
            }
            (call.method.as_ref(), call.args.as_deref().unwrap_or_default())
        }
        Node::ExprStaticCall(call) => {
            let class = call.class.as_ref()?;
            let keyword = token_text(class).to_lowercase();
            let resolved = resolved_name(class).unwrap_or_default();
            if keyword != "self"
                && keyword != "static"
                && !resolved
                    .strip_prefix('\\')
                    .unwrap_or(resolved)
                    .eq_ignore_ascii_case(ASSERT_CLASS)
            {
                return None;
            }
            (call.call.as_ref(), call.args.as_deref().unwrap_or_default())
        }
        _ => return None,
    };
    if !identifier_name(method).is_some_and(|called| called.eq_ignore_ascii_case(name)) {
        return None;
    }
    arguments
        .iter()
        .map(|argument| match argument {
            Node::Argument(argument)
                if argument.name.is_none() && argument.variadic_tkn.is_none() && argument.ampersand_tkn.is_none() =>
            {
                Some(&**argument)
            }
            _ => None,
        })
        .collect()
}

/// How the assert is called, as written: `$this->`, `self::`, `static::` or
/// the Assert class with `::`.
fn caller(expr: &Node<'_>) -> String {
    match expr {
        Node::ExprStaticCall(call) => call
            .class
            .as_ref()
            .map_or_else(|| "$this->".to_string(), |class| format!("{}::", token_text(class))),
        _ => "$this->".to_string(),
    }
}

/// Reads `assertArrayHasKey('key', $variable)` as variable and key.
fn has_key_arguments<'a>(arguments: &[&Argument<'a>]) -> Option<(&'a str, String)> {
    if arguments.len() < 2 {
        return None;
    }
    let key = key_text(arguments[0].expr.as_ref()?);
    let variable = arguments[1]
        .expr
        .as_ref()
        .filter(|expr| matches!(expr, Node::ExprVariable(_)))?;
    Some((plain_variable_name(variable)?, key))
}

/// Whether the key is proven a string.
fn is_string(expr: &Node<'_>, types: &TypeMap) -> bool {
    matches!(
        expr,
        Node::ScalarString(_) | Node::ScalarEncapsed(_) | Node::ExprBinaryConcat(_)
    ) || types.get(expr).is_some_and(|known| known.is(&Atom::String))
}

/// What identifies a key: a string literal whatever its quotes, any other expression as written.
fn key_text(expr: &Node<'_>) -> String {
    string_value(expr).map_or_else(|| token_text(expr), |value| format!("'{value}'"))
}

/// Reads a plain string literal without escapes or interpolation.
fn string_value<'a>(expr: &Node<'a>) -> Option<&'a str> {
    let Node::ScalarString(scalar) = expr else {
        return None;
    };
    let raw = text(scalar.value);
    if raw.len() < 2 || raw.contains('\\') {
        return None;
    }
    raw.get(1..raw.len() - 1)
}

/// The name, without `$`, of a variable named by an identifier.
fn plain_variable_name<'a>(variable: &Node<'a>) -> Option<&'a str> {
    let Node::ExprVariable(typed) = variable else {
        return None;
    };
    let name = identifier_name(typed.name.as_ref())?;
    Some(name.strip_prefix('$').unwrap_or(name))
}

/// Builds `<caller>assertArrayHasKey(<dim>, $name, 'Existing keys are: ' .
/// implode(', ', array_keys($name)));`.
fn has_key_statement<'a>(arena: &'a Arena, caller: &str, dim: &Node<'_>, name: &str) -> Option<Node<'a>> {
    let mut printer = Printer::new(Vec::new()).with_state(PrinterState::Php);
    printer.print(dim).ok()?;
    let printed = String::from_utf8_lossy(&printer.into_inner()).into_owned();
    let code = format!(
        "<?php {caller}assertArrayHasKey({}, ${name}, 'Existing keys are: ' . implode(', ', array_keys(${name})));",
        printed.trim()
    );
    let source = arena.alloc_str(&code);
    let parsed = parse(
        arena,
        source.as_bytes(),
        Config {
            version: Some(Version::new(8, 4)),
        },
    )
    .ok()?;
    if !parsed.errors.is_empty() {
        return None;
    }
    let Some(Node::Root(root)) = parsed.root else {
        return None;
    };
    let statement = root.stmts.take()?.into_iter().next();
    match statement {
        Some(statement @ Node::StmtExpression(_)) => Some(statement),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::AddKeysExistsAssertForKeyUse;
    use rustor_base::testing::assert_rule;

    #[test]
    fn adds_a_key_assert_before_asserting_an_array_item() {
        let source = r#"<?php
use PHPUnit\Framework\TestCase;

final class SomeArrayValueAssert extends TestCase
{
    public function test(): void
    {
        $data = $this->getData();

        $this->assertSame(123, $data['key']);
        $this->assertSame(123, $data['key']);
    }

    private function getData(): array
    {
        return [];
    }
}"#;
        assert_rule(
            &AddKeysExistsAssertForKeyUse::default(),
            source,
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SomeArrayValueAssert extends TestCase
{
    public function test(): void
    {
        $data = $this->getData();
        $this->assertArrayHasKey('key', $data, 'Existing keys are: ' . implode(', ', array_keys($data)));

        $this->assertSame(123, $data['key']);
        $this->assertSame(123, $data['key']);
    }

    private function getData(): array
    {
        return [];
    }
}"#,
        );
    }

    #[test]
    fn matches_the_caller_of_the_asserted_item() {
        assert_rule(
            &AddKeysExistsAssertForKeyUse::default(),
            r#"<?php
use PHPUnit\Framework\Assert;
use PHPUnit\Framework\TestCase;

final class MatchStaticCallStyle extends TestCase
{
    public function test(): void
    {
        $data = $this->getData();
        self::assertSame(123, $data['first']);
        static::assertSame(123, $data['second']);
        $this->assertSame(123, $data['third']);
        Assert::assertSame(123, $data['fourth']);
    }
}"#,
            r#"<?php
use PHPUnit\Framework\Assert;
use PHPUnit\Framework\TestCase;

final class MatchStaticCallStyle extends TestCase
{
    public function test(): void
    {
        $data = $this->getData();
        self::assertArrayHasKey('first', $data, 'Existing keys are: ' . implode(', ', array_keys($data)));
        self::assertSame(123, $data['first']);
        static::assertArrayHasKey('second', $data, 'Existing keys are: ' . implode(', ', array_keys($data)));
        static::assertSame(123, $data['second']);
        $this->assertArrayHasKey('third', $data, 'Existing keys are: ' . implode(', ', array_keys($data)));
        $this->assertSame(123, $data['third']);
        Assert::assertArrayHasKey('fourth', $data, 'Existing keys are: ' . implode(', ', array_keys($data)));
        Assert::assertSame(123, $data['fourth']);
    }
}"#,
        );
    }

    #[test]
    fn adds_a_key_assert_when_another_key_is_checked() {
        let source = r#"<?php
final class HandleDifferentKey extends TestCase
{
    public function test(): void
    {
        $data = ['key' => 123];
        $this->assertArrayHasKey('different_key', $data);
        $this->assertSame(123, $data['key']);
    }
}"#;
        assert_rule(
            &AddKeysExistsAssertForKeyUse::default(),
            source,
            r#"<?php
final class HandleDifferentKey extends TestCase
{
    public function test(): void
    {
        $data = ['key' => 123];
        $this->assertArrayHasKey('different_key', $data);
        $this->assertArrayHasKey('key', $data, 'Existing keys are: ' . implode(', ', array_keys($data)));
        $this->assertSame(123, $data['key']);
    }
}"#,
        );
    }

    #[test]
    fn skips_a_key_already_checked() {
        let source = r#"<?php
final class SkipAlreadyChecked extends TestCase
{
    public function test(): void
    {
        $data = $this->getData();
        $this->assertArrayHasKey('key', $data);
        $this->assertSame(123, $data['key']);
    }

    private function getData(): array
    {
        return [];
    }
}"#;
        assert_rule(&AddKeysExistsAssertForKeyUse::default(), source, source);
    }

    #[test]
    fn skips_an_empty_dim() {
        let source = r#"<?php
final class SkipEmptyDim extends TestCase
{
    public function test(): void
    {
        $data = $this->getData();
        $this->assertSame(123, $data[]);
    }

    private function getData(): array
    {
        return [];
    }
}"#;
        assert_rule(&AddKeysExistsAssertForKeyUse::default(), source, source);
    }

    #[test]
    fn adds_a_key_assert_for_a_variable_of_unknown_type() {
        let source = r#"<?php
final class UnknownType extends TestCase
{
    public function test(): void
    {
        $data = $this->service->load();
        $this->assertSame(123, $data['key']);
    }
}"#;
        assert_rule(
            &AddKeysExistsAssertForKeyUse::default(),
            source,
            r#"<?php
final class UnknownType extends TestCase
{
    public function test(): void
    {
        $data = $this->service->load();
        $this->assertArrayHasKey('key', $data, 'Existing keys are: ' . implode(', ', array_keys($data)));
        $this->assertSame(123, $data['key']);
    }
}"#,
        );
    }

    #[test]
    fn adds_a_key_assert_for_a_superglobal_and_keeps_trailing_comments() {
        let source = r#"<?php
final class Superglobal extends TestCase
{
    public function test(): void
    {
        $this->superglobals->setGet('test', 'value1');
        $this->assertSame('value1', $_GET['test']); // @phpstan-ignore some.rule
        $this->assertSame('value2', $_POST['test']); /* note */
        $this->assertSame('value3', $_COOKIE['test']);
    }
}"#;
        assert_rule(
            &AddKeysExistsAssertForKeyUse::default(),
            source,
            r#"<?php
final class Superglobal extends TestCase
{
    public function test(): void
    {
        $this->superglobals->setGet('test', 'value1');
        $this->assertArrayHasKey('test', $_GET, 'Existing keys are: ' . implode(', ', array_keys($_GET)));
        $this->assertSame('value1', $_GET['test']); // @phpstan-ignore some.rule
        $this->assertArrayHasKey('test', $_POST, 'Existing keys are: ' . implode(', ', array_keys($_POST)));
        $this->assertSame('value2', $_POST['test']); /* note */
        $this->assertArrayHasKey('test', $_COOKIE, 'Existing keys are: ' . implode(', ', array_keys($_COOKIE)));
        $this->assertSame('value3', $_COOKIE['test']);
    }
}"#,
        );
    }

    #[test]
    fn adds_a_key_assert_again_after_the_variable_is_reassigned() {
        let source = r#"<?php
final class Reassigned extends TestCase
{
    public function test(): void
    {
        $result = $entity->toArray(true);
        $this->assertSame(2026, $result['first']);
        $result = $entity->toArray(false);
        $this->assertSame('2026 Year', $result['first']);
    }
}"#;
        assert_rule(
            &AddKeysExistsAssertForKeyUse::default(),
            source,
            r#"<?php
final class Reassigned extends TestCase
{
    public function test(): void
    {
        $result = $entity->toArray(true);
        $this->assertArrayHasKey('first', $result, 'Existing keys are: ' . implode(', ', array_keys($result)));
        $this->assertSame(2026, $result['first']);
        $result = $entity->toArray(false);
        $this->assertArrayHasKey('first', $result, 'Existing keys are: ' . implode(', ', array_keys($result)));
        $this->assertSame('2026 Year', $result['first']);
    }
}"#,
        );
    }

    #[test]
    fn adds_a_key_assert_for_an_array_passed_to_a_method() {
        let source = r#"<?php
final class ByReference extends TestCase
{
    public function test(): void
    {
        $data = [];
        $this->fill($data);
        $this->assertSame(123, $data['key']);
    }
}"#;
        assert_rule(
            &AddKeysExistsAssertForKeyUse::default(),
            source,
            r#"<?php
final class ByReference extends TestCase
{
    public function test(): void
    {
        $data = [];
        $this->fill($data);
        $this->assertArrayHasKey('key', $data, 'Existing keys are: ' . implode(', ', array_keys($data)));
        $this->assertSame(123, $data['key']);
    }
}"#,
        );
    }

    #[test]
    fn skips_int_and_constant_keys() {
        let source = r#"<?php
use PHPUnit\Framework\TestCase;

final class SkipIntKey extends TestCase
{
    public function test(): void
    {
        $data = $this->getData();
        $this->assertSame(123, $data[0]);
        $this->assertSame(123, $data[CURLOPT_URL]);
    }
}"#;
        assert_rule(&AddKeysExistsAssertForKeyUse::default(), source, source);
    }

    #[test]
    fn adds_a_key_assert_for_a_string_expression() {
        assert_rule(
            &AddKeysExistsAssertForKeyUse::default(),
            r#"<?php
use PHPUnit\Framework\TestCase;

final class StringExpression extends TestCase
{
    public function test(string $first): void
    {
        $data = $this->getData();
        $this->assertSame(123, $data[$first]);
        $this->assertSame(123, $data[$first . '_suffix']);
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

final class StringExpression extends TestCase
{
    public function test(string $first): void
    {
        $data = $this->getData();
        $this->assertArrayHasKey($first, $data, 'Existing keys are: ' . implode(', ', array_keys($data)));
        $this->assertSame(123, $data[$first]);
        $this->assertArrayHasKey($first . '_suffix', $data, 'Existing keys are: ' . implode(', ', array_keys($data)));
        $this->assertSame(123, $data[$first . '_suffix']);
    }
}"#,
        );
    }

    #[test]
    fn keeps_already_checked_keys_other_than_strings() {
        let source = r#"<?php
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    public function test(string $first): void
    {
        $data = $this->getData();
        $this->assertArrayHasKey(0, $data);
        $this->assertSame(123, $data[0]);
        $this->assertArrayHasKey(CURLOPT_URL, $data);
        $this->assertSame(123, $data[CURLOPT_URL]);
        $this->assertArrayHasKey($first . '_suffix', $data);
        $this->assertSame(123, $data[$first . '_suffix']);
    }
}"#;
        assert_rule(&AddKeysExistsAssertForKeyUse::default(), source, source);
    }
}
