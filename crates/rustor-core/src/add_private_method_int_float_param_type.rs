//! Adds an `int` or `float` parameter type to an untyped private method
//! parameter when every `$this->method(...)` call passes a numeric literal of
//! the same kind at that position, or the nullable form when the other calls
//! pass `null`. Scalar parameter types require PHP 7.0+, nullable ones 7.1+.

use std::cell::Cell;
use std::rc::Rc;

use php_parser::ast::{Node, StmtClass};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::is_constant;
use rustor_base::rule::internal::methodparam::{Call, type_parameters};
use rustor_base::rule::internal::nodeutil::text;

/// Types private method parameters passed int or float literals.
#[derive(Default)]
pub struct AddPrivateMethodIntFloatParamType {
    php_version: Option<Version>,
    treat_classes_as_final: bool,
}

impl AddPrivateMethodIntFloatParamType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddPrivateMethodIntFloatParamType {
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

impl Rule for AddPrivateMethodIntFloatParamType {
    fn name(&self) -> &'static str {
        "add-private-method-int-float-param-type"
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
        let allows_nullable = self
            .php_version
            .is_none_or(|version| !version.less(&Version::new(7, 1)));
        let inferred = Rc::new(Cell::new(false));
        type_parameters(context.arena, root, &|class| self.treats_as_final(class), &|_| {
            let inferred = Rc::clone(&inferred);
            Box::new(move |calls, index| {
                let type_name = infer_numeric_type(calls, index, allows_nullable);
                inferred.set(inferred.get() || type_name.is_some());
                type_name
            })
        });
        inferred.get()
    }
}

/// The numeric type every call passes at the position: `int` or `float` when
/// all calls agree, or `?int`/`?float` when the rest pass a `null` literal. A
/// position only ever passed `null` is left alone.
fn infer_numeric_type(calls: &[Call<'_, '_>], index: usize, allows_nullable: bool) -> Option<String> {
    let mut inferred = "";
    let mut passes_null = false;
    for call in calls {
        let Some(Node::Argument(argument)) = call.args.get(index) else {
            return None;
        };
        let expr = argument.expr.as_ref()?;
        if is_constant(expr, "null") {
            passes_null = true;
            continue;
        }
        let type_name = classify_numeric_argument(expr)?;
        if !inferred.is_empty() && inferred != type_name {
            return None;
        }
        inferred = type_name;
    }
    if inferred.is_empty() || (passes_null && !allows_nullable) {
        return None;
    }
    Some(if passes_null {
        format!("?{inferred}")
    } else {
        inferred.to_string()
    })
}

/// Maps an int literal to `int` and a float literal to `float`.
fn classify_numeric_argument(expr: &Node<'_>) -> Option<&'static str> {
    match expr {
        Node::ScalarLnumber(_) => Some("int"),
        Node::ScalarDnumber(_) => Some("float"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&AddPrivateMethodIntFloatParamType::default(), source, expected);
    }

    fn three_calls(first: &str, second: &str, third: &str) -> String {
        format!(
            "<?php\nclass Repository\n{{\n    public function run()\n    {{\n        $this->handle({first});\n        $this->handle({second});\n        $this->handle({third});\n    }}\n\n    private function handle($value)\n    {{\n        return $value;\n    }}\n}}"
        )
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
    fn types_an_int_parameter_from_an_int_literal_call() {
        check(&call_with("5"), &typed_with("5", "int "));
    }

    #[test]
    fn types_a_float_parameter_from_a_float_literal_call() {
        check(&call_with("3.14"), &typed_with("3.14", "float "));
    }

    #[test]
    fn types_from_consistent_int_literals_across_calls() {
        check(&two_calls("1", "2"), &two_calls_typed("1", "2", "int "));
    }

    #[test]
    fn leaves_a_parameter_untyped_when_int_and_float_mix() {
        check(&two_calls("1", "2.5"), &two_calls("1", "2.5"));
    }

    #[test]
    fn types_a_nullable_int_when_the_other_calls_pass_null() {
        check(&two_calls("5", "null"), &two_calls_typed("5", "null", "?int "));
    }

    #[test]
    fn types_a_nullable_float_when_the_other_calls_pass_null() {
        check(&two_calls("NULL", "2.5"), &two_calls_typed("NULL", "2.5", "?float "));
    }

    #[test]
    fn leaves_a_parameter_only_ever_passed_null_untouched() {
        check(&two_calls("null", "null"), &two_calls("null", "null"));
    }

    #[test]
    fn leaves_a_parameter_untouched_when_null_joins_an_int_and_float_mix() {
        check(&three_calls("1", "null", "2.5"), &three_calls("1", "null", "2.5"));
    }

    #[test]
    fn leaves_a_string_literal_to_the_string_rule() {
        check(&call_with("'yes'"), &call_with("'yes'"));
    }

    #[test]
    fn leaves_a_variable_argument_untouched() {
        check(&call_with("$value"), &call_with("$value"));
    }

    #[test]
    fn skips_nullable_below_php71() {
        let source = two_calls("5", "null");
        assert_rule(
            &AddPrivateMethodIntFloatParamType::new(Some(Version::new(7, 0))),
            &source,
            &source,
        );
    }

    #[test]
    fn skips_below_php70() {
        let source = call_with("5");
        assert_rule(
            &AddPrivateMethodIntFloatParamType::new(Some(Version::new(5, 6))),
            &source,
            &source,
        );
    }
}
