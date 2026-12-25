//! Types the parameters PHP itself fills when it invokes a magic method: the
//! `string` name of `__call()`, `__callStatic()`, `__get()`, `__set()`,
//! `__isset()` and `__unset()`, the `array` arguments of `__call()` and
//! `__callStatic()`, and on PHP 8.0+ the `mixed` value of `__set()` and the
//! `mixed` return of `__get()`, unless it may end without a value. Requires
//! PHP 7.0+.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass, StmtClassMethod};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::attributes_resolved_name;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::methodparam::{add_type, is_typeable};
use rustor_base::rule::internal::methodreturn;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::parentmethod::method_address;

/// The type PHP passes at each parameter position of a lowercased magic method.
fn magic_parameter_types(name: &str) -> Option<&'static [&'static str]> {
    Some(match name {
        "__call" | "__callstatic" => &["string", "array"],
        "__get" | "__isset" | "__unset" => &["string"],
        "__set" => &["string", "mixed"],
        _ => return None,
    })
}

/// Types the parameters of magic methods.
#[derive(Default)]
pub struct AddMagicMethodParamType {
    php_version: Option<Version>,
    signatures: Option<Arc<Collector>>,
}

impl AddMagicMethodParamType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddMagicMethodParamType {
            php_version,
            signatures: None,
        }
    }

    /// Reads the scanned classes, so a class with parents, interfaces or
    /// traits that leave the magic method undeclared is typed too.
    pub fn with_collector(php_version: Option<Version>, signatures: Arc<Collector>) -> Self {
        AddMagicMethodParamType {
            php_version,
            signatures: Some(signatures),
        }
    }
}

/// What to add to one method: parameter types by position, and whether to
/// add the `mixed` return.
struct Decision {
    parameters: Vec<(usize, &'static str)>,
    mixed_return: bool,
}

impl Rule for AddMagicMethodParamType {
    fn name(&self) -> &'static str {
        "add-magic-method-param-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["__call", "__get", "__isset", "__unset", "__set"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let mixed_allowed = self
            .php_version
            .is_none_or(|version| !version.less(&Version::new(8, 0)));

        let mut decisions: HashMap<usize, Decision> = HashMap::new();
        inspect(root, &mut |node| {
            if let Node::StmtClass(class) = node {
                self.decide_class(class, mixed_allowed, &mut decisions);
            }
            true
        });
        if decisions.is_empty() {
            return false;
        }

        inspect_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node
                && let Some(decision) = decisions.get(&method_address(method))
            {
                for (index, type_name) in &decision.parameters {
                    if let Some(Node::Parameter(parameter)) =
                        method.params.as_mut().and_then(|params| params.get_mut(*index))
                    {
                        add_type(context.arena, parameter, type_name);
                        // Rector adds `array` as `new Name('array')`
                        if *type_name == "array"
                            && let Some(type_node) = &parameter.r#type
                        {
                            context.mark_class_named_type(type_node);
                        }
                    }
                }
                if decision.mixed_return {
                    methodreturn::add_type(context.arena, method, "mixed");
                }
            }
            true
        });
        true
    }
}

