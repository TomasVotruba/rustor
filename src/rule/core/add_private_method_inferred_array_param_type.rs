//! Adds an `array` parameter type to an untyped private method parameter when
//! every `$this->method(...)` call traces its argument through scope to
//! `array`. The `array` type hint requires PHP 5.1+.

use php_parser::ast::{Node, StmtClass};
use php_parser::version::Version;

use crate::rector::{FileContext, Rule};
use crate::rule::internal::inferparam;
use crate::rule::internal::methodparam::type_parameters;
use crate::rule::internal::nodeutil::text;

/// Types array private method parameters traced through scope.
#[derive(Default)]
pub struct AddPrivateMethodInferredArrayParamType {
    php_version: Option<Version>,
    treat_classes_as_final: bool,
}

impl AddPrivateMethodInferredArrayParamType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddPrivateMethodInferredArrayParamType {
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

impl Rule for AddPrivateMethodInferredArrayParamType {
    fn name(&self) -> &'static str {
        "add-private-method-inferred-array-param-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(5, 1)))
        {
            return true;
        }
        type_parameters(context.arena, root, &|class| self.treats_as_final(class), &|class| {
            inferparam::inferrer(class, |type_name| type_name == "array" || type_name == "iterable")
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&AddPrivateMethodInferredArrayParamType::default(), source, expected);
    }

    #[test]
    fn types_an_array_parameter_from_a_variable_assigned_an_array() {
        check(
            r"<?php
class Repository
{
    public function run()
    {
        $items = [1, 2, 3];
        $this->handle($items);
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
        $items = [1, 2, 3];
        $this->handle($items);
    }

    private function handle(array $value)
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
}
