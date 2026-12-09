//! Removes a configured argument from calls of a method and the parameter from its declarations, a port of
//! Rector's ArgumentRemoverRector. A call is changed only when its receiver is proven the configured class or a
//! subtype, a declaration only in such a class.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Node, StmtClassMethod, is_reserved_type};
use php_parser::visitor::nsresolver::resolved_name;
use serde_json::Value;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope::Kind;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::objecttype::{Resolver, walk};
use rustor_base::rule::internal::{literalvalue, paramremove};

const ARGUMENT_REMOVER_CLASS: &str = "Rector\\Removing\\ValueObject\\ArgumentRemover";

struct Removal {
    class: String,
    method: String,
    position: usize,
    /// Removes the argument or parameter only when it carries this name.
    name: String,
    /// Removes the argument only when its value is one of these keys; none, together with an empty name, removes
    /// it unconditionally.
    values: Option<Vec<String>>,
}

/// Removes the configured arguments and parameters.
#[derive(Default)]
pub struct ArgumentRemover {
    registry: Option<Arc<Registry>>,
    removals: Vec<Removal>,
}

impl ArgumentRemover {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(registry: Option<Arc<Registry>>) -> Self {
        ArgumentRemover {
            registry,
            removals: Vec::new(),
        }
    }

    /// Reads ArgumentRemover objects.
    pub fn configure(&mut self, configuration: &str) -> Result<(), String> {
        let items: Vec<Value> = serde_json::from_str(configuration).map_err(|error| error.to_string())?;
        self.removals.clear();
        for item in &items {
            let field = |name: &str| item.get(name).and_then(Value::as_str).unwrap_or_default();
            if field("@class") != ARGUMENT_REMOVER_CLASS {
                return Err(format!("unsupported configuration {:?}", field("@class")));
            }
            let position = item.get("position").and_then(Value::as_i64);
            let (class_name, method_name) = (field("class"), field("method"));
            let (Some(position), false, false) = (position, class_name.is_empty(), method_name.is_empty()) else {
                return Err(format!("incomplete argument removal {item}"));
            };
            let Ok(position) = usize::try_from(position) else {
                return Err(format!("incomplete argument removal {item}"));
            };
            let mut removal = Removal {
                class: class_name.strip_prefix('\\').unwrap_or(class_name).to_string(),
                method: method_name.to_string(),
                position,
                name: String::new(),
                values: None,
            };
            removal.read_value(item.get("value"))?;
            self.removals.push(removal);
        }
        Ok(())
    }

    fn matching_removals(
        &self,
        resolver: &Resolver<'_, '_, '_>,
        method_name: Option<&Node<'_>>,
        receiver_types: &[String],
    ) -> Vec<usize> {
        let Some(name) = identifier_name(method_name) else {
            return Vec::new();
        };
        self.removals
            .iter()
            .enumerate()
            .filter(|(_, removal)| {
                name.eq_ignore_ascii_case(&removal.method) && resolver.all_subtypes(receiver_types, &removal.class)
            })
            .map(|(index, _)| index)
            .collect()
    }

    /// The positions of the arguments a call loses.
    fn removed_arguments(
        &self,
        resolver: &Resolver<'_, '_, '_>,
        method_name: Option<&Node<'_>>,
        receiver_types: Option<Vec<String>>,
        arguments: Option<&[Node<'_>]>,
    ) -> Vec<usize> {
        let Some(receiver_types) = receiver_types else {
            return Vec::new();
        };
        let arguments = arguments.unwrap_or_default();
        let mut removed = Vec::new();
        for index in self.matching_removals(resolver, method_name, &receiver_types) {
            let removal = &self.removals[index];
            if removal.position >= arguments.len() || !positional_up_to(arguments, removal.position) {
                continue;
            }
            let Node::Argument(argument) = &arguments[removal.position] else {
                continue;
            };
            // a positional argument has no name, so a match by name never applies
            if !removal.name.is_empty() {
                continue;
            }
            if let Some(values) = &removal.values
                && !values.contains(&argument_value_key(argument.expr.as_ref()))
            {
                continue;
            }
            removed.push(removal.position);
        }
        removed
    }
}

impl Removal {
    /// Reads null, a `{"name": ...}` match, or the list of values to match.
    fn read_value(&mut self, raw: Option<&Value>) -> Result<(), String> {
        let Some(raw) = raw.filter(|raw| !raw.is_null()) else {
            return Ok(());
        };
        if let Some(name) = raw.get("name").and_then(Value::as_str) {
            self.name = name.to_string();
            return Ok(());
        }
        let items: Vec<&Value> = match raw {
            Value::Array(items) => items.iter().collect(),
            Value::Object(items) => items.values().collect(),
            _ => return Err(format!("unsupported argument value {raw}")),
        };
        let mut values = Vec::new();
        for item in items {
            values.push(literalvalue::from_json(item)?.key);
        }
        self.values = Some(values);
        Ok(())
    }
}

impl Rule for ArgumentRemover {
    fn name(&self) -> &'static str {
        "argument-remover"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self.removals.is_empty() {
            return false;
        }
        let arena = context.arena;

