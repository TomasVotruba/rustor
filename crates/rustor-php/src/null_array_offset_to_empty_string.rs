//! Replaces null used as an array offset or an array key with an empty string, the key PHP has always read null
//! as, since PHP 8.5 deprecates the null one - port of Rector's NullArrayOffsetToEmptyStringRector.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Arena, IntoNode, Node, ScalarEncapsedStringBrackets};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::flow::{Atom, Type};
use rustor_base::rule::internal::nodeutil::{identifier_name, name_text, node_id};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::types::Types;
use rustor_base::rule::internal::{docblock, nullargument, tokens};

/// What an offset becomes.
#[derive(Clone, Copy)]
enum Offset {
    /// `null` to `''`
    EmptyString,
    /// `$name` to `$name ?? ''`
    Coalesce,
}

/// Turns `$items[$name]` of a `?string $name` into `$items[$name ?? '']`, and `[null => 1]` into `['' => 1]`.
#[derive(Default)]
pub struct NullArrayOffsetToEmptyString {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl NullArrayOffsetToEmptyString {
    /// Also reads the types other files declare.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        NullArrayOffsetToEmptyString {
            php_version,
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for NullArrayOffsetToEmptyString {
    fn name(&self) -> &'static str {
        "null-array-offset-to-empty-string"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 5)))
        {
            return false;
        }
        let offsets = {
            let tree = &*root;
            null_offsets(tree, &context.object_types(tree, self.class_registry.as_deref()))
        };
        if offsets.is_empty() {
            return false;
        }

        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            match node {
                Node::ExprArrayDimFetch(fetch) => replace(arena, &mut fetch.dim, &offsets),
                Node::ExprArrayItem(item) => replace(arena, &mut item.key, &offsets),
                Node::ScalarEncapsed(string) => brace_parts(arena, string.parts.as_deref_mut(), &offsets),
                Node::ScalarHeredoc(string) => brace_parts(arena, string.parts.as_deref_mut(), &offsets),
                Node::ExprShellExec(string) => brace_parts(arena, string.parts.as_deref_mut(), &offsets),
                _ => {}
            }
            true
        });
        true
    }
}

/// The offsets and keys that are or may be null, by node id.
fn null_offsets(root: &Node<'_>, types: &Types<'_>) -> HashMap<usize, Offset> {
    let conditional = conditionally_returning(root);
    let captured_nulls = nullargument::captured_by_reference(root, &nullargument::is_null);
    let captured_arrays = nullargument::captured_by_reference(root, &|value| matches!(value, Node::ExprArray(_)));
    let mut offsets = HashMap::new();
    inspect(root, &mut |node| {
        let expr = match node {
            // an ArrayAccess object can handle null on its own
            Node::ExprArrayDimFetch(fetch)
                if fetch.var.as_ref().is_some_and(|var| {
                    captured_arrays.contains(&node_id(var))
                        || types.bound(var).is_some_and(|known| known.is(&Atom::ARRAY))
                }) =>
            {
                fetch.dim.as_ref()
            }
            Node::ExprArrayItem(item) => item.key.as_ref(),
            _ => None,
        };
        if let Some(expr) = expr
            && let Some(offset) = if captured_nulls.contains(&node_id(unbracketed(expr))) {
                Some(Offset::Coalesce)
            } else {
                null_offset(expr, types, &conditional)
            }
        {
            offsets.insert(node_id(unbracketed(expr)), offset);
        }
        true
    });
    offsets
}

fn null_offset(expr: &Node<'_>, types: &Types<'_>, conditional: &HashSet<String>) -> Option<Offset> {
    let expr = unbracketed(expr);
    if nullargument::is_null(expr) {
        return Some(Offset::EmptyString);
    }
    let known = types.get(expr)?;
    if known.atoms() == [Atom::Null] {
        // it may change where the types do not see it, as by another closure or a method call
        return Some(Offset::Coalesce);
    }
    let may_be_null = |known: &Type| known.atoms().contains(&Atom::Null);
    (may_be_null(known)
        && known.without_null().is_string()
        && types.documented(expr).is_none_or(may_be_null)
        && called_name(expr).is_none_or(|name| !conditional.contains(&name)))
    .then_some(Offset::Coalesce)
}