impl AddMagicMethodParamType {
    fn decide_class(&self, class: &StmtClass<'_>, mixed_allowed: bool, decisions: &mut HashMap<usize, Decision>) {
        let statements = class.stmts.as_deref().unwrap_or_default();
        let has_parents = class.extends.is_some()
            || !class.implements.as_deref().unwrap_or_default().is_empty()
            || statements
                .iter()
                .any(|statement| matches!(statement, Node::StmtTraitUse(_)));
        let scanned = self
            .signatures
            .as_deref()
            .zip(attributes_resolved_name(&class.attributes));
        if has_parents && scanned.is_none() {
            return;
        }

        for statement in statements {
            let Node::StmtClassMethod(method) = statement else {
                continue;
            };
            let Some(name) = identifier_name(method.name.as_ref()) else {
                continue;
            };
            let lowered = name.to_lowercase();
            let Some(parameter_types) = magic_parameter_types(&lowered) else {
                continue;
            };
            if has_parents
                && scanned.is_some_and(|(signatures, class_fqn)| signatures.has_parent_method(class_fqn, name))
            {
                continue;
            }

            let params = method.params.as_deref().unwrap_or_default();
            let mut parameters = Vec::new();
            for (index, type_name) in parameter_types.iter().enumerate() {
                if index >= params.len() || (*type_name == "mixed" && !mixed_allowed) {
                    continue;
                }
                if let Node::Parameter(parameter) = &params[index]
                    && is_typeable(parameter)
                {
                    parameters.push((index, *type_name));
                }
            }
            let mixed_return =
                lowered == "__get" && mixed_allowed && method.return_type.is_none() && returns_value(method);
            if !parameters.is_empty() || mixed_return {
                decisions.insert(
                    method_address(method),
                    Decision {
                        parameters,
                        mixed_return,
                    },
                );
            }
        }
    }
}