        let mut call_removals: HashMap<usize, Vec<usize>> = HashMap::new();
        let mut method_removals: Vec<(usize, Vec<usize>)> = Vec::new();
        {
            let resolver = Resolver::with_class_registry(root, self.registry.as_deref());
            walk(root, &mut |node, scope| {
                let removed = match node {
                    Node::ExprMethodCall(call) => self.removed_arguments(
                        &resolver,
                        call.method.as_ref(),
                        call.var.as_ref().and_then(|var| resolver.object_types(var, scope)),
                        call.args.as_deref(),
                    ),
                    Node::ExprNullsafeMethodCall(call) => self.removed_arguments(
                        &resolver,
                        call.method.as_ref(),
                        call.var.as_ref().and_then(|var| resolver.object_types(var, scope)),
                        call.args.as_deref(),
                    ),
                    Node::ExprStaticCall(call) => self.removed_arguments(
                        &resolver,
                        call.call.as_ref(),
                        call.class.as_ref().and_then(|class| resolver.class_types(class, scope)),
                        call.args.as_deref(),
                    ),
                    Node::StmtClassMethod(method) => {
                        if matches!(scope.kind, Kind::Class | Kind::Interface | Kind::Enum) {
                            let removals = self.matching_removals(
                                &resolver,
                                method.name.as_ref(),
                                std::slice::from_ref(&scope.class_name),
                            );
                            if !removals.is_empty() {
                                method_removals.push((address(node), removals));
                            }
                        }
                        return;
                    }
                    _ => return,
                };
                if !removed.is_empty() {
                    call_removals.insert(address(node), removed);
                }
            });
        }

        // calls first, so a parameter only forwarded to a call that loses it counts as unused by the time its
        // declaration is checked
        let changed = !call_removals.is_empty();
        if changed {
            inspect_mut(root, &mut |node| {
                let Some(removed) = call_removals.get(&address(node)) else {
                    return true;
                };
                match node {
                    Node::ExprMethodCall(call) => paramremove::remove_items(
                        arena,
                        &mut call.args,
                        &mut call.separator_tkns,
                        &mut call.close_parenthesis_tkn,
                        removed,
                    ),
                    Node::ExprNullsafeMethodCall(call) => paramremove::remove_items(
                        arena,
                        &mut call.args,
                        &mut call.separator_tkns,
                        &mut call.close_parenthesis_tkn,
                        removed,
                    ),
                    Node::ExprStaticCall(call) => paramremove::remove_items(
                        arena,
                        &mut call.args,
                        &mut call.separator_tkns,
                        &mut call.close_parenthesis_tkn,
                        removed,
                    ),
                    _ => {}
                }
                true
            });
        }

        if method_removals.is_empty() {
            return changed;
        }
        let method_removals: HashMap<usize, Vec<usize>> = method_removals.into_iter().collect();
        let mut parameter_removals: HashMap<usize, Vec<usize>> = HashMap::new();
        inspect(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node
                && let Some(removals) = method_removals.get(&address(node))
            {
                let removed = self.removed_parameters(method, removals);
                if !removed.is_empty() {
                    parameter_removals.insert(address(node), removed);
                }
            }
            true
        });
        if parameter_removals.is_empty() {
            return changed;
        }
        inspect_mut(root, &mut |node| {
            if let Some(removed) = parameter_removals.get(&address(node))
                && let Node::StmtClassMethod(method) = node
            {
                paramremove::remove_items(
                    arena,
                    &mut method.params,
                    &mut method.separator_tkns,
                    &mut method.close_parenthesis_tkn,
                    removed,
                );
            }
            true
        });
        true
    }
}

