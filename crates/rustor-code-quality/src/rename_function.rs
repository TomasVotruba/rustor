//! Renames calls to configured functions, a port of Rector's
//! RenameFunctionRector.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Arena, ExprFunctionCall, IntoNode, Name, Node, Root, Vec};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, identifier_name, name_part, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token};
use rustor_base::rule::internal::tokens::Trivia;

/// Renames each call to an old function to its configured new name.
#[derive(Default)]
pub struct RenameFunction {
    /// Keyed by the lowercased old name, as function names are
    /// case-insensitive.
    old_to_new_function: HashMap<String, String>,
}

impl RenameFunction {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads the old to new function name map.
    pub fn configure(&mut self, configuration: &str) -> Result<(), String> {
        let trimmed = configuration.trim();
        let mut old_to_new_function = HashMap::<String, String>::new();
        if !trimmed.is_empty() && trimmed != "[]" && trimmed != "null" {
            old_to_new_function = serde_json::from_str(trimmed).map_err(|error| error.to_string())?;
        }
        self.old_to_new_function = old_to_new_function
            .into_iter()
            .map(|(old_function, new_function)| (old_function.to_lowercase(), new_function))
            .collect();
        Ok(())
    }

    /// Renames the call when the name it resolves to, as Rector resolves it,
    /// is configured: the name as written, unless an unqualified call inside
    /// a namespace reaches a function declared in that namespace. Returns whether it renamed.
    fn rename_call<'a>(
        &self,
        arena: &'a Arena,
        call: &mut ExprFunctionCall<'a>,
        namespace: &str,
        declared_functions: &HashSet<String>,
    ) -> bool {
        let Some(function) = &call.function else {
            return false;
        };
        let Some(mut called_name) = written_name(function) else {
            return false;
        };
        if matches!(function, Node::Name(_)) && !namespace.is_empty() && !called_name.contains('\\') {
            let namespaced_name = format!("{namespace}\\{called_name}");
            if declared_functions.contains(&namespaced_name.to_lowercase()) {
                called_name = namespaced_name;
            }
        }
        let Some(new_function) = self.old_to_new_function.get(&called_name.to_lowercase()) else {
            return false;
        };
        let leading = leading_token(function).and_then(|token| token.free_floating);
        call.function = Some(new_name(arena, new_function, leading));
        true
    }
}

impl Rule for RenameFunction {
    fn name(&self) -> &'static str {
        "rename-function"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self.old_to_new_function.is_empty() {
            return false;
        }
        let Node::Root(file) = root else {
            return false;
        };
        let arena = context.arena;
        let declared_functions = collect_declared_functions(file);
        let mut changed = false;
        each_in_namespace(file, &mut |node, namespace| {
            inspect_mut(node, &mut |child| {
                if let Node::ExprFunctionCall(call) = child {
                    changed |= self.rename_call(arena, call, namespace, &declared_functions);
                }
                true
            });
        });
        changed
    }
}

/// The parts of a name as written, joined, without a leading backslash or
/// namespace keyword.
fn written_name(name: &Node<'_>) -> Option<String> {
    let parts = match name {
        Node::Name(name) => &name.parts,
        Node::NameFullyQualified(name) => &name.parts,
        Node::NameRelative(name) => &name.parts,
        _ => return None,
    };
    let mut values = std::vec::Vec::new();
    for part in parts.iter().flatten() {
        let Node::NamePart(part) = part else {
            return None;
        };
        values.push(text(part.value));
    }
    (!values.is_empty()).then(|| values.join("\\"))
}

/// A fully qualified name when the new function is namespaced, and a plain
/// one otherwise, as Rector builds it.
fn new_name<'a>(arena: &'a Arena, function: &str, leading: Trivia<'a>) -> Node<'a> {
    if function.contains('\\') {
        return fully_qualified_name(arena, function, leading);
    }
    let mut parts = Vec::new_in(arena);
    parts.push(name_part(arena, function, leading));
    Name {
        parts: Some(parts),
        ..Default::default()
    }
    .node(arena)
}

