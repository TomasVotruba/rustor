//! Rewrites the PHP 8.2 standalone `null`, `true` and `false` return types, and `true` inside a nullable or union
//! type, to types PHP 8.1 accepts, keeping the precise type as a `@return` tag on functions and methods.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, Node, StmtClassMethod};
use php_parser::token::Token;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope::Kind;
use rustor_base::rule::internal::docblock::{
    add_tags, count_tags, doc_comment, function_leading_token_mut, method_leading_token_mut,
};
use rustor_base::rule::internal::downgrade::node_id;
use rustor_base::rule::internal::nodeutil::name_text;
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token, set_leading_trivia, token_text};
use rustor_base::rule::internal::scope::{self, Scope};
use rustor_base::rule::internal::snippet::parse_statements;

/// Widens null/true/false return types.
pub struct DowngradeStandaloneNullTrueFalseReturnType {
    collector: Arc<Collector>,
}

impl DowngradeStandaloneNullTrueFalseReturnType {
    /// Reads parent method signatures from the collector.
    pub fn with_collector(collector: Arc<Collector>) -> Self {
        DowngradeStandaloneNullTrueFalseReturnType { collector }
    }
}

/// The native type replacing a return type, and the docblock type keeping its meaning.
struct Change {
    native: String,
    doc_type: String,
}

impl Rule for DowngradeStandaloneNullTrueFalseReturnType {
    fn name(&self) -> &'static str {
        "downgrade-standalone-null-true-false-return-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["null", "true", "false"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changes = HashMap::new();
        scope::walk(root, &mut |node, scope| {
            let change = match node {
                Node::StmtFunction(function) => self.replacement(function.return_type.as_ref(), None, scope),
                Node::StmtClassMethod(method) => self.replacement(method.return_type.as_ref(), Some(method), scope),
                Node::ExprClosure(closure) => self.replacement(closure.return_type.as_ref(), None, scope),
                Node::ExprArrowFunction(arrow) => self.replacement(arrow.return_type.as_ref(), None, scope),
                _ => None,
            };
            if let Some(change) = change {
                changes.insert(node_id(node), change);
            }
        });
        if changes.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Some(change) = changes.get(&node_id(node)) else {
                return true;
            };
            match node {
                Node::StmtFunction(function) => {
                    if let Some(replacement) = replacement_type(arena, &change.native, function.return_type.as_ref())
                        && add_return_tag(arena, function_leading_token_mut(function), &change.doc_type)
                    {
                        function.return_type = Some(replacement);
                        changed = true;
                    }
                }
                Node::StmtClassMethod(method) => {
                    if let Some(replacement) = replacement_type(arena, &change.native, method.return_type.as_ref())
                        && add_return_tag(arena, method_leading_token_mut(method), &change.doc_type)
                    {
                        method.return_type = Some(replacement);
                        changed = true;
                    }
                }
                Node::ExprClosure(closure) => {
                    if let Some(replacement) = replacement_type(arena, &change.native, closure.return_type.as_ref()) {
                        closure.return_type = Some(replacement);
                        changed = true;
                    }
                }
                Node::ExprArrowFunction(arrow) => {
                    if let Some(replacement) = replacement_type(arena, &change.native, arrow.return_type.as_ref()) {
                        arrow.return_type = Some(replacement);
                        changed = true;
                    }
                }
                _ => {}
            }
            true
        });
        changed
    }
}

impl DowngradeStandaloneNullTrueFalseReturnType {
    /// The change of the return type, none when it needs no change or the replacement cannot be proven.
    fn replacement(
        &self,
        return_type: Option<&Node<'_>>,
        method: Option<&StmtClassMethod<'_>>,
        scope: &Scope<'_, '_>,
    ) -> Option<Change> {
        let return_type = return_type?;
        match return_type {
            Node::Nullable(nullable) => {
                let name = nullable.expr.as_ref().map(keyword).unwrap_or_default();
                if name != "true" && name != "false" {
                    return None;
                }
                return Some(Change {
                    native: "?bool".to_string(),
                    doc_type: format!("{name}|null"),
                });
            }
            Node::Union(_) => return downgrade_union(return_type),
            _ => {}
        }
        let name = keyword(return_type);
        if name != "null" && name != "true" && name != "false" {
            return None;
        }
        let mut native = if name == "null" { "mixed" } else { "bool" }.to_string();
        if let Some(method) = method {
            let inherited = self.inherited_type(method, scope)?;
            if !inherited.is_empty() {
                native = inherited;
            }
        }
        Some(Change { native, doc_type: name })
    }

    /// The union or nullable return type the parent declares for the method, empty when the class has no parent;
    /// none when the parent is out of view or the class implements an interface.
    fn inherited_type(&self, method: &StmtClassMethod<'_>, scope: &Scope<'_, '_>) -> Option<String> {
        let Some(Node::StmtClass(class)) = scope.class_like else {
            return (scope.kind != Kind::Interface).then(String::new);
        };
        if class
            .implements
            .as_ref()
            .is_some_and(|implements| !implements.is_empty())
        {
            return None;
        }
        if class.extends.is_none() {
            return Some(String::new());
        }
        let Some(Node::Identifier(identifier)) = method.name.as_ref() else {
            return None;
        };
        let name = String::from_utf8_lossy(identifier.value.unwrap_or_default());
        let parent_method = self.collector.parent_method(&scope.class_name, &name)?;
        let source = &parent_method.return_type.source;
        if source.starts_with('?') || source.contains('|') {
            return Some(source.clone());
        }
        if !parent_method.return_type.text.is_empty() && source.is_empty() {
            return None;
        }
        Some(String::new())
    }
}