impl ArgumentRemover {
    /// The configured parameters a matching declaration loses. One its body still reads stays, and so does a
    /// promoted, by-reference or variadic one; a match by value never applies to a declaration.
    fn removed_parameters(&self, method: &StmtClassMethod<'_>, removals: &[usize]) -> Vec<usize> {
        let removable = removable_parameters(method);
        let params = method.params.as_deref().unwrap_or_default();
        let mut removed = Vec::new();
        for &index in removals {
            let removal = &self.removals[index];
            if removal.values.is_some() || !removable.contains(&removal.position) {
                continue;
            }
            if !removal.name.is_empty() && parameter_name(params.get(removal.position)) != format!("${}", removal.name)
            {
                continue;
            }
            removed.push(removal.position);
        }
        removed
    }
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

/// Reads a literal, or a class constant as the `Foo::BAR` string Rector falls back to when it cannot resolve the
/// constant.
fn argument_value_key(expr: Option<&Node<'_>>) -> String {
    let Some(expr) = expr else {
        return String::new();
    };
    if let Node::ExprClassConstFetch(fetch) = expr {
        let class_name = fetch.class.as_ref().and_then(resolved_name);
        let constant_name = identifier_name(fetch.r#const.as_ref());
        let (Some(class_name), Some(constant_name)) = (class_name, constant_name) else {
            return String::new();
        };
        if is_reserved_type(class_name) {
            return String::new();
        }
        if constant_name.eq_ignore_ascii_case("class") {
            return literalvalue::Value::string(class_name.as_bytes()).key;
        }
        return literalvalue::Value::string(format!("{class_name}::{constant_name}").as_bytes()).key;
    }
    literalvalue::from_expr(expr).map(|value| value.key).unwrap_or_default()
}

fn removable_parameters(method: &StmtClassMethod<'_>) -> HashSet<usize> {
    if matches!(method.stmt, Some(Node::StmtStmtList(_))) {
        return paramremove::unused_params(method).0.into_iter().collect();
    }
    method
        .params
        .iter()
        .flatten()
        .enumerate()
        .filter(|(_, parameter)| {
            matches!(parameter, Node::Parameter(parameter)
                if parameter.modifiers.as_ref().is_none_or(|modifiers| modifiers.is_empty())
                    && parameter.ampersand_tkn.is_none()
                    && parameter.variadic_tkn.is_none())
        })
        .map(|(index, _)| index)
        .collect()
}

fn parameter_name<'a>(parameter: Option<&Node<'a>>) -> &'a str {
    match parameter {
        Some(Node::Parameter(parameter)) => match &parameter.var {
            Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()).unwrap_or_default(),
            _ => "",
        },
        _ => "",
    }
}

