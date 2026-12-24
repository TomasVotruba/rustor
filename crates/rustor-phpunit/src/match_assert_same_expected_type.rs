//! Corrects the expected literal of `assertSame('123', $this->getOrderId())`
//! to the int `123` when the actual value is provably an int, and an int
//! literal to its string form when the actual value is provably a string.
//!
//! The actual value counts as typed when it is a literal, or a `$this->`,
//! `self::` or `static::` call to a method the class itself declares with a
//! native int or string return type (nullable allowed). A string becomes an
//! int only when it is a canonical integer, so the value is kept exactly.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, IntoNode, Node, ScalarLnumber, ScalarString, StmtClass};
use php_parser::token::TokenId;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::is_first_class_callable;
use rustor_base::rule::internal::classscope::{self, Kind, Scope};
use rustor_base::rule::internal::funccall::{plain_string, single_name_part};
use rustor_base::rule::internal::localcallee::is_this;
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::phpunit::{TestClasses, call_of, call_positional_arguments};
use rustor_base::rule::internal::tokens;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ValueKind {
    Unknown,
    Int,
    String,
}

/// The literal the expected argument becomes.
enum Literal {
    Int(String),
    String(String),
}

/// Matches the expected literal type to the actual value's type.
#[derive(Default)]
pub struct MatchAssertSameExpectedType {
    class_registry: Option<Arc<Registry>>,
}

impl MatchAssertSameExpectedType {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for MatchAssertSameExpectedType {
    fn name(&self) -> &'static str {
        "match-assert-same-expected-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["assert"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let mut replacements = HashMap::new();
        classscope::walk(root, &mut |node, scope| {
            let Some(name) = test_classes.call_name(node, test_classes.in_test_case(scope)) else {
                return true;
            };
            if name != "assertSame" && name != "assertEquals" {
                return true;
            }
            let Some(arguments) = call_positional_arguments(node).filter(|arguments| arguments.len() >= 2) else {
                return true;
            };
            let (Some(expected), Some(actual)) = (&arguments[0].expr, &arguments[1].expr) else {
                return true;
            };
            let literal = match actual_kind(actual, scope) {
                ValueKind::Int => plain_string(expected)
                    .filter(|value| value.parse::<i64>().is_ok_and(|number| number.to_string() == *value))
                    .map(|value| Literal::Int(value.to_string())),
                ValueKind::String if name != "assertEquals" => match expected {
                    Node::ScalarLnumber(number) => {
                        parse_int(text(number.value)).map(|value| Literal::String(format!("'{value}'")))
                    }
                    _ => None,
                },
                _ => None,
            };
            if let (Some(literal), Some(key)) = (literal, call_key(node)) {
                replacements.insert(key, literal);
            }
            true
        });
        if replacements.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Some(literal) = call_key(node).and_then(|key| replacements.remove(&key)) else {
                return true;
            };
            if let Some(parts) = call_of(node)
                && let Some(Node::Argument(argument)) = parts.args.as_mut().and_then(|args| args.first_mut())
                && let Some(expr) = argument.expr.as_mut()
            {
                let mut replacement = literal_node(arena, literal);
                if let Some(leading) = leading_token(expr) {
                    set_leading_trivia(arena, &mut replacement, leading.free_floating);
                }
                *expr = replacement;
                changed = true;
            }
            true
        });
        changed
    }
}

fn literal_node<'a>(arena: &'a Arena, literal: Literal) -> Node<'a> {
    match literal {
        Literal::Int(value) => {
            let token = tokens::token(arena, TokenId::T_LNUMBER, &value);
            ScalarLnumber {
                number_tkn: Some(token),
                value: token.value,
                ..Default::default()
            }
            .node(arena)
        }
        Literal::String(value) => {
            let token = tokens::token(arena, TokenId::T_CONSTANT_ENCAPSED_STRING, &value);
            ScalarString {
                string_tkn: Some(token),
                value: token.value,
                ..Default::default()
            }
            .node(arena)
        }
    }
}

/// The type the actual value provably has.
fn actual_kind(expr: &Node<'_>, scope: &Scope<&StmtClass<'_>>) -> ValueKind {
    match expr {
        Node::ScalarLnumber(_) => ValueKind::Int,
        Node::ScalarString(_) => ValueKind::String,
        Node::ExprMethodCall(call) => {
            if !is_this(call.var.as_ref()) {
                return ValueKind::Unknown;
            }
            own_method_return_kind(
                call.method.as_ref(),
                call.args.as_deref().unwrap_or_default(),
                scope,
                false,
            )
        }
        Node::ExprStaticCall(call) => {
            let keyword = match &call.class {
                Some(Node::Identifier(class)) => text(class.value),
                Some(class @ Node::Name(_)) => single_name_part(Some(class)).map(|part| text(part.value)).unwrap_or(""),
                _ => "",
            };
            if !keyword.eq_ignore_ascii_case("self") && !keyword.eq_ignore_ascii_case("static") {
                return ValueKind::Unknown;
            }
            own_method_return_kind(
                call.call.as_ref(),
                call.args.as_deref().unwrap_or_default(),
                scope,
                true,
            )
        }
        _ => ValueKind::Unknown,
    }
}

/// The native return type of a method the enclosing class declares itself.
fn own_method_return_kind(
    method: Option<&Node<'_>>,
    arguments: &[Node<'_>],
    scope: &Scope<&StmtClass<'_>>,
    is_static: bool,
) -> ValueKind {
    if scope.kind != Kind::Class || is_first_class_callable(arguments) {
        return ValueKind::Unknown;
    }
    let (Some(class), Some(name)) = (scope.class, identifier_name(method)) else {
        return ValueKind::Unknown;
    };
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassMethod(declared) = statement else {
            continue;
        };
        if !identifier_name(declared.name.as_ref()).is_some_and(|declared| declared.eq_ignore_ascii_case(name)) {
            continue;
        }
        if is_static != has_modifier(declared, "static") {
            return ValueKind::Unknown;
        }
        return declared.return_type.as_ref().map_or(ValueKind::Unknown, type_kind);
    }
    ValueKind::Unknown
}

