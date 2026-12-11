//! Adds a class or `object` parameter type to an untyped private method
//! parameter when every `$this->method(...)` call traces its argument through
//! scope to that type. The `object` type requires PHP 7.2+.

use std::cell::Cell;
use std::rc::Rc;

use php_parser::ast::{Node, StmtClass};
use php_parser::typescope::is_builtin_type;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::inferparam;
use rustor_base::rule::internal::methodparam::type_parameters;
use rustor_base::rule::internal::nodeutil::text;

/// Types class and object private method parameters traced through scope.
#[derive(Default)]
pub struct AddPrivateMethodInferredObjectParamType {
    php_version: Option<Version>,
    treat_classes_as_final: bool,
}

impl AddPrivateMethodInferredObjectParamType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddPrivateMethodInferredObjectParamType {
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

impl Rule for AddPrivateMethodInferredObjectParamType {
    fn name(&self) -> &'static str {
        "add-private-method-inferred-object-param-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let allows_object = self
            .php_version
            .is_none_or(|version| !version.less(&Version::new(7, 2)));
        let inferred = Rc::new(Cell::new(false));
        type_parameters(context.arena, root, &|class| self.treats_as_final(class), &|class| {
            let infer = inferparam::inferrer(class, move |type_name| {
                !is_builtin_type(type_name) || (type_name == "object" && allows_object)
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
        assert_rule(&AddPrivateMethodInferredObjectParamType::default(), source, expected);
    }

    fn object_argument_class(parameter_type: &str) -> String {
        format!(
            "<?php
class Repository
{{
    public function run(object $item)
    {{
        $this->handle($item);
    }}

    private function handle({parameter_type}$value)
    {{
        return $value;
    }}
}}"
        )
    }

    #[test]
    fn types_a_class_parameter_from_a_variable_assigned_a_new_instance() {
        check(
            r"<?php
class Repository
{
    public function run()
    {
        $money = new Money(1);
        $this->handle($money);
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
        $money = new Money(1);
        $this->handle($money);
    }

    private function handle(Money $value)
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
    fn types_an_object_parameter_from_an_object_typed_argument() {
        check(&object_argument_class(""), &object_argument_class("object "));
    }

    #[test]
    fn skips_object_below_php72() {
        let source = object_argument_class("");
        assert_rule(
            &AddPrivateMethodInferredObjectParamType::new(Some(Version::new(7, 1))),
            &source,
            &source,
        );
    }

    #[test]
    fn skips_an_argument_from_a_nullable_method_return() {
        let source = r"<?php
class NordbayernBridge
{
    private function findMostReadSection($main): ?simple_html_dom_node
    {
        return null;
    }

    private function isInsideSection($article, $section): bool
    {
        return $section === null;
    }

    public function handleNewsblock($main)
    {
        $mostRead = $this->findMostReadSection($main);
        $section = $mostRead;
        return $this->isInsideSection($main, $mostRead) && $this->isInsideSection($main, $section);
    }
}";
        check(source, source);
    }

    #[test]
    fn skips_an_argument_from_a_union_method_return() {
        let source = r"<?php
class Repository
{
    private function find(): Money|false
    {
        return false;
    }

    private function handle($value)
    {
        return $value;
    }

    public function run()
    {
        $money = $this->find();
        $this->handle($money);
    }
}";
        check(source, source);
    }

    #[test]
    fn types_an_argument_from_a_method_returning_a_class() {
        check(
            r"<?php
class Repository
{
    private function find(): Money
    {
        return new Money(1);
    }

    private function handle($value)
    {
        return $value;
    }

    public function run()
    {
        $money = $this->find();
        $this->handle($money);
    }
}",
            r"<?php
class Repository
{
    private function find(): Money
    {
        return new Money(1);
    }

    private function handle(Money $value)
    {
        return $value;
    }

    public function run()
    {
        $money = $this->find();
        $this->handle($money);
    }
}",
        );
    }
}
