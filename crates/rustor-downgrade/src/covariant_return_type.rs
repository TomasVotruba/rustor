//! Widens a return type narrower than the one an ancestor declares back to
//! the ancestor's: covariant return types need PHP 7.4. An `array` narrowing
//! `iterable` keeps its precision in a `@return mixed[]` tag, as Rector writes
//! it. Every ancestor must be read from the scanned files; an ancestor typed
//! with parent or static, or with self anywhere but the direct parent, or a
//! union or self return of the method itself, is left alone.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, IntoNode, Name, Node, Nullable, StmtClassMethod, Union, Vec as ArenaVec};
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::classsignature::{AncestorMethod, Collector, Type};
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::downgrade::{is_native_type_keyword, node_id};
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, identifier_name, name_part, name_text, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token};
use rustor_base::rule::internal::tokens::{Trivia, char_token, with_trivia};

/// Replaces covariant return types with the ancestor's.
pub struct CovariantReturnType {
    collector: Arc<Collector>,
}

impl CovariantReturnType {
    pub fn with_collector(collector: Arc<Collector>) -> Self {
        CovariantReturnType { collector }
    }
}

/// A return type as union members, fully qualified classes with a leading `\`
/// and lowercased keywords; nullable marks a `?T`.
#[derive(Clone, Default)]
struct DeclaredType {
    members: Vec<String>,
    nullable: bool,
}

/// The type a method's return type widens to, and whether a `@return mixed[]`
/// tag goes along.
struct Change {
    widened: DeclaredType,
    add_return_tag: bool,
}

impl Rule for CovariantReturnType {
    fn name(&self) -> &'static str {
        "downgrade-covariant-return-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changes = HashMap::new();
        inspect(root, &mut |node| {
            let (attributes, statements, parent_name) = match node {
                Node::StmtClass(class) => (
                    &class.attributes,
                    &class.stmts,
                    class.extends.as_ref().and_then(resolved_name).unwrap_or_default(),
                ),
                Node::StmtInterface(interface) => (&interface.attributes, &interface.stmts, ""),
                _ => return true,
            };
            let Some(class_name) = attributes_resolved_name(attributes) else {
                return true;
            };
            for statement in statements.iter().flatten() {
                if let Node::StmtClassMethod(method) = statement
                    && let Some(change) = self.change(method, class_name, parent_name)
                {
                    changes.insert(node_id(statement), change);
                }
            }
            true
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
            let Node::StmtClassMethod(method) = node else {
                return true;
            };
            if change.add_return_tag
                && !docblock::add_tags(arena, docblock::leading_token_mut(method), &["@return mixed[]"])
            {
                return true;
            }
            let trivia = method
                .return_type
                .as_ref()
                .and_then(leading_token)
                .and_then(|token| token.free_floating);
            method.return_type = Some(type_node(arena, &change.widened, trivia));
            changed = true;
            true
        });
        changed
    }
}

impl CovariantReturnType {
    fn change(&self, method: &StmtClassMethod<'_>, class_name: &str, parent_name: &str) -> Option<Change> {
        let method_name = identifier_name(method.name.as_ref())?;
        let mut bare = method.return_type.as_ref()?;
        let child_nullable = matches!(bare, Node::Nullable(_));
        if let Node::Nullable(nullable) = bare {
            bare = nullable.expr.as_ref()?;
        }
        let child_type = member_name(bare)?;
        if matches!(child_type.as_str(), "self" | "static" | "parent") {
            return None;
        }

        let (ancestors, complete) = self.collector.ancestor_methods(class_name, method_name);
        if !complete {
            return None;
        }
        let mut widened = self.widened_type(&ancestors, &child_type, parent_name)?;
        if child_nullable && widened.members.len() == 1 && !widened.nullable {
            widened.nullable = true;
        }
        Some(Change {
            widened,
            add_return_tag: child_type == "array" && !child_nullable && !has_return_tag(method),
        })
    }