/// Whether every path of the method returns a value, as `mixed` requires: a bare `return;` is a compile error
/// and an end without a return a type error. An abstract method has no body to check.
fn returns_value(method: &StmtClassMethod<'_>) -> bool {
    let Some(body @ Node::StmtStmtList(list)) = method.stmt.as_ref() else {
        return true;
    };
    methodreturn::collect_returns(body)
        .iter()
        .all(|statement| statement.expr.is_some())
        && list.stmts.iter().flatten().any(methodreturn::always_terminates)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, with_root};

    fn class(declaration: &str, body: &str) -> String {
        format!("<?php\nfinal class SomeClass{declaration}\n{{\n    {body}\n}}")
    }

    fn check(source: &str, expected: &str) {
        assert_rule(&AddMagicMethodParamType::default(), source, expected);
    }

    fn check_scanned(source: &str, expected: &str) {
        let scanned = "<?php\nabstract class Base\n{\n    public function __invoke()\n    {\n    }\n}\nabstract class MagicBase\n{\n    public function __call($method, $args)\n    {\n    }\n}";
        let mut signatures = Collector::new();
        with_root(scanned, |_, root| signatures.collect(root));
        with_root(source, |_, root| signatures.collect(root));
        assert_rule(
            &AddMagicMethodParamType::with_collector(Some(Version::new(8, 1)), Arc::new(signatures)),
            source,
            expected,
        );
    }

    #[test]
    fn types_the_name_and_arguments_of_call() {
        check(
            &class("", "public function __call($method, $args)\n    {\n    }"),
            &class("", "public function __call(string $method, array $args)\n    {\n    }"),
        );
    }

    #[test]
    fn types_the_name_and_arguments_of_callstatic() {
        check(
            &class("", "public static function __callStatic($method, $args)\n    {\n    }"),
            &class(
                "",
                "public static function __callStatic(string $method, array $args)\n    {\n    }",
            ),
        );
    }

    #[test]
    fn types_get_isset_and_unset_names() {
        check(
            &class(
                "",
                "public function __get($name)\n    {\n        return $this->data;\n    }\n\n    public function __isset($name): bool\n    {\n        return true;\n    }\n\n    public function __unset($name): void\n    {\n    }",
            ),
            &class(
                "",
                "public function __get(string $name): mixed\n    {\n        return $this->data;\n    }\n\n    public function __isset(string $name): bool\n    {\n        return true;\n    }\n\n    public function __unset(string $name): void\n    {\n    }",
            ),
        );
    }

    #[test]
    fn types_the_name_and_value_of_set() {
        check(
            &class("", "public function __set($name, $value)\n    {\n    }"),
            &class("", "public function __set(string $name, mixed $value)\n    {\n    }"),
        );
    }

    #[test]
    fn keeps_an_existing_get_return_type() {
        check(
            &class(
                "",
                "public function __get($name): ?string\n    {\n        return $this->data;\n    }",
            ),
            &class(
                "",
                "public function __get(string $name): ?string\n    {\n        return $this->data;\n    }",
            ),
        );
    }

    #[test]
    fn types_the_get_return_of_a_class_that_can_be_extended() {
        check(
            "<?php\nclass SomeClass\n{\n    public function __get($name)\n    {\n        return $this->data;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function __get(string $name): mixed\n    {\n        return $this->data;\n    }\n}",
        );
    }

    #[test]
    fn types_the_get_return_of_a_final_method() {
        check(
            "<?php\nclass SomeClass\n{\n    final public function __get($name)\n    {\n        return $this->data;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    final public function __get(string $name): mixed\n    {\n        return $this->data;\n    }\n}",
        );
    }

    #[test]
    fn keeps_an_existing_type() {
        check(
            &class("", "public function __call($method, iterable $args)\n    {\n    }"),
            &class(
                "",
                "public function __call(string $method, iterable $args)\n    {\n    }",
            ),
        );
    }

    #[test]
    fn leaves_a_class_with_a_parent_untouched() {
        check(
            &class(" extends Base", "public function __call($method, $args)\n    {\n    }"),
            &class(" extends Base", "public function __call($method, $args)\n    {\n    }"),
        );
    }

    #[test]
    fn leaves_a_class_with_an_interface_untouched() {
        check(
            &class(
                " implements Contract",
                "public function __get($name)\n    {\n        return $this->data;\n    }",
            ),
            &class(
                " implements Contract",
                "public function __get($name)\n    {\n        return $this->data;\n    }",
            ),
        );
    }

    #[test]
    fn leaves_a_class_using_a_trait_untouched() {
        check(
            &class(
                "",
                "use SomeTrait;\n\n    public function __get($name)\n    {\n        return $this->data;\n    }",
            ),
            &class(
                "",
                "use SomeTrait;\n\n    public function __get($name)\n    {\n        return $this->data;\n    }",
            ),
        );
    }

    #[test]
    fn types_a_method_called_by_name() {
        let source = |parameter: &str, return_type: &str| {
            class(
                "",
                &format!(
                    "public function __get({parameter}){return_type}\n    {{\n        return $this->data;\n    }}\n\n    public function run($id)\n    {{\n        return $this->__get($id);\n    }}"
                ),
            )
        };
        check(&source("$name", ""), &source("string $name", ": mixed"));
    }

    #[test]
    fn types_a_method_called_by_name_with_an_int_under_strict_types() {
        let source = |parameter: &str, return_type: &str| {
            format!(
                "<?php\ndeclare(strict_types=1);\n\nfinal class SomeClass\n{{\n    public function __get({parameter}){return_type}\n    {{\n        return $this->data;\n    }}\n\n    public function run()\n    {{\n        return $this->__get(1);\n    }}\n}}"
            )
        };
        check(&source("$name", ""), &source("string $name", ": mixed"));
    }

    #[test]
    fn types_a_method_called_by_name_with_a_foreach_key_without_strict_types() {
        let source = |name: &str| {
            format!(
                "<?php\nclass FeedItem\n{{\n    public static function fromArray(array $itemArray)\n    {{\n        $item = new self();\n        foreach ($itemArray as $key => $value) {{\n            $item->__set($key, $value);\n        }}\n        return $item;\n    }}\n\n    public function __set({name}, $value)\n    {{\n    }}\n}}"
            )
        };
        assert_rule(
            &AddMagicMethodParamType::new(Some(Version::new(7, 4))),
            &source("$name"),
            &source("string $name"),
        );
    }

    #[test]
    fn types_a_class_with_a_native_or_unknown_interface() {
        for interface in ["\\ArrayAccess", "Unknown"] {
            let declaration = format!(" implements {interface}");
            check_scanned(
                &class(
                    &declaration,
                    "public function __get($name)\n    {\n        return $this->data;\n    }",
                ),
                &class(
                    &declaration,
                    "public function __get(string $name): mixed\n    {\n        return $this->data;\n    }",
                ),
            );
        }
    }

    #[test]
    fn leaves_a_method_an_interface_or_a_native_parent_declares() {
        for source in [
            "<?php\ninterface Contract\n{\n    public function __get($name);\n}\nclass SomeClass implements Contract\n{\n    public function __get($name)\n    {\n        return $this->data;\n    }\n}",
            "<?php\nclass SomeClass extends \\SoapClient\n{\n    public function __call($name, $args)\n    {\n    }\n}",
        ] {
            check_scanned(source, source);
        }
    }

    #[test]
    fn types_a_class_using_a_trait_unless_its_method_is_abstract() {
        let source = |modifier: &str, body: &str, parameter: &str, return_type: &str| {
            format!(
                "<?php\ntrait SomeTrait\n{{\n    {modifier}public function __get($name){body}\n}}\nclass SomeClass\n{{\n    use SomeTrait;\n\n    public function __get({parameter}){return_type}\n    {{\n        return $this->data;\n    }}\n}}"
            )
        };
        check_scanned(
            &source("", " {}", "$name", ""),
            &source("", " {}", "string $name", ": mixed"),
        );
        let untouched = source("abstract ", ";", "$name", "");
        check_scanned(&untouched, &untouched);
    }

    #[test]
    fn leaves_other_methods_untouched() {
        check(
            &class("", "public function __invoke($name)\n    {\n    }"),
            &class("", "public function __invoke($name)\n    {\n    }"),
        );
    }

    #[test]
    fn types_a_class_whose_scanned_parent_leaves_the_method_undeclared() {
        check_scanned(
            &class(" extends Base", "public function __call($method, $args)\n    {\n    }"),
            &class(
                " extends Base",
                "public function __call(string $method, array $args)\n    {\n    }",
            ),
        );
    }

    #[test]
    fn leaves_a_method_the_parent_declares() {
        check_scanned(
            &class(
                " extends MagicBase",
                "public function __call($method, $args)\n    {\n    }",
            ),
            &class(
                " extends MagicBase",
                "public function __call($method, $args)\n    {\n    }",
            ),
        );
    }

    #[test]
    fn leaves_a_class_with_an_unknown_parent() {
        check_scanned(
            &class(
                " extends Unknown",
                "public function __call($method, $args)\n    {\n    }",
            ),
            &class(
                " extends Unknown",
                "public function __call($method, $args)\n    {\n    }",
            ),
        );
    }

    #[test]
    fn skips_the_mixed_return_of_a_get_that_may_end_without_a_value() {
        for body in [
            "",
            "        return;\n",
            "        if ($name) {\n            return;\n        }\n\n        return $this->data;\n",
            "        if ($name) {\n            return $this->data;\n        }\n\n        trigger_error('Undefined');\n",
        ] {
            let source = |name: &str| class("", &format!("public function __get({name})\n    {{\n{body}    }}"));
            check(&source("$name"), &source("string $name"));
        }
    }

    #[test]
    fn types_the_return_of_a_get_that_returns_a_value_or_throws() {
        let source = |name: &str, return_type: &str| {
            class(
                "",
                &format!(
                    "public function __get({name}){return_type}\n    {{\n        if ($name) {{\n            throw new \\Exception();\n        }}\n\n        return $this->data;\n    }}"
                ),
            )
        };
        check(&source("$name", ""), &source("string $name", ": mixed"));
    }

    #[test]
    fn skips_mixed_below_php80() {
        assert_rule(
            &AddMagicMethodParamType::new(Some(Version::new(7, 4))),
            &class("", "public function __set($name, $value)\n    {\n    }"),
            &class("", "public function __set(string $name, $value)\n    {\n    }"),
        );
    }

    #[test]
    fn skips_mixed_return_below_php80() {
        assert_rule(
            &AddMagicMethodParamType::new(Some(Version::new(7, 4))),
            &class(
                "",
                "public function __get($name)\n    {\n        return $this->data;\n    }",
            ),
            &class(
                "",
                "public function __get(string $name)\n    {\n        return $this->data;\n    }",
            ),
        );
    }
}
