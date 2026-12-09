//! Deletes a single-name `use` import whose bound name nothing in the file
//! references: no code name, no first segment of a fully qualified name, no word
//! of a comment. A plain import into the file's own namespace goes too.

use std::collections::HashSet;

use php_parser::ast::{Arena, Node, StmtUse, StmtUseList, Vec};
use php_parser::token::{Token, TokenId};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::commentwalk::{self, Edit};
use rustor_base::rule::internal::nodeutil::{name_text, text};
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::tokens;

/// Removes unused single-name imports.
pub struct RemoveUnusedImports;

impl Rule for RemoveUnusedImports {
    fn name(&self) -> &'static str {
        "remove-unused-imports"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        if !matches!(root, Node::Root(_)) {
            return false;
        }
        let mut used = collect_used_names(root);
        add_comment_words(arena, root, &mut used);

        let Node::Root(file) = root else {
            return false;
        };
        let Some(statements) = file.stmts.as_mut() else {
            return false;
        };
        let mut changed = prune_imports(arena, statements, &used, "");
        for statement in statements.iter_mut() {
            if let Node::StmtNamespace(namespace) = statement {
                let name = namespace.name.as_ref().map(name_text).unwrap_or_default();
                if let Some(inner) = namespace.stmts.as_mut() {
                    changed |= prune_imports(arena, inner, &used, &name);
                }
            }
        }
        changed
    }
}

/// The lowercased first segment of every plain and fully qualified name, the
/// name an import declares left out.
fn collect_used_names(root: &Node<'_>) -> HashSet<String> {
    let mut used = HashSet::new();
    nodewalk::inspect(root, &mut |node| {
        let parts = match node {
            Node::StmtUse(_) => return false,
            Node::Name(name) => name.parts.as_deref(),
            Node::NameFullyQualified(name) => name.parts.as_deref(),
            _ => return true,
        };
        if let Some(first) = first_segment(parts.unwrap_or_default()) {
            used.insert(first.to_lowercase());
        }
        true
    });
    used
}

/// Folds every identifier-shaped word of every comment into the used set.
fn add_comment_words<'a>(arena: &'a Arena, root: &mut Node<'a>, used: &mut HashSet<String>) {
    commentwalk::edit(arena, root, &mut |comment| {
        for word in words(comment) {
            used.insert(word.to_lowercase());
        }
        Edit::Keep
    });
}

/// The `[A-Za-z_][A-Za-z0-9_]*` words of the text.
fn words(text: &str) -> std::vec::Vec<&str> {
    let bytes = text.as_bytes();
    let mut found = std::vec::Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index].is_ascii_alphabetic() || bytes[index] == b'_' {
            let start = index;
            while index < bytes.len() && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'_') {
                index += 1;
            }
            found.push(&text[start..index]);
        } else {
            index += 1;
        }
    }
    found
}

/// Drops each removable import from one statement list. Each unbracketed
/// `namespace Foo;` sets the namespace of the imports after it. The trivia ahead
/// of the first import removed in a run goes to the next kept import. Reports
/// whether it dropped any.
fn prune_imports<'a>(
    arena: &'a Arena,
    statements: &mut Vec<'a, Node<'a>>,
    used: &HashSet<String>,
    namespace: &str,
) -> bool {
    let removable = removable_flags(statements, used, namespace);
    if !removable.contains(&true) {
        return false;
    }
    let old = std::mem::replace(statements, Vec::new_in(arena));
    let mut carried: Option<Option<&'a [Token<'a>]>> = None;
    for (mut statement, removable) in old.into_iter().zip(removable) {
        if removable {
            if carried.is_none()
                && let Node::StmtUseList(use_list) = &statement
            {
                carried = Some(use_list.use_tkn.and_then(|token| token.free_floating));
            }
            continue;
        }
        if let Some(trivia) = carried.take()
            && let Node::StmtUseList(use_list) = &mut statement
            && let Some(use_tkn) = use_list.use_tkn
        {
            use_list.use_tkn = Some(tokens::with_trivia(arena, use_tkn, trivia));
        }
        statements.push(statement);
    }
    true
}

