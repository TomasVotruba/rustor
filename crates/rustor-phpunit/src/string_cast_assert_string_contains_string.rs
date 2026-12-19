//! Casts the haystack of assertStringContainsString() and
//! assertStringNotContainsString() to a string when it is not one yet: the
//! assert takes a `string`, so a nullable string or a number would be a type
//! error under strict types.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, ExprCastString, IntoNode, Node, Parameter};
use php_parser::token::TokenId;
use php_parser::typescope::{self, Scopes};

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::flow::{Atom, Type, TypeMap};
use rustor_base::rule::internal::nativefunction;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token, set_leading_trivia, token_text};
use rustor_base::rule::internal::phpunit::{call_arguments, call_of, extends_test_case, is_test_case_call};
use rustor_base::rule::internal::tokens;

const ASSERTS: [&str; 2] = ["assertStringContainsString", "assertStringNotContainsString"];

/// Replaces `$this->assertStringContainsString('foo', $value)` with
/// `$this->assertStringContainsString('foo', (string) $value)` when `$value` is
/// proven a nullable string, a number or a string a native function may fail to
/// return. A value of unknown type is left alone.
#[derive(Default)]
pub struct StringCastAssertStringContainsString {
    signatures: Option<Arc<Collector>>,
}

impl StringCastAssertStringContainsString {
    pub fn with_signatures(signatures: Arc<Collector>) -> Self {
        StringCastAssertStringContainsString {
            signatures: Some(signatures),
        }
    }
}

impl Rule for StringCastAssertStringContainsString {
    fn name(&self) -> &'static str {
        "string-cast-assert-string-contains-string"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let types = context.types(root, self.signatures.as_deref());
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if matches!(node, Node::StmtClass(class) if extends_test_case(class)) {
                changed |= refactor_class(arena, node, &types);
            }
            !matches!(node, Node::StmtClass(_))
        });
        changed
    }
}

/// Casts the haystacks of the class's asserts, telling whether any was cast.
fn refactor_class<'a>(arena: &'a Arena, class: &mut Node<'a>, types: &TypeMap) -> bool {
    let targets = targets(class, types);
    if targets.is_empty() {
        return false;
    }
    let mut changed = false;
    inspect_mut(class, &mut |node| {
        if !targets.contains(&call_key(node)) {
            return true;
        }
        let Some(Some(Node::Argument(argument))) = call_of(node)
            .and_then(|parts| parts.args.as_mut())
            .map(|args| args.get_mut(1))
        else {
            return true;
        };
        if let Some(expr) = argument.expr.take() {
            argument.expr = Some(string_cast(arena, expr));
            changed = true;
        }
        true
    });
    changed
}

/// The assert calls whose haystack needs the cast, known by their address.
fn targets(class: &Node<'_>, types: &TypeMap) -> HashSet<usize> {
    let scopes = typescope::collect(class);
    let mut functions: Vec<&Node<'_>> = Vec::new();
    let mut targets = HashSet::new();
    inspect(class, &mut |node| {
        if matches!(
            node,
            Node::StmtClassMethod(_) | Node::ExprClosure(_) | Node::ExprArrowFunction(_)
        ) {
            functions.push(node);
        }
        let Some(arguments) = call_arguments(node, &ASSERTS) else {
            return true;
        };
        if !is_test_case_call(node, true) || arguments.len() < 2 {
            return true;
        }
        let Node::Argument(argument) = &arguments[1] else {
            return true;
        };
        if argument.name.is_some() || argument.variadic_tkn.is_some() {
            return true;
        }
        if let Some(expr) = &argument.expr
            && (is_typed_non_string(expr, types) || is_non_string(expr, &scopes, innermost_function(&functions, expr)))
        {
            targets.insert(call_key(node));
        }
        true
    });
    targets
}

fn call_key(node: &Node<'_>) -> usize {
    match node {
        Node::ExprMethodCall(call) => &**call as *const _ as usize,
        Node::ExprStaticCall(call) => &**call as *const _ as usize,
        _ => 0,
    }
}

/// Whether a call or a read may give a scalar that is no string, or null, by its native type.
fn is_typed_non_string(expr: &Node<'_>, types: &TypeMap) -> bool {
    if !matches!(
        expr,
        Node::ExprVariable(_)
            | Node::ExprPropertyFetch(_)
            | Node::ExprStaticPropertyFetch(_)
            | Node::ExprMethodCall(_)
            | Node::ExprStaticCall(_)
            | Node::ExprFunctionCall(_)
    ) {
        return false;
    }
    let may_miss = |known: &Type| {
        !known.is_never()
            && !known.is(&Atom::String)
            && known.atoms().iter().all(|atom| {
                matches!(
                    atom,
                    Atom::Null | Atom::True | Atom::False | Atom::Int | Atom::Float | Atom::String
                )
            })
    };
    match types.get(expr) {
        Some(known) => may_miss(known),
        // the pass leaves out a call repeated in the body, as a check may narrow it
        None => nativefunction::union_return_type(expr)
            .and_then(Type::parse)
            .is_some_and(|known| may_miss(&known)),
    }
}