/// Maps `int`, `?int` or `int|null` (and the string forms) to its kind.
fn type_kind(type_node: &Node<'_>) -> ValueKind {
    match type_node {
        Node::Nullable(nullable) => return nullable.expr.as_ref().map_or(ValueKind::Unknown, type_kind),
        Node::Union(union) => {
            let types = union.types.as_deref().unwrap_or_default();
            if types.len() != 2 {
                return ValueKind::Unknown;
            }
            return match types.iter().position(|member| type_name(member) == "null") {
                Some(index) => type_kind(&types[1 - index]),
                None => ValueKind::Unknown,
            };
        }
        _ => {}
    }
    match type_name(type_node).as_str() {
        "int" => ValueKind::Int,
        "string" => ValueKind::String,
        _ => ValueKind::Unknown,
    }
}

fn type_name(type_node: &Node<'_>) -> String {
    match type_node {
        Node::Identifier(identifier) => text(identifier.value).to_lowercase(),
        Node::Name(name) => match name.parts.as_deref().unwrap_or_default() {
            [Node::NamePart(part)] => text(part.value).to_lowercase(),
            _ => String::new(),
        },
        _ => String::new(),
    }
}

/// Reads an int literal as Go's `strconv.ParseInt` with base 0 does once the
/// digit separators are gone.
fn parse_int(literal: &str) -> Option<i64> {
    let literal = literal.replace('_', "");
    let lower = literal.to_ascii_lowercase();
    let (digits, radix) = if let Some(rest) = lower.strip_prefix("0x") {
        (rest, 16)
    } else if let Some(rest) = lower.strip_prefix("0b") {
        (rest, 2)
    } else if let Some(rest) = lower.strip_prefix("0o") {
        (rest, 8)
    } else if lower.len() > 1
        && let Some(rest) = lower.strip_prefix('0')
    {
        (rest, 8)
    } else {
        (lower.as_str(), 10)
    };
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return None;
    }
    i64::from_str_radix(digits, radix).ok()
}

fn call_key(node: &Node<'_>) -> Option<usize> {
    match node {
        Node::ExprMethodCall(call) => Some(&**call as *const _ as usize),
        Node::ExprStaticCall(call) => Some(&**call as *const _ as usize),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::MatchAssertSameExpectedType;
    use rustor_base::testing::assert_rule;

    const TEMPLATE: &str = "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test()\n    {\n        BODY\n    }\n}\n";

    #[test]
    fn applies() {
        let cases = [
            (
                "$this->assertSame('123', $this->getOrderId());\n    }\n\n    private function getOrderId(): int\n    {\n        return 123;",
                "$this->assertSame(123, $this->getOrderId());\n    }\n\n    private function getOrderId(): int\n    {\n        return 123;",
            ),
            (
                "$this->assertSame(123, $this->getOrderId());\n    }\n\n    private function getOrderId(): ?string\n    {\n        return '123';",
                "$this->assertSame('123', $this->getOrderId());\n    }\n\n    private function getOrderId(): ?string\n    {\n        return '123';",
            ),
            (
                "self::assertEquals('7', self::count());\n    }\n\n    private static function count(): int\n    {\n        return 7;",
                "self::assertEquals(7, self::count());\n    }\n\n    private static function count(): int\n    {\n        return 7;",
            ),
            (
                "$this->assertEquals(123, $this->getOrderId());\n    }\n\n    private function getOrderId(): string\n    {\n        return '123';",
                "$this->assertEquals(123, $this->getOrderId());\n    }\n\n    private function getOrderId(): string\n    {\n        return '123';",
            ),
            (
                "$this->assertSame('0123', $this->getOrderId());\n    }\n\n    private function getOrderId(): int\n    {\n        return 123;",
                "$this->assertSame('0123', $this->getOrderId());\n    }\n\n    private function getOrderId(): int\n    {\n        return 123;",
            ),
            (
                "$this->assertSame('123', $this->getOrderId());\n        $this->assertSame(100, $this->getType());\n    }\n\n    /**\n     * @return int\n     */\n    private function getOrderId()\n    {\n        return '123';\n    }\n\n    private function getType(): int|string|null\n    {\n        return null;",
                "$this->assertSame('123', $this->getOrderId());\n        $this->assertSame(100, $this->getType());\n    }\n\n    /**\n     * @return int\n     */\n    private function getOrderId()\n    {\n        return '123';\n    }\n\n    private function getType(): int|string|null\n    {\n        return null;",
            ),
            (
                "$this->assertSame(100, $criteria->getType());",
                "$this->assertSame(100, $criteria->getType());",
            ),
        ];
        for (body, expected) in cases {
            assert_rule(
                &MatchAssertSameExpectedType::default(),
                &TEMPLATE.replacen("BODY", body, 1),
                &TEMPLATE.replacen("BODY", expected, 1),
            );
        }
    }

    #[test]
    fn skips_non_test_class() {
        let source = TEMPLATE.replacen(" extends \\PHPUnit\\Framework\\TestCase", "", 1).replacen(
            "BODY",
            "$this->assertSame('123', $this->getOrderId());\n    }\n\n    private function getOrderId(): int\n    {\n        return 123;",
            1,
        );
        assert_rule(&MatchAssertSameExpectedType::default(), &source, &source);
    }
}
