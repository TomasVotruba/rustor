//! Moves the delta, canonicalize and ignore-case flags of assertEquals() and
//! assertNotEquals(), deprecated in PHPUnit 8, onto the dedicated assertions.

use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::{is_constant, plain_string};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::phpunit::{TestClasses, call_name, call_of, call_positional_arguments, rename_call};

const MESSAGE_INDEX: usize = 2;
const DELTA_INDEX: usize = 3;
const FLAGS: [(usize, &str); 2] = [(5, "Canonicalizing"), (6, "IgnoringCase")];

/// Rewrites `$this->assertEquals($expected, $actual, 'message', 5.0)` to
/// `$this->assertEqualsWithDelta($expected, $actual, 5.0, 'message')`, and the
/// canonicalize and ignore-case flags to their own assertions; default flags
/// and the max depth just go. A call setting more than one flag, or a flag
/// that is not a literal bool, is left alone.
#[derive(Default)]
pub struct AssertEqualsParameterToSpecificMethodsType {
    class_registry: Option<Arc<Registry>>,
}

impl AssertEqualsParameterToSpecificMethodsType {
    /// Judges test cases by the project-wide class hierarchy.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for AssertEqualsParameterToSpecificMethodsType {
    fn name(&self) -> &'static str {
        "assert-equals-parameter-to-specific-methods-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let calls = TestClasses::with_class_registry(root, self.class_registry.as_deref()).calls(root);
        if calls.is_empty() {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if calls.contains(node) {
                changed |= refactor(context, node);
            }
            true
        });
        changed
    }
}

/// Whether the call changed.
fn refactor<'a>(context: &FileContext<'a>, call: &mut Node<'a>) -> bool {
    let prefix = match call_name(call).map(str::to_lowercase).as_deref() {
        Some("assertequals") => "assertEquals",
        Some("assertnotequals") => "assertNotEquals",
        _ => return false,
    };
    let Some((suffix, kept)) = plan(call) else {
        return false;
    };
    if !suffix.is_empty() {
        rename_call(context.arena, call, &format!("{prefix}{suffix}"));
    }
    let Some(parts) = call_of(call) else {
        return true;
    };
    let Some(arguments) = parts.args.as_mut() else {
        return true;
    };
    let mut old: std::vec::Vec<Option<Node<'a>>> = arguments.drain(..).map(Some).collect();
    for index in &kept {
        if let Some(argument) = old.get_mut(*index).and_then(Option::take) {
            arguments.push(argument);
        }
    }
    if let Some(separators) = parts.separator_tkns.as_mut() {
        separators.truncate(kept.len() - 1);
    }
    true
}

/// The method suffix and the indexes of the arguments to keep, in order.
fn plan(call: &Node<'_>) -> Option<(&'static str, std::vec::Vec<usize>)> {
    let arguments = call_positional_arguments(call)?;
    if arguments.len() <= DELTA_INDEX {
        return None;
    }
    let expr = |index: usize| arguments[index].expr.as_ref();
    let mut suffix = "";
    let has_delta = !expr(DELTA_INDEX).is_some_and(is_zero);
    if has_delta {
        suffix = "WithDelta";
    }
    for (index, flag_suffix) in FLAGS {
        if index >= arguments.len() {
            continue;
        }
        let flag = expr(index);
        if flag.is_some_and(|flag| is_constant(flag, "false")) {
            continue;
        }
        if flag.is_some_and(|flag| is_constant(flag, "true")) && suffix.is_empty() {
            suffix = flag_suffix;
            continue;
        }
        return None;
    }

    let mut kept = vec![0, 1];
    if has_delta {
        kept.push(DELTA_INDEX);
    }
    if suffix.is_empty() || !expr(MESSAGE_INDEX).is_some_and(is_empty_string) {
        kept.push(MESSAGE_INDEX);
    }
    Some((suffix, kept))
}

fn is_zero(expr: &Node<'_>) -> bool {
    match expr {
        Node::ScalarLnumber(number) => text(number.value) == "0",
        Node::ScalarDnumber(number) => {
            let value = text(number.value);
            value
                .trim_matches(|character| character == '0' || character == '.')
                .is_empty()
                && value.contains('0')
        }
        _ => false,
    }
}

fn is_empty_string(expr: &Node<'_>) -> bool {
    plain_string(expr) == Some("")
}

#[cfg(test)]
mod tests {
    use super::AssertEqualsParameterToSpecificMethodsType;
    use rustor_base::testing::assert_rule;

    fn rule() -> AssertEqualsParameterToSpecificMethodsType {
        AssertEqualsParameterToSpecificMethodsType::default()
    }

    #[test]
    fn moves_a_delta_onto_assertequalswithdelta() {
        assert_rule(
            &rule(),
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($value)
    {
        $this->assertEquals('string', $value, 'message', 5.0);
        $this->assertEquals('string', $value, '', 5.0);
        $this->assertNotEquals('string', $value, '', 5.0);
    }
}"#,
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($value)
    {
        $this->assertEqualsWithDelta('string', $value, 5.0, 'message');
        $this->assertEqualsWithDelta('string', $value, 5.0);
        $this->assertNotEqualsWithDelta('string', $value, 5.0);
    }
}"#,
        );
    }

    #[test]
    fn drops_default_flags_and_the_max_depth() {
        assert_rule(
            &rule(),
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($value)
    {
        $this->assertEquals('string', $value, 'message', 0.0);
        $this->assertEquals('string', $value, 'message', 0.0, 20, false, false);
    }
}"#,
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($value)
    {
        $this->assertEquals('string', $value, 'message');
        $this->assertEquals('string', $value, 'message');
    }
}"#,
        );
    }

    #[test]
    fn moves_canonicalize_and_ignore_case_onto_their_assertions() {
        assert_rule(
            &rule(),
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($value)
    {
        $this->assertEquals('string', $value, 'message', 0.0, 10, true);
        $this->assertEquals('string', $value, '', 0.0, 10, false, true);
    }
}"#,
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($value)
    {
        $this->assertEqualsCanonicalizing('string', $value, 'message');
        $this->assertEqualsIgnoringCase('string', $value);
    }
}"#,
        );
    }

    #[test]
    fn leaves_combined_or_unreadable_flags_untouched() {
        assert_rule(
            &rule(),
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($value, $flag)
    {
        $this->assertEquals('string', $value, '', 1.0, 10, true);
        $this->assertEquals('string', $value, '', 0.0, 10, true, true);
        $this->assertEquals('string', $value, '', 0.0, 10, $flag);
    }
}"#,
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($value, $flag)
    {
        $this->assertEquals('string', $value, '', 1.0, 10, true);
        $this->assertEquals('string', $value, '', 0.0, 10, true, true);
        $this->assertEquals('string', $value, '', 0.0, 10, $flag);
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_plain_call_untouched() {
        assert_rule(
            &rule(),
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($value)
    {
        $this->assertEquals('string', $value, 'message');
    }
}"#,
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($value)
    {
        $this->assertEquals('string', $value, 'message');
    }
}"#,
        );
    }
}