fn unbracketed<'t, 'a>(mut expr: &'t Node<'a>) -> &'t Node<'a> {
    while let Node::ExprBrackets(brackets) = expr
        && let Some(inner) = &brackets.expr
    {
        expr = inner;
    }
    expr
}

/// The lowercase names of the functions and methods of the file with a conditional `@return ($value is Foo ? A : B)`,
/// which may leave null out for the arguments of a call.
fn conditionally_returning(root: &Node<'_>) -> HashSet<String> {
    let mut names = HashSet::new();
    inspect(root, &mut |node| {
        let (name, carrier) = match node {
            Node::StmtClassMethod(method) => (method.name.as_ref(), docblock::method_leading_token(method)),
            Node::StmtFunction(function) => (function.name.as_ref(), docblock::function_leading_token(function)),
            _ => return true,
        };
        if let Some(name) = identifier_name(name)
            && let Some((_, doc)) = docblock::doc_comment(carrier)
            && doc.contains("return (")
            && doc.contains(" is ")
        {
            names.insert(name.to_lowercase());
        }
        true
    });
    names
}

/// The lowercase name of the function or method a call names.
fn called_name(expr: &Node<'_>) -> Option<String> {
    let name = match expr {
        Node::ExprMethodCall(call) => identifier_name(call.method.as_ref())?.to_string(),
        Node::ExprNullsafeMethodCall(call) => identifier_name(call.method.as_ref())?.to_string(),
        Node::ExprStaticCall(call) => identifier_name(call.call.as_ref())?.to_string(),
        Node::ExprFunctionCall(call) => {
            let name = name_text(call.function.as_ref()?);
            name.rsplit('\\').next()?.to_string()
        }
        _ => return None,
    };
    Some(name.to_lowercase())
}

fn replace<'a>(arena: &'a Arena, slot: &mut Option<Node<'a>>, offsets: &HashMap<usize, Offset>) {
    if let Some(Node::ExprBrackets(brackets)) = slot {
        return replace(arena, &mut brackets.expr, offsets);
    }
    let Some(offset) = slot.as_ref().and_then(|expr| offsets.get(&node_id(expr))) else {
        return;
    };
    let Some(expr) = slot.take() else {
        return;
    };
    let mut empty = nullargument::empty_string(arena);
    *slot = Some(match offset {
        Offset::EmptyString => {
            let trivia = leading_token(&expr).and_then(|leading| leading.free_floating);
            set_leading_trivia(arena, &mut empty, trivia);
            empty
        }
        Offset::Coalesce => nullargument::coalesce(arena, expr, empty),
    });
}