/// The lowercased fully qualified names of the functions the file declares,
/// standing in for the reflection Rector asks.
fn collect_declared_functions(file: &mut Root<'_>) -> HashSet<String> {
    let mut declared = HashSet::new();
    each_in_namespace(file, &mut |node, namespace| {
        inspect(node, &mut |child| {
            if let Node::StmtFunction(function) = child
                && let Some(name) = identifier_name(function.name.as_ref())
            {
                let name = if namespace.is_empty() {
                    name.to_string()
                } else {
                    format!("{namespace}\\{name}")
                };
                declared.insert(name.to_lowercase());
            }
            true
        });
    });
    declared
}

/// Calls visit for every top-level statement with the namespace it sits in,
/// covering both the braced and the semicolon namespace syntax.
fn each_in_namespace<'a>(file: &mut Root<'a>, visit: &mut dyn FnMut(&mut Node<'a>, &str)) {
    let mut namespace = String::new();
    for statement in file.stmts.iter_mut().flatten() {
        let Node::StmtNamespace(namespace_node) = statement else {
            visit(statement, &namespace);
            continue;
        };
        namespace = namespace_node.name.as_ref().and_then(written_name).unwrap_or_default();
        for child in namespace_node.stmts.iter_mut().flatten() {
            visit(child, &namespace);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::RenameFunction;
    use rustor_base::testing::assert_rule;

    const CONFIGURATION: &str =
        r#"{"view": "Laravel\\Templating\\render", "sprintf": "Safe\\sprintf", "abc2": "abc", "sizeof": "count"}"#;

    fn check(source: &str, expected: &str) {
        let mut rule = RenameFunction::new();
        rule.configure(CONFIGURATION).expect("configuration");
        assert_rule(&rule, source, expected);
    }

    #[test]
    fn renames_a_call_to_a_namespaced_function_fully_qualified() {
        check(
            "<?php
namespace App;

class Fixture
{
    public function someMethod()
    {
        view('template', []);
    }
}",
            "<?php
namespace App;

class Fixture
{
    public function someMethod()
    {
        \\Laravel\\Templating\\render('template', []);
    }
}",
        );
    }

    #[test]
    fn matches_the_old_name_case_insensitively() {
        check(
            "<?php $this->setName(sprINTf('One %s', 'two'));",
            "<?php $this->setName(\\Safe\\sprintf('One %s', 'two'));",
        );
    }

    #[test]
    fn renames_to_a_global_function_unqualified() {
        check(
            "<?php for ($i=0;$n=sizeof($files),$i<$n;$i++) {}",
            "<?php for ($i=0;$n=count($files),$i<$n;$i++) {}",
        );
    }

    #[test]
    fn renames_a_call_in_a_function_body_of_the_global_namespace() {
        check(
            "<?php\nfunction insertorder() {\n    if (abc2()) {\n        return false;\n    }\n}",
            "<?php\nfunction insertorder() {\n    if (abc()) {\n        return false;\n    }\n}",
        );
    }

    #[test]
    fn renames_a_root_qualified_call() {
        check("<?php \\sizeof($items);", "<?php count($items);");
    }

    #[test]
    fn skips_an_unqualified_call_reaching_a_function_declared_in_the_namespace() {
        let source = "<?php\nnamespace App;\n\nfunction view() {}\n\nview();";
        check(source, source);
    }

    #[test]
    fn skips_a_qualified_call_to_a_namespaced_function_of_the_same_name() {
        let source = "<?php Other\\view();";
        check(source, source);
    }

    #[test]
    fn skips_a_dynamic_call() {
        let source = "<?php $view();";
        check(source, source);
    }

    #[test]
    fn without_configuration_changes_nothing() {
        let source = "<?php view('template');";
        assert_rule(&RenameFunction::new(), source, source);
    }
}