/// Whether each statement is a removable import, read against the namespace in
/// effect at that statement.
fn removable_flags(statements: &[Node<'_>], used: &HashSet<String>, namespace: &str) -> std::vec::Vec<bool> {
    let mut current = namespace.to_string();
    statements
        .iter()
        .map(|statement| match statement {
            Node::StmtNamespace(namespace) if namespace.stmts.is_none() => {
                current = namespace.name.as_ref().map(name_text).unwrap_or_default();
                false
            }
            Node::StmtUseList(use_list) => is_removable_import(use_list, used, &current),
            _ => false,
        })
        .collect()
}

/// Whether a single, comment-free import is unused or redundant in its own
/// namespace.
fn is_removable_import(use_list: &StmtUseList<'_>, used: &HashSet<String>, namespace: &str) -> bool {
    let [Node::StmtUse(single)] = use_list.uses.as_deref().unwrap_or_default() else {
        return false;
    };
    if has_comment(use_list.use_tkn) {
        return false;
    }
    if is_redundant_same_namespace_import(single, namespace) {
        return true;
    }
    match import_bound_name(single) {
        Some(bound) => !used.contains(&bound.to_lowercase()),
        None => false,
    }
}

/// Whether a plain, unaliased class import points into namespace.
fn is_redundant_same_namespace_import(single: &StmtUse<'_>, namespace: &str) -> bool {
    if single.r#type.is_some() || matches!(single.alias, Some(Node::Identifier(_))) {
        return false;
    }
    let Some(Node::Name(name)) = &single.r#use else {
        return false;
    };
    let segments: std::vec::Vec<&str> = name
        .parts
        .iter()
        .flatten()
        .filter_map(|part| match part {
            Node::NamePart(part) => Some(text(part.value)),
            _ => None,
        })
        .collect();
    let Some((_, init)) = segments.split_last() else {
        return false;
    };
    init.join("\\").eq_ignore_ascii_case(namespace)
}

/// The alias of an import, else the last segment of the imported name.
fn import_bound_name<'a>(single: &StmtUse<'a>) -> Option<&'a str> {
    if let Some(Node::Identifier(alias)) = &single.alias {
        return Some(text(alias.value));
    }
    let Some(Node::Name(name)) = &single.r#use else {
        return None;
    };
    match name.parts.as_deref().unwrap_or_default().last() {
        Some(Node::NamePart(part)) => Some(text(part.value)),
        _ => None,
    }
}

fn first_segment<'a>(parts: &[Node<'a>]) -> Option<&'a str> {
    match parts.first() {
        Some(Node::NamePart(part)) => Some(text(part.value)),
        _ => None,
    }
}

fn has_comment(token: Option<&Token<'_>>) -> bool {
    token
        .and_then(|token| token.free_floating)
        .unwrap_or_default()
        .iter()
        .any(|each| each.id == TokenId::T_COMMENT || each.id == TokenId::T_DOC_COMMENT)
}

