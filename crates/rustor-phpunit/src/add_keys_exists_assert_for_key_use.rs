//! Adds `$this->assertArrayHasKey()` ahead of a test's `assertSame(...,
//! $data['key'])`, so a missing key fails with the keys that exist rather than
//! an undefined index warning. The variable must provably hold an array - the
//! failure message calls array_keys() on it.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Arena, Argument, Node, StmtClass, StmtClassMethod};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;
use php_parser::visitor::printer::{Printer, PrinterState};
use php_parser::{Config, parse};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::nodeutil::{has_attribute, has_modifier, identifier_name, text};
use rustor_base::rule::internal::nodewalk::{indentation, inspect_mut, set_leading_trivia, token_text};
use rustor_base::rule::internal::phpunit::{assign_count, extends_test_case, variable_name};
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::variablescope::has_hidden_access;

const ASSERT_CLASS: &str = "PHPUnit\\Framework\\Assert";
const TEST_ATTRIBUTE: &str = "PHPUnit\\Framework\\Attributes\\Test";

/// Adds assertArrayHasKey() before asserting an array item.
pub struct AddKeysExistsAssertForKeyUse;

impl Rule for AddKeysExistsAssertForKeyUse {
    fn name(&self) -> &'static str {
        "add-keys-exists-assert-for-key-use"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node
                && extends_test_case(class)
            {
                changed |= refactor_class(arena, class);
            }
            true
        });
        changed
    }
}

/// Whether the class changed.
fn refactor_class<'a>(arena: &'a Arena, class: &mut StmtClass<'a>) -> bool {
    let methods = array_methods(class);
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
            let arrays = array_variables(body, statements, &methods);
            key_asserts(arena, statements, &arrays)
        };
        let Node::StmtStmtList(list) = body else {
            continue;
        };
        let Some(statements) = list.stmts.as_mut() else {
            continue;
        };
        for (index, inserted) in insertions.into_iter().rev() {
            statements.insert(index, inserted);
            changed = true;
        }
    }
    changed
}

