//! Adds a `bool` parameter type to an untyped private method parameter when
//! every `$this->method(...)` call passes a boolean literal at that position.
//! Scalar parameter types require PHP 7.0+.

use std::cell::Cell;
use std::rc::Rc;

use php_parser::ast::{Node, StmtClass};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::methodparam::{same_argument_type, type_parameters};
use rustor_base::rule::internal::nodeutil::{is_boolean_constant, text};

/// Types private method parameters passed boolean literals.
#[derive(Default)]
pub struct AddPrivateMethodBoolParamType {
    php_version: Option<Version>,
    treat_classes_as_final: bool,
}

impl AddPrivateMethodBoolParamType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddPrivateMethodBoolParamType {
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
        self.treat_classes_as_final
            && !class.modifiers.iter().flatten().any(|modifier| {
                matches!(modifier, Node::Identifier(identifier) if text(identifier.value).eq_ignore_ascii_case("abstract"))
            })
    }
}

impl Rule for AddPrivateMethodBoolParamType {
    fn name(&self) -> &'static str {
        "add-private-method-bool-param-type"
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
        let inferred = Rc::new(Cell::new(false));
        type_parameters(context.arena, root, &|class| self.treats_as_final(class), &|_| {
            let infer = same_argument_type(classify_boolean_argument);
            let inferred = Rc::clone(&inferred);
            Box::new(move |calls, index| {
                let type_name = infer(calls, index);
                inferred.set(inferred.get() || type_name.is_some());
                type_name
            })
        });
        inferred.get()
    }
}

/// Maps a `true`/`false` literal to `bool`; anything else leaves the parameter
/// untyped.
fn classify_boolean_argument(expr: &Node<'_>) -> Option<String> {
    matches!(expr, Node::ExprConstFetch(fetch) if is_boolean_constant(fetch)).then(|| "bool".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&AddPrivateMethodBoolParamType::default(), source, expected);
    }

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
    fn types_a_bool_parameter_from_a_true_literal_call() {
        check(&call_with("true"), &typed_with("true", "bool "));
    }

    #[test]
    fn types_from_true_and_false_across_calls() {
        check(&two_calls("true", "false"), &two_calls_typed("true", "false", "bool "));
    }

    #[test]
    fn leaves_an_int_literal_to_the_numeric_rule() {
        check(&call_with("1"), &call_with("1"));
    }

    #[test]
    fn leaves_a_variable_argument_untouched() {
        check(&call_with("$value"), &call_with("$value"));
    }

    #[test]
    fn skips_below_php70() {
        let source = call_with("true");
        assert_rule(
            &AddPrivateMethodBoolParamType::new(Some(Version::new(5, 6))),
            &source,
            &source,
        );
    }
}