/// Whether the arguments through position are plain positional ones, so the index is the parameter position; a
/// named or spread argument, or a placeholder, breaks that.
fn positional_up_to(arguments: &[Node<'_>], position: usize) -> bool {
    arguments[..=position].iter().all(|argument| {
        matches!(argument, Node::Argument(argument)
            if argument.name.is_none()
                && argument.variadic_tkn.is_none()
                && argument.placeholder_tkn.is_none()
                && argument.expr.is_some())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, with_root};

    /// Stands in for the Source directory of Rector's fixtures, declared in another file and known through the
    /// registry.
    const SOURCES: &str = r"<?php
namespace Source;
class Persister {}
abstract class RemoveInTheMiddle {}
class Yaml
{
    public const KEPT_CONSTANT = 2;
    public static function parse($input, $flags) {}
}";

    const CONFIGURATION: &str = r#"[
	{"@class": "Rector\\Removing\\ValueObject\\ArgumentRemover", "class": "Source\\Persister", "method": "getSelectJoinColumnSQL", "position": 4, "value": null},
	{"@class": "Rector\\Removing\\ValueObject\\ArgumentRemover", "class": "Source\\Yaml", "method": "parse", "position": 1, "value": ["Symfony\\Component\\Yaml\\Yaml::PARSE_KEYS_AS_STRINGS", "hey", 55, 5.5]},
	{"@class": "Rector\\Removing\\ValueObject\\ArgumentRemover", "class": "Source\\RemoveInTheMiddle", "method": "run", "position": 1, "value": {"name": "second"}}
]"#;

    fn rule(source: &str, configuration: &str) -> ArgumentRemover {
        let mut registry = Registry::new();
        with_root(SOURCES, |_, root| registry.collect(root));
        with_root(source, |_, root| registry.collect(root));
        let mut rule = ArgumentRemover::with_registry(Some(Arc::new(registry)));
        if !configuration.is_empty() {
            rule.configure(configuration).expect("configure");
        }
        rule
    }

    fn check(source: &str, expected: &str) {
        assert_rule(&rule(source, CONFIGURATION), source, expected);
    }

    #[test]
    fn removes_the_parameter_and_the_argument_of_a_parent_call() {
        check(
            r#"<?php
namespace App;

class SomePersister extends \Source\Persister
{
    public function getSelectJoinColumnSQL($tableAlias, $joinColumnName, $quotedColumnName, $type, $className)
    {
        return parent::getSelectJoinColumnSQL($tableAlias, $joinColumnName, $quotedColumnName, $type, $className);
    }
}"#,
            r#"<?php
namespace App;

class SomePersister extends \Source\Persister
{
    public function getSelectJoinColumnSQL($tableAlias, $joinColumnName, $quotedColumnName, $type)
    {
        return parent::getSelectJoinColumnSQL($tableAlias, $joinColumnName, $quotedColumnName, $type);
    }
}"#,
        );
    }

    #[test]
    fn removes_an_argument_matching_one_of_the_values() {
        check(
            r#"<?php
use Source\Yaml;

function argumentRemover()
{
    Yaml::parse($yaml, Symfony\Component\Yaml\Yaml::PARSE_KEYS_AS_STRINGS);
    Yaml::parse($yaml, Yaml::KEPT_CONSTANT);
    Yaml::parse($yaml, 55);
    Yaml::parse($yaml, 56);
    Yaml::parse($yaml, 'hey');
    Yaml::parse($yaml, "hey");
    Yaml::parse($yaml, 'hi');
    Yaml::parse($yaml, 5.5);
    Yaml::parse($yaml, 55.0);
}"#,
            r#"<?php
use Source\Yaml;

function argumentRemover()
{
    Yaml::parse($yaml);
    Yaml::parse($yaml, Yaml::KEPT_CONSTANT);
    Yaml::parse($yaml);
    Yaml::parse($yaml, 56);
    Yaml::parse($yaml);
    Yaml::parse($yaml);
    Yaml::parse($yaml, 'hi');
    Yaml::parse($yaml);
    Yaml::parse($yaml, 55.0);
}"#,
        );
    }

    #[test]
    fn removes_a_parameter_by_its_name() {
        check(
            r#"<?php
namespace App;

use Source\RemoveInTheMiddle;

final class RemoveInMiddle extends RemoveInTheMiddle
{
    public function run($first, $second, $third)
    {
    }
}"#,
            r#"<?php
namespace App;

use Source\RemoveInTheMiddle;

final class RemoveInMiddle extends RemoveInTheMiddle
{
    public function run($first, $third)
    {
    }
}"#,
        );
    }

    #[test]
    fn removes_the_argument_of_a_call_on_a_typed_parameter() {
        check(
            r#"<?php
function run(\Source\Persister $persister)
{
    $persister->getSelectJoinColumnSQL($a, $b, $c, $d, $e);
}"#,
            r#"<?php
function run(\Source\Persister $persister)
{
    $persister->getSelectJoinColumnSQL($a, $b, $c, $d);
}"#,
        );
    }

    #[test]
    fn skips_a_call_whose_receiver_is_not_proven() {
        let source = r#"<?php
function run($persister)
{
    $persister->getSelectJoinColumnSQL($a, $b, $c, $d, $e);
}"#;
        check(source, source);
    }

    #[test]
    fn skips_a_parameter_the_body_still_reads() {
        let source = r#"<?php
final class RemoveInMiddle extends \Source\RemoveInTheMiddle
{
    public function run($first, $second, $third)
    {
        return $second;
    }
}"#;
        check(source, source);
    }

    #[test]
    fn skips_a_parameter_of_another_name_and_a_class_outside_the_hierarchy() {
        let source = r#"<?php
final class Renamed extends \Source\RemoveInTheMiddle
{
    public function run($first, $other, $third)
    {
    }
}
final class Unrelated
{
    public function run($first, $second, $third)
    {
    }
}"#;
        check(source, source);
    }

    #[test]
    fn skips_named_and_spread_arguments() {
        let source = r#"<?php \Source\Yaml::parse(flags: 55, input: $yaml); \Source\Yaml::parse(...$arguments);"#;
        check(source, source);
    }

    #[test]
    fn apply_without_configuration() {
        let source = r"<?php \Source\Yaml::parse($yaml, 55);";
        assert_rule(&rule(source, ""), source, source);
    }

    #[test]
    fn configure_rejects_unknown_value_object() {
        let mut rule = ArgumentRemover::new();
        assert!(
            rule.configure(r#"[{"@class": "Other", "class": "A", "method": "b", "position": 0}]"#)
                .is_err()
        );
    }
}
