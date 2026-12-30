//! Skips a test with skipOnWindows(), skipOnMac() or skipOnLinux() instead of
//! a PHP_OS_FAMILY check - port of Rector's SkipOsFamilyToSkipOnOsRector.

use php_parser::ast::{ExprMethodCall, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::{positional_arguments, string_value};
use rustor_base::rule::internal::funccall::is_constant;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::pest::{is_rooted_in_test_call, method_call_named, rename_method};

/// Turns `it(...)->skip(PHP_OS_FAMILY === 'Windows')` into `it(...)->skipOnWindows()`.
pub struct PestSkipOsFamilyToSkipOnOs;

impl Rule for PestSkipOsFamilyToSkipOnOs {
    fn name(&self) -> &'static str {
        "pest-skip-os-family-to-skip-on-os"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let method = method_call_named(node, &["skip"]).and_then(skip_method);
            if let Some(method) = method
                && let Node::ExprMethodCall(call) = node
            {
                call.args = None;
                call.separator_tkns = None;
                rename_method(context.arena, call, method);
                changed = true;
            }
            true
        });
        changed
    }
}

fn skip_method(call: &ExprMethodCall<'_>) -> Option<&'static str> {
    if !is_rooted_in_test_call(call.var.as_ref()?) {
        return None;
    }
    // a custom message would be lost, skipOn*() has its own
    let arguments = positional_arguments(call.args.as_deref()?)?;
    let [condition] = arguments[..] else {
        return None;
    };
    let (left, right) = match condition.expr.as_ref()? {
        Node::ExprBinaryIdentical(binary) => (binary.left.as_ref()?, binary.right.as_ref()?),
        Node::ExprBinaryEqual(binary) => (binary.left.as_ref()?, binary.right.as_ref()?),
        _ => return None,
    };
    let os_family = if is_constant(left, "PHP_OS_FAMILY") {
        string_value(right)?
    } else if is_constant(right, "PHP_OS_FAMILY") {
        string_value(left)?
    } else {
        return None;
    };
    match os_family.as_slice() {
        b"Windows" => Some("skipOnWindows"),
        b"Darwin" => Some("skipOnMac"),
        b"Linux" => Some("skipOnLinux"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::PestSkipOsFamilyToSkipOnOs;
    use rustor_base::testing::assert_rule;

    #[test]
    fn skips_on_the_os() {
        assert_rule(
            &PestSkipOsFamilyToSkipOnOs,
            r"<?php
it('works', function () {
})->skip(PHP_OS_FAMILY === 'Windows');
test('works on mac', function () {
})->group('unit')->skip('Darwin' === PHP_OS_FAMILY);
it('works on linux', function () {
})->skip(\PHP_OS_FAMILY == 'Linux')->group('unit');",
            r"<?php
it('works', function () {
})->skipOnWindows();
test('works on mac', function () {
})->group('unit')->skipOnMac();
it('works on linux', function () {
})->skipOnLinux()->group('unit');",
        );
    }

    #[test]
    fn leaves_other_skips_untouched() {
        let source = "<?php
it('works')->skip(PHP_OS_FAMILY === 'Windows', 'Symlinks need admin rights');
$builder->skip(PHP_OS_FAMILY === 'Windows');
it('runs only on windows')->skip(PHP_OS_FAMILY !== 'Windows');
it('works on bsd')->skip(PHP_OS_FAMILY === 'BSD');
it('works on nt')->skip(PHP_OS === 'WINNT');";
        assert_rule(&PestSkipOsFamilyToSkipOnOs, source, source);
    }
}
