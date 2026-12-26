//! Drops the trailing parameters a public method of a final class never
//! reads. Without a parent, an interface or a child, no other signature has to
//! match, and PHP ignores the extra positional arguments callers keep passing.
//! A method is left alone when any scanned call by its name passes a removed
//! parameter by name, unpacks its arguments or calls through a computed name
//! with named arguments. A class using a trait is skipped. Magic methods but
//! `__invoke` keep their parameters. An attribute on the class, the method or
//! a removed parameter keeps them too, as a framework may read the signature,
//! and so does a removed by-reference parameter, which defines the variable of
//! the caller. Rector deprecated its rule for lacking these checks.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass, StmtClassMethod};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::has_modifier_in;
use rustor_base::rule::internal::{classscope, nodeutil, nodewalk, paramremove};

/// Stands for an argument name nobody can tell: an unpacked array may carry
/// any string key, and a computed method name may reach any method.
const WILDCARD: &str = "*";

/// Records project-wide the argument names passed to each method name,
/// lowercased, so a parameter is never removed under a named argument.
#[derive(Debug, Default)]
pub struct CallCollector {
    names: HashMap<String, HashSet<String>>,
}

impl CallCollector {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records the named and unpacked arguments of every method call and
    /// callable invocation under root.
    pub fn collect(&mut self, root: &Node<'_>) {
        nodewalk::inspect(root, &mut |node| {
            match node {
                Node::ExprMethodCall(call) => self.record(call.method.as_ref(), call.args.as_deref()),
                Node::ExprNullsafeMethodCall(call) => self.record(call.method.as_ref(), call.args.as_deref()),
                Node::ExprStaticCall(call) => self.record(call.call.as_ref(), call.args.as_deref()),
                // `$object(...)`, `[$object, 'name'](...)` and alike may reach any method
                Node::ExprFunctionCall(call)
                    if !matches!(call.function, Some(Node::Name(_) | Node::NameFullyQualified(_))) =>
                {
                    self.record(None, call.args.as_deref());
                }
                _ => {}
            }
            true
        });
    }

    /// Folds in a collector of other files.
    pub fn merge(&mut self, other: CallCollector) {
        for (method_name, argument_names) in other.names {
            self.names.entry(method_name).or_default().extend(argument_names);
        }
    }

    fn record(&mut self, method: Option<&Node<'_>>, arguments: Option<&[Node<'_>]>) {
        let method_name = nodeutil::identifier_name(method).map_or_else(|| WILDCARD.to_string(), str::to_lowercase);
        for argument in arguments.unwrap_or_default() {
            let Node::Argument(argument) = argument else {
                continue;
            };
            let argument_name = if argument.variadic_tkn.is_some() && argument.expr.is_some() {
                WILDCARD
            } else if argument.name.is_some() {
                nodeutil::identifier_name(argument.name.as_ref()).unwrap_or_default()
            } else {
                ""
            };
            if argument_name.is_empty() {
                continue;
            }
            self.names
                .entry(method_name.clone())
                .or_default()
                .insert(argument_name.to_string());
        }
    }

    /// The argument names any call may pass to the method, those of calls
    /// through a computed name included.
    fn named_arguments(&self, lower_name: &str) -> HashSet<&str> {
        [lower_name, WILDCARD]
            .iter()
            .filter_map(|key| self.names.get(*key))
            .flatten()
            .map(String::as_str)
            .collect()
    }
}

/// Removes unused trailing parameters of public methods on final classes.
#[derive(Default)]
pub struct RemoveUnusedPublicMethodParam {
    collector: Option<Arc<CallCollector>>,
    treat_classes_as_final: bool,
}

impl RemoveUnusedPublicMethodParam {
    pub fn new() -> Self {
        Self::default()
    }

    /// Checks named arguments against the calls of the whole project.
    pub fn with_collector(collector: Arc<CallCollector>) -> Self {
        RemoveUnusedPublicMethodParam {
            collector: Some(collector),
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

impl Rule for RemoveUnusedPublicMethodParam {
    fn name(&self) -> &'static str {
        "remove-unused-public-method-param"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let file_wide;
        let collector = match self.collector.as_deref() {
            Some(collector) => collector,
            None => {
                let mut collector = CallCollector::new();
                collector.collect(root);
                file_wide = collector;
                &file_wide
            }
        };
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if class.name.is_none()
                || !classscope::has_final_modifier(class) && !self.treats_as_final(class)
                || has_attributes(class.attr_groups.as_deref())
                || class.extends.is_some()
                || class
                    .implements
                    .as_ref()
                    .is_some_and(|implements| !implements.is_empty())
                || class
                    .stmts
                    .iter()
                    .flatten()
                    .any(|statement| matches!(statement, Node::StmtTraitUse(_)))
            {
                return true;
            }
            for statement in class.stmts.iter_mut().flatten() {
                let Node::StmtClassMethod(method) = statement else {
                    continue;
                };
                if !is_public(method)
                    || has_attributes(method.attr_groups.as_deref())
                    || method.params.as_ref().is_none_or(|params| params.is_empty())
                {
                    continue;
                }
                let Some(name) = nodeutil::identifier_name(method.name.as_ref()) else {
                    continue;
                };
                let lower_name = name.to_lowercase();
                if lower_name != "__invoke" && lower_name.starts_with("__") {
                    continue;
                }
                let named_arguments = collector.named_arguments(&lower_name);
                changed |= remove_trailing_params(arena, method, &named_arguments);
            }
            true
        });
        changed
    }
}