/// The assertArrayHasKey() statements to insert, each with the index of the
/// statement it goes ahead of, in statement order.
fn key_asserts<'a>(
    arena: &'a Arena,
    statements: &[Node<'a>],
    arrays: &HashMap<String, usize>,
) -> Vec<(usize, Node<'a>)> {
    let mut known: HashSet<(String, String)> = HashSet::new();
    let mut insertions = Vec::new();
    for (index, statement) in statements.iter().enumerate() {
        let Node::StmtExpression(expression) = statement else {
            continue;
        };
        let Some(expr) = expression.expr.as_ref() else {
            continue;
        };
        if let Some(arguments) = assert_arguments(expr, "assertArrayHasKey") {
            if let Some((variable, key)) = has_key_arguments(&arguments) {
                known.insert((variable.to_string(), key.to_string()));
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
        let Some(variable @ Node::ExprVariable(_)) = dim_fetch.var.as_ref() else {
            continue;
        };
        let Some(name) = plain_variable_name(variable) else {
            continue;
        };
        if !arrays.get(name).is_some_and(|&seed| seed < index) {
            continue;
        }
        if let Some(key) = string_value(dim)
            && !known.insert((name.to_string(), key.to_string()))
        {
            continue;
        }
        let Some(mut has_key) = has_key_statement(arena, dim, name) else {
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

/// Reads `assertArrayHasKey('key', $variable)` as variable and key.
fn has_key_arguments<'a>(arguments: &[&Argument<'a>]) -> Option<(&'a str, &'a str)> {
    if arguments.len() < 2 {
        return None;
    }
    let key = string_value(arguments[0].expr.as_ref()?)?;
    let variable = arguments[1]
        .expr
        .as_ref()
        .filter(|expr| matches!(expr, Node::ExprVariable(_)))?;
    Some((plain_variable_name(variable)?, key))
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

/// Builds `$this->assertArrayHasKey(<dim>, $name, 'Existing keys are: ' .
/// implode(', ', array_keys($name)));`.
fn has_key_statement<'a>(arena: &'a Arena, dim: &Node<'_>, name: &str) -> Option<Node<'a>> {
    let mut printer = Printer::new(Vec::new()).with_state(PrinterState::Php);
    printer.print(dim).ok()?;
    let printed = String::from_utf8_lossy(&printer.into_inner()).into_owned();
    let code = format!(
        "<?php $this->assertArrayHasKey({}, ${name}, 'Existing keys are: ' . implode(', ', array_keys(${name})));",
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

/// Per local variable name, the index of the top-level statement that assigns
/// it its only value - an array literal or a call to an `array`-returning
/// method of the class - when nothing else can change it.
fn array_variables(body: &Node<'_>, statements: &[Node<'_>], methods: &HashSet<String>) -> HashMap<String, usize> {
    let mut seeds = HashMap::new();
    if statements.iter().any(has_hidden_access) {
        return seeds;
    }
    for (index, statement) in statements.iter().enumerate() {
        let Node::StmtExpression(expression) = statement else {
            continue;
        };
        let Some(Node::ExprAssign(assign)) = &expression.expr else {
            continue;
        };
        let Some(name) = assign.var.as_ref().and_then(variable_name) else {
            continue;
        };
        if name == "this" {
            continue;
        }
        let Some(value) = assign.expr.as_ref() else {
            continue;
        };
        if matches!(value, Node::ExprArray(_)) || is_array_method_call(value, methods) {
            seeds.insert(name.to_string(), index);
        }
    }
    seeds.retain(|name, _| assign_count(body, name) == Some(1));
    seeds
}

/// Whether expr calls an `array`-returning method of the class through
/// `$this->`, `self::` or `static::`.
fn is_array_method_call(expr: &Node<'_>, methods: &HashSet<String>) -> bool {
    let (method, arguments) = match expr {
        Node::ExprMethodCall(call) => {
            if call.var.as_ref().and_then(variable_name) != Some("this") {
                return false;
            }
            (call.method.as_ref(), call.args.as_deref().unwrap_or_default())
        }
        Node::ExprStaticCall(call) => {
            let class = call.class.as_ref().map(token_text).unwrap_or_default().to_lowercase();
            if class != "self" && class != "static" {
                return false;
            }
            (call.call.as_ref(), call.args.as_deref().unwrap_or_default())
        }
        _ => return false,
    };
    if !identifier_name(method).is_some_and(|name| methods.contains(&name.to_lowercase())) {
        return false;
    }
    // `$this->name(...)` is a first-class callable, yielding a Closure
    !arguments.iter().any(|argument| {
        matches!(argument, Node::Argument(argument) if argument.variadic_tkn.is_some() && argument.expr.is_none())
    })
}

/// The class methods, lowercased, declaring a plain `array` return type,
/// which any override has to keep.
fn array_methods(class: &StmtClass<'_>) -> HashSet<String> {
    let mut methods = HashSet::new();
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        let Some(Node::Identifier(return_type)) = &method.return_type else {
            continue;
        };
        if !text(return_type.value).eq_ignore_ascii_case("array") {
            continue;
        }
        if let Some(name) = identifier_name(method.name.as_ref()) {
            methods.insert(name.to_lowercase());
        }
    }
    methods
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
            &AddKeysExistsAssertForKeyUse,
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
            &AddKeysExistsAssertForKeyUse,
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
        assert_rule(&AddKeysExistsAssertForKeyUse, source, source);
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
        assert_rule(&AddKeysExistsAssertForKeyUse, source, source);
    }

    #[test]
    fn skips_a_variable_not_proven_to_be_an_array() {
        let source = r#"<?php
final class SkipUnknownType extends TestCase
{
    public function test(): void
    {
        $data = $this->service->load();
        $this->assertSame(123, $data['key']);
    }
}"#;
        assert_rule(&AddKeysExistsAssertForKeyUse, source, source);
    }

    #[test]
    fn skips_an_array_passed_to_a_method_that_may_take_it_by_reference() {
        let source = r#"<?php
final class SkipByReference extends TestCase
{
    public function test(): void
    {
        $data = [];
        $this->fill($data);
        $this->assertSame(123, $data['key']);
    }
}"#;
        assert_rule(&AddKeysExistsAssertForKeyUse, source, source);
    }
}