    /// The type of the first ancestor declaring the method with a different
    /// type that accepts the child's; none when there is none or an ancestor's
    /// type cannot be compared. A `self` return of the parent class names that
    /// class, spelled as the child's `extends` resolves it.
    fn widened_type(
        &self,
        ancestors: &[AncestorMethod<'_>],
        child_type: &str,
        parent_name: &str,
    ) -> Option<DeclaredType> {
        let parent_trimmed = parent_name.strip_prefix('\\').unwrap_or(parent_name);
        for ancestor in ancestors {
            let mut parent_type = parse_declared(&ancestor.method.return_type);
            if parent_type.is_none()
                && ancestor.method.returns_self
                && !parent_name.is_empty()
                && ancestor.class_name == parent_trimmed.to_lowercase()
            {
                parent_type = Some(DeclaredType {
                    members: vec![format!("\\{parent_trimmed}")],
                    nullable: false,
                });
            }
            let parent_type = parent_type?;
            let single = parent_type.members.len() == 1 && !parent_type.nullable;
            if single && parent_type.members[0] == "mixed" {
                return None;
            }
            if single && parent_type.members[0].eq_ignore_ascii_case(child_type) {
                continue;
            }
            if is_nullable_of(&parent_type, child_type) {
                continue;
            }
            if !self.accepts(&parent_type, child_type) {
                continue;
            }
            return Some(parent_type);
        }
        None
    }

    fn accepts(&self, parent_type: &DeclaredType, child_type: &str) -> bool {
        parent_type
            .members
            .iter()
            .any(|member| self.member_accepts(member, child_type))
    }

    fn member_accepts(&self, member: &str, child_type: &str) -> bool {
        if member.eq_ignore_ascii_case(child_type) {
            return true;
        }
        let child_is_class = child_type.starts_with('\\');
        match member {
            "mixed" => true,
            "iterable" => {
                child_type == "array" || (child_is_class && self.collector.is_subtype_of(child_type, "Traversable"))
            }
            "object" => child_is_class,
            "bool" => child_type == "false" || child_type == "true",
            _ => child_is_class && member.starts_with('\\') && self.collector.is_subtype_of(child_type, member),
        }
    }
}

/// Reads an ancestor's return type; none for no type, for self, parent or
/// static, and for an intersection.
fn parse_declared(declared: &Type) -> Option<DeclaredType> {
    let mut source = declared.source.as_str();
    if source.is_empty() || source.contains(['&', '(']) {
        return None;
    }
    let mut parsed = DeclaredType::default();
    if let Some(rest) = source.strip_prefix('?') {
        parsed.nullable = true;
        source = rest;
    }
    for member in source.split('|') {
        let mut member = member.to_string();
        if !member.starts_with('\\') {
            member = member.to_lowercase();
            if matches!(member.as_str(), "static" | "self" | "parent") {
                return None;
            }
        }
        parsed.members.push(member);
    }
    Some(parsed)
}

/// Whether the parent type is the child's made nullable, a widening the child
/// is allowed to narrow on any version.
fn is_nullable_of(parent_type: &DeclaredType, child_type: &str) -> bool {
    let mut contains_null = parent_type.nullable;
    let mut contains_child = false;
    for member in &parent_type.members {
        if member == "null" {
            contains_null = true;
        } else if member.eq_ignore_ascii_case(child_type) {
            contains_child = true;
        }
    }
    contains_null && contains_child
}

/// Spells a single type the way [`parse_declared`] does.
fn member_name(type_node: &Node<'_>) -> Option<String> {
    match type_node {
        Node::Identifier(identifier) => Some(text(identifier.value).to_lowercase()),
        Node::Name(name)
            if name.parts.as_ref().is_some_and(|parts| parts.len() == 1)
                && is_native_type_keyword(&name_text(type_node)) =>
        {
            Some(name_text(type_node).to_lowercase())
        }
        Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_) => {
            let resolved = resolved_name(type_node)?;
            Some(format!("\\{}", resolved.strip_prefix('\\').unwrap_or(resolved)))
        }
        _ => None,
    }
}

fn has_return_tag(method: &StmtClassMethod<'_>) -> bool {
    docblock::doc_comment(docblock::leading_token(method))
        .is_some_and(|(_, comment)| docblock::parse(comment).return_tag.is_some())
}

/// Builds the type, its first token carrying the leading trivia.
fn type_node<'a>(arena: &'a Arena, declared: &DeclaredType, trivia: Trivia<'a>) -> Node<'a> {
    if declared.members.len() == 1 {
        if declared.nullable {
            return Nullable {
                question_tkn: Some(with_trivia(arena, char_token(arena, b'?'), trivia)),
                expr: Some(member_node(arena, &declared.members[0], None)),
                ..Default::default()
            }
            .node(arena);
        }
        return member_node(arena, &declared.members[0], trivia);
    }
    let mut types = ArenaVec::new_in(arena);
    let mut separators = ArenaVec::new_in(arena);
    for (index, member) in declared.members.iter().enumerate() {
        if index == 0 {
            types.push(member_node(arena, member, trivia));
            continue;
        }
        separators.push(char_token(arena, b'|'));
        types.push(member_node(arena, member, None));
    }
    Union {
        types: Some(types),
        separator_tkns: Some(separators),
        ..Default::default()
    }
    .node(arena)
}