/// Turns each `true`/`false` member into one `bool`.
fn downgrade_union(union: &Node<'_>) -> Option<Change> {
    let Node::Union(typed) = union else {
        return None;
    };
    let mut native_parts: Vec<String> = Vec::new();
    let mut doc_parts: Vec<String> = Vec::new();
    let mut has_null = false;
    let mut changed = false;
    for member in typed.types.iter().flatten() {
        let mut text = keyword(member);
        if text.is_empty() {
            text = token_text(member);
        }
        if text == "null" {
            has_null = true;
        } else {
            doc_parts.push(text.clone());
        }
        if text == "true" || text == "false" {
            text = "bool".to_string();
            changed = true;
        }
        if !native_parts.contains(&text) {
            native_parts.push(text);
        }
    }
    if !changed {
        return None;
    }
    if has_null {
        doc_parts.push("null".to_string());
    }
    Some(Change {
        native: native_parts.join("|"),
        doc_type: doc_parts.join("|"),
    })
}

/// A single-word type name lowercased, empty for anything else.
fn keyword(type_node: &Node<'_>) -> String {
    let Node::Name(name) = type_node else {
        return String::new();
    };
    if name.parts.as_ref().map_or(0, |parts| parts.len()) != 1 {
        return String::new();
    }
    name_text(type_node).to_lowercase()
}

/// Parses a return type, giving it the replaced type's leading whitespace.
fn replacement_type<'a>(arena: &'a Arena, type_text: &str, replaced: Option<&Node<'a>>) -> Option<Node<'a>> {
    let mut statements = parse_statements(arena, &format!("function f(): {type_text} {{}}"))?;
    if statements.len() != 1 {
        return None;
    }
    let Some(Node::StmtFunction(function)) = statements.pop() else {
        return None;
    };
    let mut replacement = function.return_type.take()?;
    if leading_token(&replacement).is_some()
        && let Some(old) = replaced.and_then(leading_token)
    {
        set_leading_trivia(arena, &mut replacement, old.free_floating);
    }
    Some(replacement)
}

/// Writes `@return` unless the docblock carries one already.
fn add_return_tag<'a>(arena: &'a Arena, carrier: Option<&mut &'a Token<'a>>, doc_type: &str) -> bool {
    if let Some((_, comment)) = doc_comment(carrier.as_deref().copied())
        && count_tags(comment, "@return") > 0
    {
        return true;
    }
    add_tags(arena, carrier, &[format!("@return {doc_type}")])
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::version::Version;

    use super::DowngradeStandaloneNullTrueFalseReturnType;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::{assert_rule_as, with_root};

    fn check(source: &str, expected: &str) {
        let mut collector = Collector::new();
        with_root(source, |_, root| collector.collect(root));
        assert_rule_as(
            &DowngradeStandaloneNullTrueFalseReturnType::with_collector(Arc::new(collector)),
            Version::new(8, 2),
            source,
            expected,
        );
    }

    #[test]
    fn widens_a_null_return_type_to_mixed() {
        check(
            "<?php
namespace App;

function run(): null
{
    return null;
}",
            "<?php
namespace App;

/**
 * @return null
 */
function run(): mixed
{
    return null;
}",
        );
    }

    #[test]
    fn widens_a_nullable_true_return_type_to_a_nullable_bool() {
        check(
            "<?php
final class SomeClass
{
    public function run(): ?true
    {
        return null;
    }
}",
            "<?php
final class SomeClass
{
    /**
     * @return true|null
     */
    public function run(): ?bool
    {
        return null;
    }
}",
        );
    }

    #[test]
    fn uses_the_nullable_return_type_of_the_parent_method() {
        check(
            "<?php
class ParentClass
{
    public function getSomeString(): ?string
    {
        return 'test';
    }
}

final class ChildClass extends ParentClass
{
    public function getSomeString(): null
    {
        return null;
    }
}",
            "<?php
class ParentClass
{
    public function getSomeString(): ?string
    {
        return 'test';
    }
}

final class ChildClass extends ParentClass
{
    /**
     * @return null
     */
    public function getSomeString(): ?string
    {
        return null;
    }
}",
        );
    }

    #[test]
    fn widens_a_closure_without_a_docblock() {
        check(
            "<?php $closure = function (): false { return false; };",
            "<?php $closure = function (): bool { return false; };",
        );
    }

    #[test]
    fn skips_a_method_of_a_class_with_an_unknown_parent() {
        check(
            "<?php class SomeClass extends UnknownParent { public function run(): null { return null; } }",
            "<?php class SomeClass extends UnknownParent { public function run(): null { return null; } }",
        );
    }

    #[test]
    fn leaves_other_return_types_untouched() {
        check(
            "<?php function run(): ?string { return null; }",
            "<?php function run(): ?string { return null; }",
        );
    }
}