#[cfg(test)]
mod tests {
    use super::RemoveUnusedImports;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveUnusedImports, source, expected);
    }

    #[test]
    fn removes_an_unused_import() {
        check(
            "<?php\nuse App\\Foo;\nuse App\\Bar;\n\nnew Bar();\n",
            "<?php\nuse App\\Bar;\n\nnew Bar();\n",
        );
    }

    #[test]
    fn keeps_an_import_used_by_new() {
        check(
            "<?php\nuse App\\Foo;\n\nnew Foo();\n",
            "<?php\nuse App\\Foo;\n\nnew Foo();\n",
        );
    }

    #[test]
    fn keeps_an_import_used_as_a_type_hint() {
        check(
            "<?php\nuse App\\Foo;\n\nfunction take(Foo $foo) {\n}\n",
            "<?php\nuse App\\Foo;\n\nfunction take(Foo $foo) {\n}\n",
        );
    }

    #[test]
    fn keeps_an_import_used_by_a_class_constant_fetch() {
        check(
            "<?php\nuse App\\Foo;\n\n$name = Foo::class;\n",
            "<?php\nuse App\\Foo;\n\n$name = Foo::class;\n",
        );
    }

    #[test]
    fn keeps_an_import_whose_name_opens_a_fully_qualified_name_as_rector_does() {
        check(
            r#"<?php
use Safe\DateTimeImmutable;

new \DateTimeImmutable();
"#,
            r#"<?php
use Safe\DateTimeImmutable;

new \DateTimeImmutable();
"#,
        );
    }

    #[test]
    fn removes_an_import_only_the_last_segment_of_a_fully_qualified_name_spells() {
        check(
            r#"<?php
use CompanyB\Queue;
use App\Bar;

$queue = [\Illuminate\Queue::class, Bar::class];
"#,
            r#"<?php
use App\Bar;

$queue = [\Illuminate\Queue::class, Bar::class];
"#,
        );
    }

    #[test]
    fn removes_an_unused_aliased_import() {
        check(
            "<?php\nuse App\\Foo as Bar;\nuse App\\Baz;\n\nnew Baz();\n",
            "<?php\nuse App\\Baz;\n\nnew Baz();\n",
        );
    }

    #[test]
    fn keeps_an_aliased_import_used_by_its_alias() {
        check(
            "<?php\nuse App\\Foo as Bar;\n\nnew Bar();\n",
            "<?php\nuse App\\Foo as Bar;\n\nnew Bar();\n",
        );
    }

    #[test]
    fn keeps_an_import_referenced_only_in_a_docblock() {
        check(
            "<?php\nuse App\\Foo;\n\n/** @return Foo */\nfunction make() {\n}\n",
            "<?php\nuse App\\Foo;\n\n/** @return Foo */\nfunction make() {\n}\n",
        );
    }

    #[test]
    fn leaves_a_multi_name_import_untouched() {
        check(
            "<?php\nuse App\\Foo, App\\Bar;\n\nnew Bar();\n",
            "<?php\nuse App\\Foo, App\\Bar;\n\nnew Bar();\n",
        );
    }

    #[test]
    fn leaves_a_grouped_import_untouched() {
        check(
            "<?php\nuse App\\{Foo, Bar};\n\nnew Bar();\n",
            "<?php\nuse App\\{Foo, Bar};\n\nnew Bar();\n",
        );
    }

    #[test]
    fn keeps_an_import_that_carries_a_leading_comment() {
        check(
            "<?php\n// keep me\nuse App\\Foo;\n",
            "<?php\n// keep me\nuse App\\Foo;\n",
        );
    }

    #[test]
    fn removes_an_unused_import_inside_a_braced_namespace() {
        check(
            r#"<?php
namespace App {
    use App\Foo;
    use App\Baz\Bar;

    new Bar();
}
"#,
            r#"<?php
namespace App {
    use App\Baz\Bar;

    new Bar();
}
"#,
        );
    }

    #[test]
    fn removes_a_redundant_same_namespace_import() {
        check(
            r#"<?php
namespace App\Entity;

use App\Entity\Account;
use App\Other\Helper;

new Account();
new Helper();
"#,
            r#"<?php
namespace App\Entity;

use App\Other\Helper;

new Account();
new Helper();
"#,
        );
    }

    #[test]
    fn removes_a_redundant_same_namespace_import_inside_a_braced_namespace() {
        check(
            r#"<?php
namespace App {
    use App\Foo;
    use App\Bar;

    new Bar();
}
"#,
            "<?php\nnamespace App {\n\n    new Bar();\n}\n",
        );
    }

    #[test]
    fn keeps_an_aliased_same_namespace_import() {
        check(
            "<?php\nnamespace App;\n\nuse App\\Foo as Bar;\n\nnew Bar();\n",
            "<?php\nnamespace App;\n\nuse App\\Foo as Bar;\n\nnew Bar();\n",
        );
    }

    #[test]
    fn keeps_an_import_from_an_earlier_unbracketed_namespace() {
        check(
            r#"<?php
namespace App\Concerns;

trait RecordsHooks {}

namespace App;

use App\Concerns\RecordsHooks;

class HookCaller
{
    use RecordsHooks;
}
"#,
            r#"<?php
namespace App\Concerns;

trait RecordsHooks {}

namespace App;

use App\Concerns\RecordsHooks;

class HookCaller
{
    use RecordsHooks;
}
"#,
        );
    }

    #[test]
    fn keeps_an_import_from_a_sub_namespace() {
        check(
            "<?php\nnamespace App;\n\nuse App\\Sub\\Foo;\n\nnew Foo();\n",
            "<?php\nnamespace App;\n\nuse App\\Sub\\Foo;\n\nnew Foo();\n",
        );
    }
}