/// Whether a value is proven a number, a bool, or a nullable scalar parameter
/// that is never reassigned.
fn is_non_string(expr: &Node<'_>, scopes: &Scopes<'_, '_>, function: Option<&Node<'_>>) -> bool {
    let variable = match expr {
        Node::ScalarLnumber(_) | Node::ScalarDnumber(_) => return true,
        Node::ExprVariable(variable) => variable,
        _ => return false,
    };
    if let Some(type_name) = scopes.resolve_value(expr, variable.position.as_ref()) {
        return matches!(type_name.to_ascii_lowercase().as_str(), "int" | "float" | "bool");
    }
    let Some(function) = function else {
        return false;
    };
    let Some(Node::Identifier(name)) = &variable.name else {
        return false;
    };
    let name = name.value.unwrap_or_default();
    let Some(parameter) = find_parameter(function, name) else {
        return false;
    };
    if parameter.ampersand_tkn.is_some() || parameter.variadic_tkn.is_some() {
        return false;
    }
    let Some(Node::Nullable(nullable)) = &parameter.r#type else {
        return false;
    };
    let type_name = nullable
        .expr
        .as_ref()
        .map(token_text)
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(type_name.as_str(), "string" | "int" | "float" | "bool") && !is_written(function, name)
}

/// The last function-like collected so far that contains expr: the walk
/// visits outer functions first.
fn innermost_function<'t, 'a>(functions: &[&'t Node<'a>], expr: &Node<'_>) -> Option<&'t Node<'a>> {
    let expr_position = expr.position()?;
    functions.iter().rev().copied().find(|function| {
        function.position().is_some_and(|position| {
            position.start_pos <= expr_position.start_pos && expr_position.end_pos <= position.end_pos
        })
    })
}

fn find_parameter<'t, 'a>(function: &'t Node<'a>, name: &[u8]) -> Option<&'t Parameter<'a>> {
    let parameters = match function {
        Node::StmtClassMethod(typed) => typed.params.as_deref(),
        Node::ExprClosure(typed) => typed.params.as_deref(),
        Node::ExprArrowFunction(typed) => typed.params.as_deref(),
        _ => None,
    };
    parameters
        .unwrap_or_default()
        .iter()
        .find_map(|parameter| match parameter {
            Node::Parameter(parameter) if is_variable_named(parameter.var.as_ref(), name) => Some(&**parameter),
            _ => None,
        })
}

/// Whether a function assigns the variable anywhere: a plain or compound
/// assignment, a reference, a foreach target or a list() item.
fn is_written(function: &Node<'_>, name: &[u8]) -> bool {
    let list_name = String::from_utf8_lossy(name);
    let mut written = false;
    inspect(function, &mut |node| {
        match node {
            Node::StmtForeach(foreach) => {
                written = written
                    || is_variable_named(foreach.var.as_ref(), name)
                    || is_variable_named(foreach.key.as_ref(), name);
            }
            Node::ExprList(_) => written = written || token_text(node).contains(&*list_name),
            _ => {
                if is_variable_named(assign_target(node), name) {
                    written = true;
                }
            }
        }
        !written
    });
    written
}

/// The variable of any assignment node, plain or compound.
fn assign_target<'t, 'a>(node: &'t Node<'a>) -> Option<&'t Node<'a>> {
    match node {
        Node::ExprAssign(typed) => typed.var.as_ref(),
        Node::ExprAssignReference(typed) => typed.var.as_ref(),
        Node::ExprAssignBitwiseAnd(typed) => typed.var.as_ref(),
        Node::ExprAssignBitwiseOr(typed) => typed.var.as_ref(),
        Node::ExprAssignBitwiseXor(typed) => typed.var.as_ref(),
        Node::ExprAssignCoalesce(typed) => typed.var.as_ref(),
        Node::ExprAssignConcat(typed) => typed.var.as_ref(),
        Node::ExprAssignDiv(typed) => typed.var.as_ref(),
        Node::ExprAssignMinus(typed) => typed.var.as_ref(),
        Node::ExprAssignMod(typed) => typed.var.as_ref(),
        Node::ExprAssignMul(typed) => typed.var.as_ref(),
        Node::ExprAssignPlus(typed) => typed.var.as_ref(),
        Node::ExprAssignPow(typed) => typed.var.as_ref(),
        Node::ExprAssignShiftLeft(typed) => typed.var.as_ref(),
        Node::ExprAssignShiftRight(typed) => typed.var.as_ref(),
        _ => None,
    }
}

fn is_variable_named(node: Option<&Node<'_>>, name: &[u8]) -> bool {
    match node {
        Some(Node::ExprVariable(variable)) => matches!(&variable.name, Some(Node::Identifier(identifier))
            if identifier.value == Some(name)),
        _ => false,
    }
}