fn member_node<'a>(arena: &'a Arena, member: &str, trivia: Trivia<'a>) -> Node<'a> {
    if member.starts_with('\\') {
        return fully_qualified_name(arena, member, trivia);
    }
    let mut parts = ArenaVec::new_in(arena);
    parts.push(name_part(arena, member, trivia));
    Name {
        parts: Some(parts),
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::version::Version;

    use super::CovariantReturnType;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::{assert_rule_as, with_root};

    const HIERARCHY: &str = "<?php\nnamespace App;\nclass ParentType {}\nclass ChildType extends ParentType {}\n";

    fn check(source: &str, expected: &str) {
        let mut collector = Collector::new();
        with_root(source, |_, root| collector.collect(root));
        assert_rule_as(
            &CovariantReturnType::with_collector(Arc::new(collector)),
            Version::new(8, 4),
            source,
            expected,
        );
    }

    #[test]
    fn widens_to_the_parent_type() {
        check(
            &format!(
                "{HIERARCHY}class A\n{{\n    public function run(): ParentType {{}}\n}}\nclass B extends A\n{{\n    public function run(): ChildType {{}}\n}}"
            ),
            &format!(
                "{HIERARCHY}class A\n{{\n    public function run(): ParentType {{}}\n}}\nclass B extends A\n{{\n    public function run(): \\App\\ParentType {{}}\n}}"
            ),
        );
    }

    #[test]
    fn keeps_the_child_nullable() {
        check(
            &format!(
                "{HIERARCHY}class A\n{{\n    public function run(): ?ParentType {{}}\n}}\nclass B extends A\n{{\n    public function run(): ?ChildType {{}}\n}}"
            ),
            &format!(
                "{HIERARCHY}class A\n{{\n    public function run(): ?ParentType {{}}\n}}\nclass B extends A\n{{\n    public function run(): ?\\App\\ParentType {{}}\n}}"
            ),
        );
    }

    #[test]
    fn widens_through_an_extended_interface() {
        check(
            &format!(
                "{HIERARCHY}interface A\n{{\n    public function run(): ParentType;\n}}\ninterface B extends A {{}}\ninterface C extends B\n{{\n    public function run(): ChildType;\n}}"
            ),
            &format!(
                "{HIERARCHY}interface A\n{{\n    public function run(): ParentType;\n}}\ninterface B extends A {{}}\ninterface C extends B\n{{\n    public function run(): \\App\\ParentType;\n}}"
            ),
        );
    }

    #[test]
    fn documents_an_array_narrowing_iterable() {
        check(
            "<?php\nclass A\n{\n    public function run(): iterable {}\n}\nclass B extends A\n{\n    public function run(): array {}\n}",
            "<?php\nclass A\n{\n    public function run(): iterable {}\n}\nclass B extends A\n{\n    /**\n     * @return mixed[]\n     */\n    public function run(): iterable {}\n}",
        );
    }

    #[test]
    fn leaves_a_non_nullable_override_of_a_nullable_type_untouched() {
        check(
            "<?php\ninterface A\n{\n    public function run(): ?array;\n}\nclass B implements A\n{\n    public function run(): array {}\n}",
            "<?php\ninterface A\n{\n    public function run(): ?array;\n}\nclass B implements A\n{\n    public function run(): array {}\n}",
        );
    }

    #[test]
    fn leaves_the_same_type_untouched() {
        check(
            "<?php\nclass A\n{\n    public function run(): ?string {}\n}\nclass B extends A\n{\n    public function run(): ?string {}\n}",
            "<?php\nclass A\n{\n    public function run(): ?string {}\n}\nclass B extends A\n{\n    public function run(): ?string {}\n}",
        );
    }

    #[test]
    fn leaves_a_method_of_an_unknown_parent_untouched() {
        check(
            "<?php\nclass B extends \\Vendor\\Visitor\n{\n    public function run(): ?array {}\n}",
            "<?php\nclass B extends \\Vendor\\Visitor\n{\n    public function run(): ?array {}\n}",
        );
    }

    #[test]
    fn widens_to_the_parent_class_a_parent_self_return_names() {
        check(
            "<?php\nnamespace App;\nclass A\n{\n    public function run(): self {}\n}\nclass B extends A\n{\n    public function run(): B {}\n}",
            "<?php\nnamespace App;\nclass A\n{\n    public function run(): self {}\n}\nclass B extends A\n{\n    public function run(): \\App\\A {}\n}",
        );
    }

    #[test]
    fn leaves_an_interface_returning_self_untouched() {
        check(
            "<?php\ninterface A\n{\n    public function run(): self;\n}\nclass B implements A\n{\n    public function run(): A {}\n}",
            "<?php\ninterface A\n{\n    public function run(): self;\n}\nclass B implements A\n{\n    public function run(): A {}\n}",
        );
    }
}