/// Drops the unused parameters no used parameter follows, unless a call passes
/// one of them by name, reporting whether it did.
fn remove_trailing_params<'a>(
    arena: &'a php_parser::ast::Arena,
    method: &mut StmtClassMethod<'a>,
    named_arguments: &HashSet<&str>,
) -> bool {
    let (unused, _) = paramremove::unused_params(method);
    let params = method.params.as_deref().unwrap_or_default();
    let mut drop = Vec::new();
    let mut names = HashSet::new();
    for index in (0..params.len()).rev() {
        if !unused.contains(&index) {
            break;
        }
        if is_bound_to_caller(&params[index]) {
            return false;
        }
        let name = parameter_name(&params[index]);
        if named_arguments.contains(WILDCARD) || named_arguments.contains(name.strip_prefix('$').unwrap_or(name)) {
            return false;
        }
        drop.push(index);
        names.insert(name.to_string());
    }
    if drop.is_empty() || !paramremove::can_remove_param_tags(method, &names) {
        return false;
    }
    paramremove::remove_params(arena, method, &drop);
    paramremove::remove_param_tags(arena, method, &names);
    true
}

fn parameter_name<'a>(node: &Node<'a>) -> &'a str {
    let Node::Parameter(parameter) = node else {
        return "";
    };
    let Some(Node::ExprVariable(variable)) = parameter.var.as_ref() else {
        return "";
    };
    nodeutil::identifier_name(variable.name.as_ref()).unwrap_or_default()
}

fn is_public(method: &StmtClassMethod<'_>) -> bool {
    !nodeutil::has_modifier(method, "abstract")
        && !nodeutil::has_modifier(method, "private")
        && !nodeutil::has_modifier(method, "protected")
        && matches!(method.stmt, Some(Node::StmtStmtList(_)))
}

