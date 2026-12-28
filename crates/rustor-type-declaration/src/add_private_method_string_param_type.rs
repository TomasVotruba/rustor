//! Adds a `string` parameter type to an untyped private method parameter when
//! every `$this->method(...)` call in the same class passes a string literal
//! at that position. Scalar parameter types require PHP 7.0+.

use std::cell::Cell;
use std::rc::Rc;

use php_parser::ast::{Node, StmtClass};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::methodparam::{same_argument_type, type_parameters};
use rustor_base::rule::internal::nodeutil::has_modifier_in;

/// Types private method parameters passed string literals.
#[derive(Default)]
pub struct AddPrivateMethodStringParamType {
    php_version: Option<Version>,
    treat_classes_as_final: bool,
}

impl AddPrivateMethodStringParamType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddPrivateMethodStringParamType {
            php_version,
            treat_classes_as_final: false,
        }
    }

    /// Honours Rector's treatClassesAsFinal(): every class that is not
    /// abstract counts as final.
    pub fn treat_classes_as_final(&mut self) {
        self.treat_classes_as_final = true;
    }

    fn treats_as_final(&self, class: &StmtClass<'_>) -> bool {
        self.treat_classes_as_final && !has_modifier_in(class.modifiers.as_deref(), "abstract")
    }
}

impl Rule for AddPrivateMethodStringParamType {
    fn name(&self) -> &'static str {
        "add-private-method-string-param-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["private", "protected"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let changed = Rc::new(Cell::new(false));
        type_parameters(context.arena, root, &|class| self.treats_as_final(class), &|_| {
            let inner = same_argument_type(classify_string_argument);
            let changed = Rc::clone(&changed);
            Box::new(move |calls, index| {
                let inferred = inner(calls, index);
                changed.set(changed.get() || inferred.is_some());
                inferred
            })
        });
        changed.get()
    }
}

/// Maps a string literal to `string`; anything else leaves the parameter untyped.
fn classify_string_argument(expr: &Node<'_>) -> Option<String> {
    matches!(expr, Node::ScalarString(_)).then(|| "string".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn call_with(argument: &str) -> String {
        format!(
            "<?php\nclass Repository\n{{\n    public function run()\n    {{\n        $this->handle({argument});\n    }}\n\n    private function handle($value)\n    {{\n        return $value;\n    }}\n}}"
        )
    }

    fn typed_with(argument: &str, type_prefix: &str) -> String {
        format!(
            "<?php\nclass Repository\n{{\n    public function run()\n    {{\n        $this->handle({argument});\n    }}\n\n    private function handle({type_prefix}$value)\n    {{\n        return $value;\n    }}\n}}"
        )
    }

    fn two_calls(first: &str, second: &str) -> String {
        format!(
            "<?php\nclass Repository\n{{\n    public function run()\n    {{\n        $this->handle({first});\n        $this->handle({second});\n    }}\n\n    private function handle($value)\n    {{\n        return $value;\n    }}\n}}"
        )
    }

    fn two_calls_typed(first: &str, second: &str, type_prefix: &str) -> String {
        format!(
            "<?php\nclass Repository\n{{\n    public function run()\n    {{\n        $this->handle({first});\n        $this->handle({second});\n    }}\n\n    private function handle({type_prefix}$value)\n    {{\n        return $value;\n    }}\n}}"
        )
    }

    #[test]
    fn types_a_string_parameter_from_a_string_literal_call() {
        assert_rule(
            &AddPrivateMethodStringParamType::default(),
            &call_with("'total'"),
            &typed_with("'total'", "string "),
        );
    }

    #[test]
    fn types_from_consistent_string_literals_across_calls() {
        assert_rule(
            &AddPrivateMethodStringParamType::default(),
            &two_calls("'a'", "'b'"),
            &two_calls_typed("'a'", "'b'", "string "),
        );
    }

    #[test]
    fn leaves_an_int_literal_to_the_numeric_rule() {
        assert_rule(
            &AddPrivateMethodStringParamType::default(),
            &call_with("5"),
            &call_with("5"),
        );
    }

    #[test]
    fn leaves_a_variable_argument_untouched() {
        assert_rule(
            &AddPrivateMethodStringParamType::default(),
            &call_with("$value"),
            &call_with("$value"),
        );
    }

    #[test]
    fn skips_below_php70() {
        let source = call_with("'total'");
        assert_rule(
            &AddPrivateMethodStringParamType::new(Some(Version::new(5, 6))),
            &source,
            &source,
        );
    }

    #[test]
    fn leaves_a_method_named_in_a_callable() {
        for callable in [
            "[$this, 'Handle']",
            "[self::class, 'handle']",
            "'self::handle'",
            "self::class . '::handle'",
        ] {
            let map = format!(
                "    public function map(array $items)\n    {{\n        return array_map({callable}, $items);\n    }}\n"
            );
            let source = call_with("'total'").replace("    private", &format!("{map}\n    private"));
            assert_rule(&AddPrivateMethodStringParamType::default(), &source, &source);
        }
    }
}