/// Wraps expr in `(string) `, the cast taking over expr's leading trivia.
fn string_cast<'a>(arena: &'a Arena, mut expr: Node<'a>) -> Node<'a> {
    let mut cast_token = tokens::token(arena, TokenId::T_STRING_CAST, "(string)");
    if let Some(leading) = leading_token(&expr) {
        cast_token = tokens::with_trivia(arena, cast_token, leading.free_floating);
        set_leading_trivia(arena, &mut expr, tokens::whitespace(arena, " "));
    }
    ExprCastString {
        cast_tkn: Some(cast_token),
        expr: Some(expr),
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::StringCastAssertStringContainsString;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::{assert_rule, with_root};

    #[test]
    fn casts_a_nullable_string_parameter() {
        assert_rule(
            &StringCastAssertStringContainsString::default(),
            "<?php\nclass SomeTest extends TestCase\n{\n    public function testSomething(?string $value)\n    {\n        $this->assertStringContainsString('foo', $value);\n    }\n}",
            "<?php\nclass SomeTest extends TestCase\n{\n    public function testSomething(?string $value)\n    {\n        $this->assertStringContainsString('foo', (string) $value);\n    }\n}",
        );
    }

    #[test]
    fn casts_an_int_parameter_in_the_not_contains_assert() {
        assert_rule(
            &StringCastAssertStringContainsString::default(),
            "<?php\nclass SomeTest extends TestCase\n{\n    public function testSomething(int $value)\n    {\n        self::assertStringNotContainsString('foo', $value);\n    }\n}",
            "<?php\nclass SomeTest extends TestCase\n{\n    public function testSomething(int $value)\n    {\n        self::assertStringNotContainsString('foo', (string) $value);\n    }\n}",
        );
    }

    #[test]
    fn skips_a_known_string() {
        let source = "<?php\nclass SkipKnownString extends TestCase\n{\n    public function testSomething(string $value)\n    {\n        $this->assertStringContainsString('foo', $value);\n    }\n}";
        assert_rule(&StringCastAssertStringContainsString::default(), source, source);
    }

    #[test]
    fn skips_a_value_of_unknown_type() {
        let source = "<?php\nclass SomeTest extends TestCase\n{\n    public function testSomething($value)\n    {\n        $this->assertStringContainsString('foo', $value->name());\n        $this->assertStringContainsString('foo', $value);\n    }\n}";
        assert_rule(&StringCastAssertStringContainsString::default(), source, source);
    }

    #[test]
    fn skips_a_reassigned_nullable_parameter() {
        let source = "<?php\nclass SomeTest extends TestCase\n{\n    public function testSomething(?string $value)\n    {\n        $value = $this->load();\n        $this->assertStringContainsString('foo', $value);\n    }\n}";
        assert_rule(&StringCastAssertStringContainsString::default(), source, source);
    }

    #[test]
    fn skips_a_class_that_is_not_a_test_case() {
        let source = "<?php\nclass SomeService\n{\n    public function run(?string $value)\n    {\n        $this->assertStringContainsString('foo', $value);\n    }\n}";
        assert_rule(&StringCastAssertStringContainsString::default(), source, source);
    }

    #[test]
    fn casts_a_string_a_native_function_may_fail_to_return() {
        assert_rule(
            &StringCastAssertStringContainsString::default(),
            "<?php\nclass SomeTest extends TestCase\n{\n    public function testSomething()\n    {\n        $html = ob_get_clean();\n        $this->assertStringContainsString('foo', $html);\n        $this->assertStringContainsString('foo', file_get_contents('a.txt'));\n        $this->assertStringNotContainsString('bar', file_get_contents('a.txt'), 'message');\n    }\n}",
            "<?php\nclass SomeTest extends TestCase\n{\n    public function testSomething()\n    {\n        $html = ob_get_clean();\n        $this->assertStringContainsString('foo', (string) $html);\n        $this->assertStringContainsString('foo', (string) file_get_contents('a.txt'));\n        $this->assertStringNotContainsString('bar', (string) file_get_contents('a.txt'), 'message');\n    }\n}",
        );
    }

    #[test]
    fn casts_a_call_to_a_nullable_string_method() {
        let source = "<?php\nclass Response\n{\n    public function url(): ?string {}\n    public function body(): string {}\n}\nclass SomeTest extends TestCase\n{\n    public function testSomething(Response $response)\n    {\n        $this->assertStringContainsString('foo', $response->url());\n        $this->assertStringContainsString('foo', $response->body());\n    }\n}";
        let mut signatures = Collector::new();
        with_root(source, |_, root| signatures.collect(root));
        assert_rule(
            &StringCastAssertStringContainsString::with_signatures(Arc::new(signatures)),
            source,
            &source.replace("$response->url()", "(string) $response->url()"),
        );
    }

    #[test]
    fn skips_a_string_checked_for_failure_and_a_possible_array() {
        let source = "<?php\nclass SomeTest extends TestCase\n{\n    public function testSomething($value)\n    {\n        $html = ob_get_clean();\n        if ($html === false) {\n            return;\n        }\n        $this->assertStringContainsString('foo', $html);\n        $this->assertStringContainsString('foo', str_replace('a', 'b', $value));\n    }\n}";
        assert_rule(&StringCastAssertStringContainsString::default(), source, source);
    }
}