/// Puts the changed `$items[$name]` parts of a string in braces, only there an offset can be any expression.
fn brace_parts<'a>(arena: &'a Arena, parts: Option<&mut [Node<'a>]>, offsets: &HashMap<usize, Offset>) {
    for part in parts.unwrap_or_default() {
        let is_changed = matches!(part, Node::ExprArrayDimFetch(fetch)
            if fetch.dim.as_ref().is_some_and(|dim| offsets.contains_key(&node_id(dim))));
        if !is_changed {
            continue;
        }
        let braces = ScalarEncapsedStringBrackets {
            open_curly_bracket_tkn: Some(tokens::token(arena, TokenId::T_CURLY_OPEN, "{")),
            close_curly_bracket_tkn: Some(tokens::char_token(arena, b'}')),
            ..Default::default()
        }
        .node(arena);
        let fetch = std::mem::replace(part, braces);
        if let Node::ScalarEncapsedStringBrackets(braces) = part {
            braces.var = Some(fetch);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&NullArrayOffsetToEmptyString::default(), source, expected);
    }

    fn keeps(source: &str) {
        check(source, source);
    }

    #[test]
    fn coalesces_a_nullable_string() {
        check(
            r"<?php
final class NullableString
{
    public function run(array $items, ?string $name)
    {
        if (isset($items[$name])) {
            return $items[$name];
        }

        $items[$name] = 'value';

        return $items[$name] ?? $items['other'];
    }
}
",
            r"<?php
final class NullableString
{
    public function run(array $items, ?string $name)
    {
        if (isset($items[$name ?? ''])) {
            return $items[$name ?? ''];
        }

        $items[$name ?? ''] = 'value';

        return $items[$name ?? ''] ?? $items['other'];
    }
}
",
        );
    }

    #[test]
    fn replaces_a_null_literal() {
        check(
            "<?php function run(array $items) { return $items[null]; }",
            "<?php function run(array $items) { return $items['']; }",
        );
    }

    #[test]
    fn replaces_array_item_keys() {
        check(
            "<?php function run(?string $name) { return [null => 'first', $name => 'second']; }",
            "<?php function run(?string $name) { return ['' => 'first', $name ?? '' => 'second']; }",
        );
    }

    #[test]
    fn replaces_a_nested_offset() {
        check(
            "<?php function run(array $items, array $names, ?string $name) { return $items[[$name => 1][$name]]; }",
            "<?php function run(array $items, array $names, ?string $name) { return $items[[$name ?? '' => 1][$name ?? '']]; }",
        );
    }

    #[test]
    fn brackets_a_looser_offset() {
        check(
            "<?php function run(array $items, bool $is, ?string $name) { return $items[$is ? $name : 'a']; }",
            "<?php function run(array $items, bool $is, ?string $name) { return $items[($is ? $name : 'a') ?? '']; }",
        );
    }

    #[test]
    fn keeps_the_brackets_of_an_offset() {
        check(
            "<?php function run(array $items, ?string $name) { return $items[($name)] . $items[(null)]; }",
            "<?php function run(array $items, ?string $name) { return $items[($name ?? '')] . $items[('')]; }",
        );
    }

    #[test]
    fn coalesces_an_offset_writing_null() {
        check(
            "<?php function run(array $items) { return $items[$name = null]; }",
            "<?php function run(array $items) { return $items[($name = null) ?? '']; }",
        );
    }

    #[test]
    fn coalesces_a_null_a_closure_takes_by_reference() {
        check(
            "<?php function run() { $items = []; $name = null; $add = function () use (&$items, &$name) { $items[$name] = 1; }; $name = 'a'; $add(); return $items; }",
            "<?php function run() { $items = []; $name = null; $add = function () use (&$items, &$name) { $items[$name ?? ''] = 1; }; $name = 'a'; $add(); return $items; }",
        );
    }

    #[test]
    fn puts_a_changed_offset_in_a_string_in_braces() {
        check(
            r#"<?php function run(array $items, ?string $name) { return "a $items[$name] {$items[$name]} $items[id]"; }"#,
            r#"<?php function run(array $items, ?string $name) { return "a {$items[$name ?? '']} {$items[$name ?? '']} $items[id]"; }"#,
        );
    }

    #[test]
    fn keeps_array_access() {
        keeps("<?php function run(\\ArrayAccess $items, ?string $name) { return $items[$name]; }");
    }

    #[test]
    fn keeps_a_checked_null() {
        keeps(
            "<?php function run(array $items, ?string $name) { if ($name === null) { return null; } return $items[$name]; }",
        );
    }

    #[test]
    fn keeps_a_docblock_without_null() {
        keeps(
            r"<?php
final class SkipDocblockNotNull
{
    public function run(array $items, \DateTime $dateTime)
    {
        return $items[$this->getName($dateTime)];
    }

    /**
     * @return ($value is \DateTime ? string : string|null)
     */
    private function getName(object $value): ?string
    {
        return $value instanceof \DateTime ? 'name' : null;
    }
}
",
        );
    }

    #[test]
    fn keeps_a_type_only_documented() {
        keeps(
            "<?php class A {\n/**\n * @param string|null $name\n */\npublic function run(array $items, $name) { return $items[$name]; } }",
        );
    }

    #[test]
    fn keeps_offsets_never_null() {
        keeps(
            "<?php function run(array $items, string $name, int $position) { $items[] = 'value'; return $items[$name] ?? $items[$position] ?? [$name => 1, 'value']; }",
        );
    }

    #[test]
    fn keeps_a_nullable_int() {
        keeps("<?php function run(array $items, ?int $position) { return $items[$position]; }");
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php $items = [null => 1];";
        let rule = NullArrayOffsetToEmptyString {
            php_version: Some(Version::new(8, 4)),
            class_registry: None,
        };
        assert_rule(&rule, source, source);
    }
}
