//! Replaces PHPUnit's isType() constraint, removed in PHPUnit 12, with the
//! type-specific is*() constraint methods.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::{is_first_class_callable, string_value};
use rustor_base::rule::internal::classscope::{Kind, walk_mut};
use rustor_base::rule::internal::phpunit::{
    argument, call_name, call_of, extends_test_case, is_test_case_call, rename_call, wrap_arguments,
};

/// Turns `$this->isType('array')` into `$this->isArray()`.
pub struct AssertIsTypeMethodCall;

impl Rule for AssertIsTypeMethodCall {
    fn name(&self) -> &'static str {
        "assert-is-type-method-call"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        walk_mut(root, &extends_test_case, &mut |node, scope| {
            let in_test_case = scope.kind == Kind::Class && scope.class == Some(true);
            if matches!(node, Node::ExprMethodCall(_) | Node::ExprStaticCall(_))
                && is_test_case_call(node, in_test_case)
            {
                changed |= refactor(context, node);
            }
            true
        });
        changed
    }
}

fn refactor<'a>(context: &FileContext<'a>, call: &mut Node<'a>) -> bool {
    let Some(new_name) = constraint_method(call) else {
        return false;
    };
    rename_call(context.arena, call, new_name);
    let Some(parts) = call_of(call) else {
        return true;
    };
    let (arguments, separators) = wrap_arguments(context.arena, Vec::new(), parts.close_parenthesis_tkn);
    *parts.args = Some(arguments);
    *parts.separator_tkns = Some(separators);
    true
}

/// The is*() method replacing an `isType('...')` call.
fn constraint_method(call: &Node<'_>) -> Option<&'static str> {
    let name = call_name(call)?;
    let arguments = match call {
        Node::ExprMethodCall(typed) => typed.args.as_deref(),
        Node::ExprStaticCall(typed) => typed.args.as_deref(),
        _ => None,
    }
    .unwrap_or_default();
    if !name.eq_ignore_ascii_case("isType") || arguments.len() != 1 || is_first_class_callable(arguments) {
        return None;
    }
    let type_value = string_value(argument(arguments, "type", 0)?.expr.as_ref()?)?;
    Some(match type_value.as_slice() {
        b"array" => "isArray",
        b"bool" | b"boolean" => "isBool",
        b"callable" => "isCallable",
        b"double" | b"float" | b"real" => "isFloat",
        b"integer" | b"int" => "isInt",
        b"iterable" => "isIterable",
        b"null" => "isNull",
        b"numeric" => "isNumeric",
        b"object" => "isObject",
        b"resource" => "isResource",
        b"resource (closed)" => "isClosedResource",
        b"scalar" => "isScalar",
        b"string" => "isString",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::AssertIsTypeMethodCall;
    use rustor_base::testing::assert_rule;

    const RULE: AssertIsTypeMethodCall = AssertIsTypeMethodCall;

    fn test_case(body: &str) -> String {
        format!(
            "<?php\n\nuse PHPUnit\\Framework\\TestCase;\n\nfinal class SomeTest extends TestCase\n{{\n    public function testMethod(): void\n    {{\n        {body}\n    }}\n}}\n"
        )
    }

    #[test]
    fn replaces_a_method_call_with_the_type_specific_constraint() {
        assert_rule(
            &RULE,
            &test_case(r#"$this->assertThat([], $this->isType('array'));"#),
            &test_case(r#"$this->assertThat([], $this->isArray());"#),
        );
    }

    #[test]
    fn maps_type_aliases() {
        assert_rule(
            &RULE,
            &test_case(
                r#"$this->assertThat(1.0, $this->isType('double')); $this->assertThat($closed, $this->isType('resource (closed)'));"#,
            ),
            &test_case(
                r#"$this->assertThat(1.0, $this->isFloat()); $this->assertThat($closed, $this->isClosedResource());"#,
            ),
        );
    }

    #[test]
    fn replaces_a_static_call() {
        assert_rule(
            &RULE,
            &test_case(r#"$this->assertThat(1, self::isType('integer'));"#),
            &test_case(r#"$this->assertThat(1, self::isInt());"#),
        );
    }

    #[test]
    fn skips_a_call_on_another_object() {
        assert_rule(
            &RULE,
            &test_case(r#"$else->isType('string'); $else->isType();"#),
            &test_case(r#"$else->isType('string'); $else->isType();"#),
        );
    }

    #[test]
    fn skips_a_non_string_argument() {
        assert_rule(
            &RULE,
            &test_case(r#"$this->assertThat([], $this->isType(SomeEnum::ONE));"#),
            &test_case(r#"$this->assertThat([], $this->isType(SomeEnum::ONE));"#),
        );
    }

    #[test]
    fn skips_an_unknown_type() {
        assert_rule(
            &RULE,
            &test_case(r#"$this->assertThat([], $this->isType('list'));"#),
            &test_case(r#"$this->assertThat([], $this->isType('list'));"#),
        );
    }

    #[test]
    fn skips_a_class_that_is_no_test_case() {
        assert_rule(
            &RULE,
            r#"<?php final class Service { public function run(): void { $this->isType('array'); } }"#,
            r#"<?php final class Service { public function run(): void { $this->isType('array'); } }"#,
        );
    }
}
