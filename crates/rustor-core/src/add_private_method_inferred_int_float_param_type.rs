//! Adds an `int` or `float` parameter type to an untyped private method
//! parameter when every `$this->method(...)` call traces its argument through
//! scope to that type. Scalar parameter types require PHP 7.0+.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass};
use php_parser::version::Version;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::inferparam;
use rustor_base::rule::internal::methodparam::type_parameters;
use rustor_base::rule::internal::nodeutil::text;

/// Types int or float private method parameters traced through scope.
#[derive(Default)]
pub struct AddPrivateMethodInferredIntFloatParamType {
    php_version: Option<Version>,
    treat_classes_as_final: bool,
    signatures: Option<Arc<Collector>>,
}

impl AddPrivateMethodInferredIntFloatParamType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddPrivateMethodInferredIntFloatParamType {
            php_version,
            treat_classes_as_final: false,
            signatures: None,
        }
    }

    /// Reads the native return types of project functions from the signatures.
    pub fn with_signatures(mut self, signatures: Arc<Collector>) -> Self {
        self.signatures = Some(signatures);
        self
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

impl Rule for AddPrivateMethodInferredIntFloatParamType {
    fn name(&self) -> &'static str {
        "add-private-method-inferred-int-float-param-type"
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
        type_parameters(context.arena, root, &|class| self.treats_as_final(class), &|class| {
            let infer = inferparam::inferrer(class, self.signatures.clone(), |type_name| {
                type_name == "int" || type_name == "float"
            });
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

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&AddPrivateMethodInferredIntFloatParamType::default(), source, expected);
    }

    #[test]
    fn types_an_int_parameter_from_a_variable_assigned_an_int() {
        check(
            r"<?php
class Repository
{
    public function run()
    {
        $action = 1000;
        $this->handle($action);
    }

    private function handle($value)
    {
        return $value;
    }
}",
            r"<?php
class Repository
{
    public function run()
    {
        $action = 1000;
        $this->handle($action);
    }

    private function handle(int $value)
    {
        return $value;
    }
}",
        );
    }

    #[test]
    fn types_a_float_parameter_from_a_mixed_int_and_float_arithmetic() {
        check(
            r"<?php
class Repository
{
    public function run(int $count)
    {
        $this->handle($count * 1.5);
    }

    private function handle($value)
    {
        return $value;
    }
}",
            r"<?php
class Repository
{
    public function run(int $count)
    {
        $this->handle($count * 1.5);
    }

    private function handle(float $value)
    {
        return $value;
    }
}",
        );
    }

    #[test]
    fn leaves_a_string_resolving_argument_to_the_string_rule() {
        let source = r"<?php
class Repository
{
    public function run()
    {
        $label = 'total';
        $this->handle($label);
    }

    private function handle($value)
    {
        return $value;
    }
}";
        check(source, source);
    }

    #[test]
    fn skips_below_php70() {
        let source = r"<?php
class Repository
{
    public function run()
    {
        $action = 1000;
        $this->handle($action);
    }

    private function handle($value)
    {
        return $value;
    }
}";
        assert_rule(
            &AddPrivateMethodInferredIntFloatParamType::new(Some(Version::new(5, 6))),
            source,
            source,
        );
    }
}
