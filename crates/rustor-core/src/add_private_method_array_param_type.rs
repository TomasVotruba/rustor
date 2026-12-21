//! Adds an `array` parameter type to an untyped private method parameter
//! when every `$this->method(...)` call in the same class passes an array
//! literal at that position. Requires PHP 5.1+.

use std::cell::Cell;
use std::rc::Rc;

use php_parser::ast::{Node, StmtClass};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::methodparam::{same_argument_type, type_parameters};
use rustor_base::rule::internal::nodeutil::text;

/// Types private method parameters passed array literals.
#[derive(Default)]
pub struct AddPrivateMethodArrayParamType {
    pub php_version: Option<Version>,
    treat_classes_as_final: bool,
}

impl AddPrivateMethodArrayParamType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddPrivateMethodArrayParamType {
            php_version,
            treat_classes_as_final: false,
        }
    }

    /// Honours Rector's treatClassesAsFinal() option.
    pub fn treat_classes_as_final(&mut self) {
        self.treat_classes_as_final = true;
    }

    /// Whether the option makes the class final: it is on and the class is
    /// not abstract.
    fn treats_as_final(&self, class: &StmtClass<'_>) -> bool {
        self.treat_classes_as_final
            && !class.modifiers.iter().flatten().any(|modifier| {
                matches!(modifier, Node::Identifier(identifier) if text(identifier.value).eq_ignore_ascii_case("abstract"))
            })
    }
}

impl Rule for AddPrivateMethodArrayParamType {
    fn name(&self) -> &'static str {
        "add-private-method-array-param-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["private", "protected"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(5, 1)))
        {
            return false;
        }
        let inferred = Rc::new(Cell::new(false));
        type_parameters(context.arena, root, &|class| self.treats_as_final(class), &|_| {
            let infer = same_argument_type(classify_array_argument);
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

/// Maps an array literal to `array`; anything else leaves the parameter
/// untyped.
fn classify_array_argument(node: &Node<'_>) -> Option<String> {
    matches!(node, Node::ExprArray(_)).then(|| "array".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn types_a_parameter_from_an_array_literal_call() {
        assert_rule(
            &AddPrivateMethodArrayParamType::default(),
            "<?php\nclass Repository\n{\n    public function run()\n    {\n        $this->handle([1, 2, 3]);\n    }\n\n    private function handle($items)\n    {\n        return $items;\n    }\n}",
            "<?php\nclass Repository\n{\n    public function run()\n    {\n        $this->handle([1, 2, 3]);\n    }\n\n    private function handle(array $items)\n    {\n        return $items;\n    }\n}",
        );
    }

    #[test]
    fn types_from_an_empty_array_literal() {
        assert_rule(
            &AddPrivateMethodArrayParamType::default(),
            "<?php\nclass Repository\n{\n    public function run()\n    {\n        $this->handle([]);\n    }\n\n    private function handle($items)\n    {\n        return $items;\n    }\n}",
            "<?php\nclass Repository\n{\n    public function run()\n    {\n        $this->handle([]);\n    }\n\n    private function handle(array $items)\n    {\n        return $items;\n    }\n}",
        );
    }

    #[test]
    fn types_from_array_literals_across_several_calls() {
        assert_rule(
            &AddPrivateMethodArrayParamType::default(),
            "<?php\nclass Repository\n{\n    public function run()\n    {\n        $this->handle([1]);\n        $this->handle([2, 3]);\n    }\n\n    private function handle($items)\n    {\n        return $items;\n    }\n}",
            "<?php\nclass Repository\n{\n    public function run()\n    {\n        $this->handle([1]);\n        $this->handle([2, 3]);\n    }\n\n    private function handle(array $items)\n    {\n        return $items;\n    }\n}",
        );
    }

    #[test]
    fn leaves_a_scalar_literal_to_the_scalar_rule() {
        let source = "<?php\nclass Repository\n{\n    public function run()\n    {\n        $this->handle('yes');\n    }\n\n    private function handle($items)\n    {\n        return $items;\n    }\n}";
        assert_rule(&AddPrivateMethodArrayParamType::default(), source, source);
    }

    #[test]
    fn leaves_a_parameter_untyped_when_calls_mix_array_and_non_array() {
        let source = "<?php\nclass Repository\n{\n    public function run()\n    {\n        $this->handle([1]);\n        $this->handle($items);\n    }\n\n    private function handle($items)\n    {\n        return $items;\n    }\n}";
        assert_rule(&AddPrivateMethodArrayParamType::default(), source, source);
    }

    #[test]
    fn leaves_a_public_method_untouched() {
        let source = "<?php\nclass Repository\n{\n    public function run()\n    {\n        $this->handle([1]);\n    }\n\n    public function handle($items)\n    {\n        return $items;\n    }\n}";
        assert_rule(&AddPrivateMethodArrayParamType::default(), source, source);
    }

    #[test]
    fn leaves_an_already_typed_parameter_untouched() {
        let source = "<?php\nclass Repository\n{\n    public function run()\n    {\n        $this->handle([1]);\n    }\n\n    private function handle(iterable $items)\n    {\n        return $items;\n    }\n}";
        assert_rule(&AddPrivateMethodArrayParamType::default(), source, source);
    }

    #[test]
    fn leaves_a_parameter_with_a_default_value_untouched() {
        let source = "<?php\nclass Repository\n{\n    public function run()\n    {\n        $this->handle([1]);\n    }\n\n    private function handle($items = [])\n    {\n        return $items;\n    }\n}";
        assert_rule(&AddPrivateMethodArrayParamType::default(), source, source);
    }

    #[test]
    fn skips_the_whole_method_when_a_call_uses_named_arguments() {
        let source = "<?php\nclass Repository\n{\n    public function run()\n    {\n        $this->handle(items: [1]);\n    }\n\n    private function handle($items)\n    {\n        return $items;\n    }\n}";
        assert_rule(&AddPrivateMethodArrayParamType::default(), source, source);
    }

    #[test]
    fn skips_below_php51() {
        let source = "<?php\nclass Repository\n{\n    public function run()\n    {\n        $this->handle([1]);\n    }\n\n    private function handle($items)\n    {\n        return $items;\n    }\n}";
        assert_rule(
            &AddPrivateMethodArrayParamType::new(Some(Version::new(5, 0))),
            source,
            source,
        );
    }
}
