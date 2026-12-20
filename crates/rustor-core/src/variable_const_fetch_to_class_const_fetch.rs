//! Turns `$object::CONSTANT` into `\Foo::CONSTANT` when `$object` is a
//! parameter typed with the non-nullable class Foo, and no subclass can change
//! the constant: Foo is final, or the constant itself is. Finality is proven
//! from a declaration in the same file or, with a collector, in a scanned one.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{ExprVariable, Node, StmtClass};
use php_parser::visitor::nsresolver::attributes_resolved_name;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, identifier_name};
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::scope::{self, Scope};

/// Replaces a constant fetch on a typed variable with one on its class.
#[derive(Default)]
pub struct VariableConstFetchToClassConstFetch {
    collector: Option<Arc<Collector>>,
}

impl VariableConstFetchToClassConstFetch {
    pub fn new() -> Self {
        Self::default()
    }

    /// Also reads the finality of classes declared in other scanned files from
    /// the collector.
    pub fn with_collector(collector: Arc<Collector>) -> Self {
        VariableConstFetchToClassConstFetch {
            collector: Some(collector),
        }
    }

    /// Whether no subclass can redeclare the constant of the class, declared in
    /// this file or else in a collected one.
    fn is_constant_final(&self, classes: &HashMap<String, &StmtClass<'_>>, class_name: &str, constant: &str) -> bool {
        if let Some(class) = classes.get(&class_name.to_lowercase()) {
            return is_declared_final(class, constant);
        }
        self.collector.as_ref().is_some_and(|collector| {
            collector.is_final_class(class_name) || collector.is_final_constant(class_name, constant)
        })
    }

    /// The fetches to rewrite, by address, each with the class it names.
    fn plan(&self, root: &Node<'_>, context: &FileContext<'_>) -> HashMap<usize, String> {
        let mut classes = HashMap::new();
        nodewalk::inspect(root, &mut |node| {
            if let Node::StmtClass(class) = node
                && let Some(name) = attributes_resolved_name(&class.attributes)
            {
                classes.insert(name.strip_prefix('\\').unwrap_or(name).to_lowercase(), &**class);
            }
            true
        });
        let mut planned = HashMap::new();
        if classes.is_empty() && self.collector.is_none() {
            return planned;
        }
        let resolver = context.file_object_types(root);
        scope::walk(root, &mut |node, scope| {
            let Node::ExprClassConstFetch(fetch) = node else {
                return;
            };
            if fetch.open_curly_bracket_tkn.is_some() {
                return;
            }
            let Some(class @ Node::ExprVariable(variable)) = &fetch.class else {
                return;
            };
            let Some(constant) = identifier_name(fetch.r#const.as_ref()) else {
                return;
            };
            if constant.eq_ignore_ascii_case("class") || !is_plain_class_parameter(variable, scope) {
                return;
            }
            let Some(names) = resolver.object_types(class, scope) else {
                return;
            };
            let [name] = names.as_slice() else {
                return;
            };
            if self.is_constant_final(&classes, name, constant) {
                planned.insert(address(node), name.clone());
            }
        });
        planned
    }
}

impl Rule for VariableConstFetchToClassConstFetch {
    fn name(&self) -> &'static str {
        "variable-const-fetch-to-class-const-fetch"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let planned = self.plan(root, context);
        if planned.is_empty() {
            return false;
        }
        let arena = context.arena;
        nodewalk::inspect_mut(root, &mut |node| {
            let Some(name) = planned.get(&address(node)) else {
                return true;
            };
            if let Node::ExprClassConstFetch(fetch) = node {
                let trivia = fetch
                    .class
                    .as_ref()
                    .and_then(nodewalk::leading_token)
                    .and_then(|leading| leading.free_floating);
                fetch.class = Some(fully_qualified_name(arena, name, trivia));
            }
            true
        });
        true
    }
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