fn has_attributes(attribute_groups: Option<&[Node<'_>]>) -> bool {
    attribute_groups.is_some_and(|groups| !groups.is_empty())
}

/// Whether the parameter has an attribute or is passed by reference.
fn is_bound_to_caller(node: &Node<'_>) -> bool {
    matches!(node, Node::Parameter(parameter)
        if parameter.ampersand_tkn.is_some() || has_attributes(parameter.attr_groups.as_deref()))
}

#[cfg(test)]
mod tests {
    use super::RemoveUnusedPublicMethodParam;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveUnusedPublicMethodParam::new(), source, expected);
    }

    #[test]
    fn treats_classes_as_final() {
        let mut rule = RemoveUnusedPublicMethodParam::new();
        rule.treat_classes_as_final();
        assert_rule(
            &rule,
            "<?php\nclass SomeClass { public function run($a, $b) { echo $a; } }\nabstract class Other { public function run($a, $b) { echo $a; } }",
            "<?php\nclass SomeClass { public function run($a) { echo $a; } }\nabstract class Other { public function run($a, $b) { echo $a; } }",
        );
    }

    #[test]
    fn drops_a_trailing_unused_parameter() {
        check(
            "<?php\nfinal class SomeClass { public function run($a, $b) { echo $a; } }",
            "<?php\nfinal class SomeClass { public function run($a) { echo $a; } }",
        );
    }

    #[test]
    fn drops_the_param_tag() {
        check(
            "<?php\nfinal class SomeClass {\n    /**\n     * @param string $a\n     * @param string $b\n     */\n    public function run($a, $b) { echo $a; }\n}",
            "<?php\nfinal class SomeClass {\n    /**\n     * @param string $a\n     */\n    public function run($a) { echo $a; }\n}",
        );
    }

    #[test]
    fn drops_every_trailing_unused_parameter_of_invoke() {
        check(
            "<?php\nfinal class SomeClass { public function __invoke($a, $b) {} }",
            "<?php\nfinal class SomeClass { public function __invoke() {} }",
        );
    }

    #[test]
    fn keeps_an_unused_parameter_in_the_middle() {
        check(
            "<?php\nfinal class SomeClass { public function run($a, $b, $c) { echo $a, $c; } }",
            "<?php\nfinal class SomeClass { public function run($a, $b, $c) { echo $a, $c; } }",
        );
    }

    #[test]
    fn keeps_a_non_final_class() {
        check(
            "<?php\nclass SomeClass { public function run($a, $b) { echo $a; } }",
            "<?php\nclass SomeClass { public function run($a, $b) { echo $a; } }",
        );
    }

    #[test]
    fn keeps_a_class_with_a_parent() {
        check(
            "<?php\nfinal class SomeClass extends Base { public function run($a, $b) { echo $a; } }",
            "<?php\nfinal class SomeClass extends Base { public function run($a, $b) { echo $a; } }",
        );
    }

    #[test]
    fn keeps_a_class_with_an_interface() {
        check(
            "<?php\nfinal class SomeClass implements Runner { public function run($a, $b) { echo $a; } }",
            "<?php\nfinal class SomeClass implements Runner { public function run($a, $b) { echo $a; } }",
        );
    }

    #[test]
    fn keeps_a_class_using_a_trait() {
        check(
            "<?php\nfinal class SomeClass { use Runs; public function run($a, $b) { echo $a; } }",
            "<?php\nfinal class SomeClass { use Runs; public function run($a, $b) { echo $a; } }",
        );
    }

    #[test]
    fn keeps_private_protected_and_magic_methods() {
        check(
            "<?php\nfinal class SomeClass { private function a($a) {} protected function b($b) {} public function __construct(private string $c, $d) {} public function __call($name, $arguments) {} }",
            "<?php\nfinal class SomeClass { private function a($a) {} protected function b($b) {} public function __construct(private string $c, $d) {} public function __call($name, $arguments) {} }",
        );
    }

    #[test]
    fn keeps_the_invoke_of_a_message_handler() {
        check(
            "<?php\nuse Symfony\\Component\\Messenger\\Attribute\\AsMessageHandler;\n#[AsMessageHandler]\nfinal readonly class Handler { public function __invoke(string $name): void {} }",
            "<?php\nuse Symfony\\Component\\Messenger\\Attribute\\AsMessageHandler;\n#[AsMessageHandler]\nfinal readonly class Handler { public function __invoke(string $name): void {} }",
        );
    }

    #[test]
    fn keeps_the_invoke_of_an_event_listener() {
        check(
            "<?php\n#[AsEventListener]\nfinal class Listener { public function __invoke(SomeEvent $event): void {} }",
            "<?php\n#[AsEventListener]\nfinal class Listener { public function __invoke(SomeEvent $event): void {} }",
        );
    }

    #[test]
    fn keeps_a_named_method_of_a_message_handler() {
        check(
            "<?php\n#[AsMessageHandler(method: 'handle')]\nfinal class Handler { public function handle(SomeMessage $message): void {} }",
            "<?php\n#[AsMessageHandler(method: 'handle')]\nfinal class Handler { public function handle(SomeMessage $message): void {} }",
        );
    }

    #[test]
    fn keeps_a_method_with_an_attribute() {
        check(
            "<?php\nfinal class SomeController { #[Route('/post/{id}')] public function show(string $id): void {} }",
            "<?php\nfinal class SomeController { #[Route('/post/{id}')] public function show(string $id): void {} }",
        );
    }

    #[test]
    fn keeps_a_parameter_with_an_attribute() {
        check(
            "<?php\nfinal class SomeClass { public function run($a, #[MapEntity] $b) { echo $a; } }",
            "<?php\nfinal class SomeClass { public function run($a, #[MapEntity] $b) { echo $a; } }",
        );
    }

    #[test]
    fn keeps_a_by_reference_parameter() {
        check(
            "<?php\nfinal class SomeClass { public function run($a, &$b) { echo $a; } }",
            "<?php\nfinal class SomeClass { public function run($a, &$b) { echo $a; } }",
        );
    }

    #[test]
    fn keeps_a_body_reading_its_arguments() {
        check(
            "<?php\nfinal class SomeClass { public function run($a) { return func_get_args(); } }",
            "<?php\nfinal class SomeClass { public function run($a) { return func_get_args(); } }",
        );
    }

    #[test]
    fn keeps_a_parameter_a_call_passes_by_name() {
        check(
            "<?php\nfinal class SomeClass { public function run($a, $b) { echo $a; } }\n$some->run(1, b: 2);",
            "<?php\nfinal class SomeClass { public function run($a, $b) { echo $a; } }\n$some->run(1, b: 2);",
        );
    }

    #[test]
    fn keeps_a_method_called_with_unpacked_arguments() {
        check(
            "<?php\nfinal class SomeClass { public function run($a, $b) { echo $a; } }\n$some->run(...$arguments);",
            "<?php\nfinal class SomeClass { public function run($a, $b) { echo $a; } }\n$some->run(...$arguments);",
        );
    }

    #[test]
    fn drops_a_parameter_other_calls_pass_positionally() {
        check(
            "<?php\nfinal class SomeClass { public function run($a, $b) { echo $a; } }\n$some->run(1, 2);\n$other->run(a: 1);",
            "<?php\nfinal class SomeClass { public function run($a) { echo $a; } }\n$some->run(1, 2);\n$other->run(a: 1);",
        );
    }
}
