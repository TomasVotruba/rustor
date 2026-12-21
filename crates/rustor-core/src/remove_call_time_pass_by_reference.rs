//! Drops the `&` written in front of a call argument, the call-time
//! pass-by-reference PHP 5.4 turned into a fatal error. Declaration, foreach
//! and assignment references keep their `&`.

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{inspect_mut, set_leading_trivia};

/// Removes the call-time pass-by-reference marker from every call argument.
#[derive(Default)]
pub struct RemoveCallTimePassByReference {
    pub php_version: Option<Version>,
}

impl RemoveCallTimePassByReference {
    pub fn new(php_version: Option<Version>) -> Self {
        RemoveCallTimePassByReference { php_version }
    }
}

impl Rule for RemoveCallTimePassByReference {
    fn name(&self) -> &'static str {
        "remove-call-time-pass-by-reference"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["&"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(5, 4)))
        {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::Argument(argument) = node else {
                return true;
            };
            let (Some(ampersand), Some(expression)) = (argument.ampersand_tkn, argument.expr.as_mut()) else {
                return true;
            };
            // the expression adopts the trivia that stood before the `&`
            set_leading_trivia(context.arena, expression, ampersand.free_floating);
            argument.ampersand_tkn = None;
            changed = true;
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Arena;
    use php_parser::visitor::printer::Printer;
    use php_parser::{Config, parse};

    use super::*;

    /// Call-time pass-by-reference only parses under the php5 grammar, so the
    /// sources are read as PHP 5.6.
    fn apply_and_print(rule: &RemoveCallTimePassByReference, source: &str) -> String {
        let arena = Arena::new();
        let config = Config {
            version: Some(Version::new(5, 6)),
        };
        let result = parse(&arena, source.as_bytes(), config).expect("supported version");
        assert!(result.errors.is_empty(), "parse errors: {:?}", result.errors);
        let mut root = result.root.expect("root node");
        let context = FileContext::new(&arena, &mut root);
        fn print(root: &Node<'_>) -> String {
            let mut printer = Printer::new(Vec::new());
            printer.print(root).expect("print");
            String::from_utf8(printer.into_inner()).expect("utf-8")
        }
        let before = print(&root);
        let changed = rule.apply(&mut root, &context);
        let after = print(&root);
        assert!(changed || before == after, "changed the tree but returned false");
        after
    }

    fn assert_rule(source: &str, expected: &str) {
        let actual = apply_and_print(&RemoveCallTimePassByReference::default(), source);
        assert_eq!(actual, expected, "\nexpected:\n{expected}\n\ngot:\n{actual}");
    }

    #[test]
    fn drops_the_ampersand_of_a_function_call_argument() {
        assert_rule("<?php $length = strlen(&$one);", "<?php $length = strlen($one);");
    }

    #[test]
    fn drops_the_ampersand_of_a_method_call_argument() {
        assert_rule(
            "<?php $result = $this->bar(&$one);",
            "<?php $result = $this->bar($one);",
        );
    }

    #[test]
    fn drops_the_ampersand_of_a_static_call_argument() {
        assert_rule("<?php $result = Foo::bar(&$one);", "<?php $result = Foo::bar($one);");
    }

    #[test]
    fn drops_the_ampersand_of_a_constructor_argument() {
        assert_rule("<?php $thing = new Thing(&$one);", "<?php $thing = new Thing($one);");
    }

    #[test]
    fn drops_every_ampersand_of_a_multi_argument_call() {
        assert_rule("<?php sort(&$first, &$second);", "<?php sort($first, $second);");
    }

    #[test]
    fn keeps_the_plain_arguments_beside_a_referenced_one() {
        assert_rule(
            "<?php replace(&$subject, $search, $replacement);",
            "<?php replace($subject, $search, $replacement);",
        );
    }

    #[test]
    fn drops_the_ampersand_of_a_nested_call_argument() {
        assert_rule(
            "<?php echo trim(strtolower(&$one));",
            "<?php echo trim(strtolower($one));",
        );
    }

    #[test]
    fn drops_the_ampersand_of_a_property_fetch_argument() {
        assert_rule("<?php sort(&$this->items);", "<?php sort($this->items);");
    }

    #[test]
    fn keeps_the_spacing_around_a_padded_argument() {
        assert_rule("<?php strlen( &$one );", "<?php strlen( $one );");
    }

    #[test]
    fn keeps_a_comment_written_before_the_ampersand() {
        assert_rule("<?php strlen(/* by ref */ &$one);", "<?php strlen(/* by ref */ $one);");
    }

    #[test]
    fn leaves_a_declaration_parameter_untouched() {
        assert_rule(
            "<?php function decl(&$byRef) { return $byRef; }",
            "<?php function decl(&$byRef) { return $byRef; }",
        );
    }

    #[test]
    fn leaves_a_method_declaration_parameter_untouched() {
        assert_rule(
            "<?php class Some { public function decl(&$byRef) {} }",
            "<?php class Some { public function decl(&$byRef) {} }",
        );
    }

    #[test]
    fn leaves_a_declaration_parameter_with_a_default_untouched() {
        assert_rule(
            "<?php function decl(array &$rows = array()) {}",
            "<?php function decl(array &$rows = array()) {}",
        );
    }

    #[test]
    fn leaves_a_by_reference_return_declaration_untouched() {
        assert_rule(
            "<?php function &decl() { return $GLOBALS; }",
            "<?php function &decl() { return $GLOBALS; }",
        );
    }

    #[test]
    fn leaves_a_closure_use_by_reference_untouched() {
        assert_rule(
            "<?php $run = function () use (&$total) { $total++; };",
            "<?php $run = function () use (&$total) { $total++; };",
        );
    }

    #[test]
    fn leaves_a_foreach_by_reference_untouched() {
        assert_rule(
            "<?php foreach ($list as &$item) { $item++; }",
            "<?php foreach ($list as &$item) { $item++; }",
        );
    }

    #[test]
    fn leaves_a_foreach_with_a_key_by_reference_untouched() {
        assert_rule(
            "<?php foreach ($list as $key => &$item) { $item++; }",
            "<?php foreach ($list as $key => &$item) { $item++; }",
        );
    }

    #[test]
    fn leaves_a_reference_assignment_untouched() {
        assert_rule("<?php $alias =& $target;", "<?php $alias =& $target;");
    }

    #[test]
    fn leaves_a_bitwise_and_untouched() {
        assert_rule(
            "<?php $mask = flags(&$one) & $other;",
            "<?php $mask = flags($one) & $other;",
        );
    }

    #[test]
    fn leaves_a_call_without_any_reference_untouched() {
        assert_rule("<?php $length = strlen($one);", "<?php $length = strlen($one);");
    }

    #[test]
    fn skips_before_php54() {
        let source = "<?php $length = strlen(&$one);";
        let rule = RemoveCallTimePassByReference::new(Some(Version::new(5, 3)));
        assert_eq!(apply_and_print(&rule, source), source);
    }

    #[test]
    fn applies_from_php54() {
        let rule = RemoveCallTimePassByReference::new(Some(Version::new(5, 4)));
        assert_eq!(
            apply_and_print(&rule, "<?php $length = strlen(&$one);"),
            "<?php $length = strlen($one);"
        );
    }

    /// Reparsing the printed source with the php7 grammar, which rejects
    /// call-time pass-by-reference, proves the ampersand is really gone.
    #[test]
    fn prints_reparsable_source() {
        let source = "<?php sort(&$first, &$second); $obj->bar(&$one); Foo::baz(&$two);";
        let printed = apply_and_print(&RemoveCallTimePassByReference::default(), source);
        let arena = Arena::new();
        let config = Config {
            version: Some(Version::new(7, 4)),
        };
        let result = parse(&arena, printed.as_bytes(), config).expect("supported version");
        assert!(result.errors.is_empty(), "reparse errors: {:?}", result.errors);
    }
}