/// Whether a variable is a parameter of its function typed with a single class
/// that admits no null.
fn is_plain_class_parameter(variable: &ExprVariable<'_>, scope: &Scope<'_, '_>) -> bool {
    let Some(name) = identifier_name(variable.name.as_ref()) else {
        return false;
    };
    if name == "$this" {
        return false;
    }
    let parameters = match scope.function {
        Some(Node::StmtClassMethod(function)) => function.params.as_deref(),
        Some(Node::StmtFunction(function)) => function.params.as_deref(),
        Some(Node::ExprClosure(function)) => function.params.as_deref(),
        _ => return false,
    };
    for parameter in parameters.unwrap_or_default() {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        let Some(Node::ExprVariable(parameter_variable)) = &parameter.var else {
            continue;
        };
        if identifier_name(parameter_variable.name.as_ref()) != Some(name) {
            continue;
        }
        if parameter.default_value.is_some() {
            return false;
        }
        return matches!(
            parameter.r#type,
            Some(Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_))
        );
    }
    false
}

/// Whether no subclass can redeclare the constant: the class is final, or it
/// declares the constant final.
fn is_declared_final(class: &StmtClass<'_>, constant: &str) -> bool {
    if has_modifier(class.modifiers.as_deref(), "final") {
        return true;
    }
    class.stmts.iter().flatten().any(|statement| {
        let Node::StmtClassConstList(constant_list) = statement else {
            return false;
        };
        has_modifier(constant_list.modifiers.as_deref(), "final")
            && constant_list.consts.iter().flatten().any(|declared| {
                matches!(declared, Node::StmtConstant(declared) if identifier_name(declared.name.as_ref()) == Some(constant))
            })
    })
}

