//! Types the parameters PHP itself fills when it invokes a magic method: the
//! `string` name of `__call()`, `__callStatic()`, `__get()`, `__set()`,
//! `__isset()` and `__unset()`, the `array` arguments of `__call()` and
//! `__callStatic()`, and on PHP 8.0+ the `mixed` value of `__set()` and the
//! `mixed` return of a final `__get()`. Requires PHP 7.0+.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::attributes_resolved_name;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::localcallee::strict_types;
use rustor_base::rule::internal::methodparam::{add_type, is_typeable};
use rustor_base::rule::internal::methodreturn;
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::parentmethod::method_address;
use rustor_base::rule::internal::variablescope::has_hidden_access;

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

    /// Reads the scanned classes and interfaces, so a class with ancestors
    /// that leave the magic method undeclared is typed too.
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
        let called_by_name = directly_called_methods(root);

        let mut decisions: HashMap<usize, Decision> = HashMap::new();
        inspect(root, &mut |node| {
            if let Node::StmtClass(class) = node {
                self.decide_class(class, mixed_allowed, &called_by_name, &mut decisions);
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
    fn decide_class(
        &self,
        class: &StmtClass<'_>,
        mixed_allowed: bool,
        called_by_name: &HashSet<String>,
        decisions: &mut HashMap<usize, Decision>,
    ) {
        let has_ancestors = class.extends.is_some() || !class.implements.as_deref().unwrap_or_default().is_empty();
        if has_ancestors && self.signatures.is_none() {
            return;
        }
        let class_fqn = attributes_resolved_name(&class.attributes);
        if has_ancestors && class_fqn.is_none() {
            return;
        }
        let statements = class.stmts.as_deref().unwrap_or_default();
        if statements
            .iter()
            .any(|statement| matches!(statement, Node::StmtTraitUse(_)))
        {
            return;
        }

        let final_class = is_final(class);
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
            if called_by_name.contains(&lowered) {
                continue;
            }
            if has_ancestors
                && let (Some(signatures), Some(class_fqn)) = (&self.signatures, class_fqn)
                && signatures.ancestor_declares_method(class_fqn, name) != Some(false)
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
            let mixed_return = lowered == "__get"
                && mixed_allowed
                && method.return_type.is_none()
                && (final_class || has_modifier(method, "final"));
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

fn is_final(class: &StmtClass<'_>) -> bool {
    class.modifiers.iter().flatten().any(|modifier| {
        matches!(modifier, Node::Identifier(identifier) if text(identifier.value).eq_ignore_ascii_case("final"))
    })
}

/// The lowercased names of the methods the file calls by name, like
/// `parent::__call()` or `$object->__get()`, with a first argument the added
/// `string` might reject. Without strict_types an int or float literal, or the
/// key of an enclosing foreach, coerces to string; a string literal always fits.
fn directly_called_methods(root: &Node<'_>) -> HashSet<String> {
    let strict = strict_types(root);
    let coercible_keys = if strict {
        HashSet::new()
    } else {
        foreach_key_calls(root)
    };
    let mut called = HashSet::new();
    inspect(root, &mut |node| {
        let (name, arguments) = match node {
            Node::ExprMethodCall(call) => (call.method.as_ref(), call.args.as_deref()),
            Node::ExprNullsafeMethodCall(call) => (call.method.as_ref(), call.args.as_deref()),
            Node::ExprStaticCall(call) => (call.call.as_ref(), call.args.as_deref()),
            _ => return true,
        };
        let first = first_argument(arguments);
        let fits = first.is_some_and(|first| {
            is_string_value(first)
                || (!strict
                    && (matches!(first, Node::ScalarLnumber(_) | Node::ScalarDnumber(_))
                        || coercible_keys.contains(&(std::ptr::from_ref(node) as usize))))
        });
        if !fits && let Some(name) = identifier_name(name) {
            called.insert(name.to_lowercase());
        }
        true
    });
    called
}

/// The plain positional first argument of a call.
fn first_argument<'t, 'a>(arguments: Option<&'t [Node<'a>]>) -> Option<&'t Node<'a>> {
    let Some(Node::Argument(argument)) = arguments?.first() else {
        return None;
    };
    if argument.name.is_some() || argument.variadic_tkn.is_some() {
        return None;
    }
    argument.expr.as_ref()
}

fn is_string_value(expr: &Node<'_>) -> bool {
    matches!(
        expr,
        Node::ScalarString(_) | Node::ScalarEncapsed(_) | Node::ScalarHeredoc(_) | Node::ExprBinaryConcat(_)
    )
}

/// The calls, by address, inside a foreach body whose first argument is the
/// foreach key, an int or string, when the body never writes the key.
fn foreach_key_calls(root: &Node<'_>) -> HashSet<usize> {
    let mut calls = HashSet::new();
    inspect(root, &mut |node| {
        let Node::StmtForeach(foreach) = node else {
            return true;
        };
        let Some(Node::ExprVariable(key)) = &foreach.key else {
            return true;
        };
        let Some(key_name) = identifier_name(key.name.as_ref()) else {
            return true;
        };
        let Some(body) = &foreach.stmt else {
            return true;
        };
        if methodreturn::is_written(body, key_name) || has_hidden_access(body) {
            return true;
        }
        inspect(body, &mut |inner| {
            let arguments = match inner {
                Node::ExprMethodCall(call) => call.args.as_deref(),
                Node::ExprNullsafeMethodCall(call) => call.args.as_deref(),
                Node::ExprStaticCall(call) => call.args.as_deref(),
                _ => return true,
            };
            if let Some(Node::ExprVariable(variable)) = first_argument(arguments)
                && identifier_name(variable.name.as_ref()) == Some(key_name)
            {
                calls.insert(std::ptr::from_ref(inner) as usize);
            }
            true
        });
        true
    });
    calls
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
                "public function __get($name)\n    {\n    }\n\n    public function __isset($name): bool\n    {\n        return true;\n    }\n\n    public function __unset($name): void\n    {\n    }",
            ),
            &class(
                "",
                "public function __get(string $name): mixed\n    {\n    }\n\n    public function __isset(string $name): bool\n    {\n        return true;\n    }\n\n    public function __unset(string $name): void\n    {\n    }",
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
            &class("", "public function __get($name): ?string\n    {\n    }"),
            &class("", "public function __get(string $name): ?string\n    {\n    }"),
        );
    }

    #[test]
    fn leaves_the_get_return_of_a_class_that_can_be_extended() {
        check(
            "<?php\nclass SomeClass\n{\n    public function __get($name)\n    {\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function __get(string $name)\n    {\n    }\n}",
        );
    }

    #[test]
    fn types_the_get_return_of_a_final_method() {
        check(
            "<?php\nclass SomeClass\n{\n    final public function __get($name)\n    {\n    }\n}",
            "<?php\nclass SomeClass\n{\n    final public function __get(string $name): mixed\n    {\n    }\n}",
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
            &class(" implements Contract", "public function __get($name)\n    {\n    }"),
            &class(" implements Contract", "public function __get($name)\n    {\n    }"),
        );
    }

    #[test]
    fn leaves_a_class_using_a_trait_untouched() {
        check(
            &class("", "use SomeTrait;\n\n    public function __get($name)\n    {\n    }"),
            &class("", "use SomeTrait;\n\n    public function __get($name)\n    {\n    }"),
        );
    }

    #[test]
    fn leaves_a_method_called_by_name_untouched() {
        let source = &class(
            "",
            "public function __get($name)\n    {\n    }\n\n    public function run($id)\n    {\n        return $this->__get($id);\n    }",
        );
        check(source, source);
    }

    #[test]
    fn leaves_a_method_called_by_name_with_an_int_under_strict_types_untouched() {
        let source = "<?php\ndeclare(strict_types=1);\n\nfinal class SomeClass\n{\n    public function __get($name)\n    {\n    }\n\n    public function run()\n    {\n        return $this->__get(1);\n    }\n}";
        check(source, source);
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
    fn leaves_a_method_called_by_name_with_a_rewritten_foreach_key_untouched() {
        let source = "<?php\nclass FeedItem\n{\n    public function fill(array $items)\n    {\n        foreach ($items as $key => $value) {\n            $key = null;\n            $this->__set($key, $value);\n        }\n    }\n\n    public function __set($name, $value)\n    {\n    }\n}";
        assert_rule(&AddMagicMethodParamType::new(Some(Version::new(7, 4))), source, source);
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
            &class("", "public function __get($name)\n    {\n    }"),
            &class("", "public function __get(string $name)\n    {\n    }"),
        );
    }
}