fn has_modifier(modifiers: Option<&[Node<'_>]>, modifier: &str) -> bool {
    modifiers
        .unwrap_or_default()
        .iter()
        .any(|vertex| identifier_name(Some(vertex)).is_some_and(|name| name.eq_ignore_ascii_case(modifier)))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::VariableConstFetchToClassConstFetch;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::{assert_rule, with_root};

    fn assert(source: &str, expected: &str) {
        assert_rule(&VariableConstFetchToClassConstFetch::new(), source, expected);
    }

    const DECLARATIONS: &str = "<?php\nnamespace App;\nfinal class Leaf {\n    public const NAME = 'name';\n}\nclass Open {\n    final public const FINAL = 'final';\n    public const NAME = 'name';\n}";

    fn assert_with_collector(source: &str, expected: &str) {
        let mut collector = Collector::new();
        with_root(DECLARATIONS, |_, root| collector.collect(root));
        assert_rule(
            &VariableConstFetchToClassConstFetch::with_collector(Arc::new(collector)),
            source,
            expected,
        );
    }

    #[test]
    fn rewrites_a_fetch_on_a_final_class_parameter() {
        assert(
            "<?php\nnamespace App;\nfinal class Another {\n    public const NAME = 'name';\n}\nclass Some {\n    public function run(Another $another) {\n        return $another::NAME;\n    }\n}",
            "<?php\nnamespace App;\nfinal class Another {\n    public const NAME = 'name';\n}\nclass Some {\n    public function run(Another $another) {\n        return \\App\\Another::NAME;\n    }\n}",
        );
    }

    #[test]
    fn rewrites_a_final_constant_on_a_non_final_class() {
        assert(
            "<?php\nclass WithFinalConstant {\n    final public const NAME = 'name';\n}\nfunction run(WithFinalConstant $object) {\n    return $object::NAME;\n}",
            "<?php\nclass WithFinalConstant {\n    final public const NAME = 'name';\n}\nfunction run(WithFinalConstant $object) {\n    return \\WithFinalConstant::NAME;\n}",
        );
    }

    #[test]
    fn keeps_a_non_final_constant_on_a_non_final_class() {
        assert(
            "<?php\nclass WithConstants {\n    public const NAME = 'name';\n}\nfunction run(WithConstants $object) {\n    return $object::NAME;\n}",
            "<?php\nclass WithConstants {\n    public const NAME = 'name';\n}\nfunction run(WithConstants $object) {\n    return $object::NAME;\n}",
        );
    }

    #[test]
    fn keeps_a_constant_final_only_by_docblock() {
        assert(
            "<?php\nclass WithConstants {\n    /** @final */\n    public const NAME = 'name';\n}\nfunction run(WithConstants $object) {\n    return $object::NAME;\n}",
            "<?php\nclass WithConstants {\n    /** @final */\n    public const NAME = 'name';\n}\nfunction run(WithConstants $object) {\n    return $object::NAME;\n}",
        );
    }

    #[test]
    fn keeps_a_class_declared_in_another_file() {
        assert(
            "<?php\nfunction run(\\App\\Another $object) {\n    return $object::NAME;\n}",
            "<?php\nfunction run(\\App\\Another $object) {\n    return $object::NAME;\n}",
        );
    }

    #[test]
    fn keeps_a_parameter_typed_only_in_a_docblock() {
        assert(
            "<?php\nfinal class Another {\n    public const NAME = 'name';\n}\n/** @param Another $object */\nfunction run($object) {\n    return $object::NAME;\n}",
            "<?php\nfinal class Another {\n    public const NAME = 'name';\n}\n/** @param Another $object */\nfunction run($object) {\n    return $object::NAME;\n}",
        );
    }

    #[test]
    fn keeps_a_nullable_parameter() {
        assert(
            "<?php\nfinal class Another {\n    public const NAME = 'name';\n}\nfunction run(?Another $object) {\n    return $object::NAME;\n}",
            "<?php\nfinal class Another {\n    public const NAME = 'name';\n}\nfunction run(?Another $object) {\n    return $object::NAME;\n}",
        );
    }

    #[test]
    fn keeps_a_reassigned_parameter() {
        assert(
            "<?php\nfinal class Another {\n    public const NAME = 'name';\n}\nfunction run(Another $object) {\n    $object = get();\n    return $object::NAME;\n}",
            "<?php\nfinal class Another {\n    public const NAME = 'name';\n}\nfunction run(Another $object) {\n    $object = get();\n    return $object::NAME;\n}",
        );
    }

    #[test]
    fn keeps_a_dynamic_constant_name_and_a_class_name_fetch() {
        assert(
            "<?php\nfinal class Another {\n    public const NAME = 'name';\n}\nfunction run(Another $object, $name) {\n    return [$object::{$name}, $object::class];\n}",
            "<?php\nfinal class Another {\n    public const NAME = 'name';\n}\nfunction run(Another $object, $name) {\n    return [$object::{$name}, $object::class];\n}",
        );
    }

    #[test]
    fn keeps_a_call_result() {
        assert(
            "<?php\nfinal class Another {\n    public const NAME = 'name';\n    public function run() {\n        return $this->another()::NAME;\n    }\n    private function another(): Another {\n        return new Another();\n    }\n}",
            "<?php\nfinal class Another {\n    public const NAME = 'name';\n    public function run() {\n        return $this->another()::NAME;\n    }\n    private function another(): Another {\n        return new Another();\n    }\n}",
        );
    }

    #[test]
    fn rewrites_a_fetch_on_a_final_class_of_another_file() {
        assert_with_collector(
            "<?php\nfunction run(\\App\\Leaf $object) {\n    return $object::NAME;\n}",
            "<?php\nfunction run(\\App\\Leaf $object) {\n    return \\App\\Leaf::NAME;\n}",
        );
    }

    #[test]
    fn rewrites_a_final_constant_of_another_file() {
        assert_with_collector(
            "<?php\nfunction run(\\App\\Open $object) {\n    return $object::FINAL;\n}",
            "<?php\nfunction run(\\App\\Open $object) {\n    return \\App\\Open::FINAL;\n}",
        );
    }

    #[test]
    fn keeps_a_non_final_constant_of_a_non_final_class_of_another_file() {
        assert_with_collector(
            "<?php\nfunction run(\\App\\Open $object) {\n    return $object::NAME;\n}",
            "<?php\nfunction run(\\App\\Open $object) {\n    return $object::NAME;\n}",
        );
    }
}
