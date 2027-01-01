//! Drops the imports of renamed classes nothing spells any more.

use std::collections::HashSet;

use php_parser::ast::{Arena, Node, StmtUseList, Vec};
use php_parser::token::TokenId;

use rustor_base::rule::internal::nodeutil::{name_text, text};
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::tokens::{Trivia, whitespace_only};

/// Drops a single-name `use` of a renamed class, or of a namespace a renamed
/// class sits in, once nothing in the file - code or comment - still spells its
/// bound name. Multi-name and grouped imports are left as they are.
pub(super) fn remove_renamed_imports<'a>(arena: &'a Arena, root: &mut Node<'a>, renamed_old: &HashSet<String>) {
    let used_names = collect_used_names(root);
    let Node::Root(file) = root else {
        return;
    };
    if let Some(statements) = file.stmts.as_mut() {
        prune_imports(arena, statements, renamed_old, &used_names);
        for statement in statements.iter_mut() {
            if let Node::StmtNamespace(namespace) = statement
                && let Some(namespace_statements) = namespace.stmts.as_mut()
            {
                prune_imports(arena, namespace_statements, renamed_old, &used_names);
            }
        }
    }
}

/// The lowercased first segment of every plain name the code spells outside
/// imports, and every word a comment spells unqualified.
fn collect_used_names(root: &Node<'_>) -> HashSet<String> {
    let mut used = HashSet::new();
    nodewalk::inspect(root, &mut |node| match node {
        Node::StmtUseList(_) | Node::StmtGroupUseList(_) => false,
        Node::Name(name) => {
            if let Some(Node::NamePart(part)) = name.parts.as_deref().and_then(<[Node<'_>]>::first) {
                used.insert(text(part.value).to_lowercase());
            }
            true
        }
        _ => true,
    });
    nodewalk::for_each_token(root, &mut |token| {
        for floating in token.free_floating.unwrap_or_default() {
            if floating.id == TokenId::T_COMMENT || floating.id == TokenId::T_DOC_COMMENT {
                collect_comment_words(floating.value.unwrap_or_default(), &mut used);
            }
        }
    });
    used
}

/// Adds every `[A-Za-z_][A-Za-z0-9_]*` word of a comment not led by a `\`.
fn collect_comment_words(comment: &[u8], used: &mut HashSet<String>) {
    let mut index = 0;
    while index < comment.len() {
        if !(comment[index].is_ascii_alphabetic() || comment[index] == b'_') {
            index += 1;
            continue;
        }
        let start = index;
        while index < comment.len() && (comment[index].is_ascii_alphanumeric() || comment[index] == b'_') {
            index += 1;
        }
        if start > 0 && comment[start - 1] == b'\\' {
            continue;
        }
        used.insert(String::from_utf8_lossy(&comment[start..index]).to_lowercase());
    }
}

/// Drops the removable imports from one statement list, handing the leading
/// trivia of a removed import on to the statement after it.
fn prune_imports<'a>(
    arena: &'a Arena,
    statements: &mut Vec<'a, Node<'a>>,
    renamed_old: &HashSet<String>,
    used_names: &HashSet<String>,
) {
    let mut carried: Option<Trivia<'a>> = None;
    let mut kept = std::vec::Vec::with_capacity(statements.len());
    let mut keeps_import = false;
    for statement in statements.iter_mut() {
        if let Node::StmtUseList(use_list) = statement
            && is_removable_import(use_list, renamed_old, used_names)
        {
            if carried.is_none() {
                carried = Some(use_list.use_tkn.and_then(|token| token.free_floating));
            }
            kept.push(false);
            continue;
        }
        if let Some(lead) = carried.take() {
            // the statement takes the place of the removed imports, spacing
            // included, unless a comment leads it or it follows a kept import
            let follows_import = !matches!(statement, Node::StmtUseList(_) | Node::StmtGroupUseList(_)) && keeps_import;
            if !follows_import
                && nodewalk::leading_token(statement).is_some_and(|token| whitespace_only(token.free_floating))
            {
                nodewalk::set_leading_trivia(arena, statement, lead);
            }
        }
        keeps_import |= matches!(statement, Node::StmtUseList(_) | Node::StmtGroupUseList(_));
        kept.push(true);
    }
    let mut index = 0;
    statements.retain(|_| {
        index += 1;
        kept[index - 1]
    });
}

fn is_removable_import(
    use_list: &StmtUseList<'_>,
    renamed_old: &HashSet<String>,
    used_names: &HashSet<String>,
) -> bool {
    let uses = use_list.uses.as_deref().unwrap_or_default();
    if use_list.r#type.is_some()
        || uses.len() != 1
        || has_comment(use_list.use_tkn.and_then(|token| token.free_floating))
    {
        return false;
    }
    let Node::StmtUse(entry) = &uses[0] else {
        return false;
    };
    if entry.r#type.is_some() {
        return false;
    }
    let (name, parts) = match &entry.r#use {
        Some(name @ Node::Name(inner)) => (name, inner.parts.as_deref().unwrap_or_default()),
        Some(name @ Node::NameFullyQualified(inner)) => (name, inner.parts.as_deref().unwrap_or_default()),
        _ => return false,
    };
    let imported = name_text(name);
    if parts.is_empty() || !renamed_old.contains(&imported.to_lowercase()) && !prefixes_renamed(&imported, renamed_old)
    {
        return false;
    }

    let bound_name = match (&entry.alias, parts.last()) {
        (Some(Node::Identifier(alias)), _) => text(alias.value).to_string(),
        (_, Some(Node::NamePart(part))) => text(part.value).to_string(),
        _ => String::new(),
    };
    !used_names.contains(&bound_name.to_lowercase())
}

/// Whether an imported name is the namespace of a renamed class, which a
/// `Prefix\OldClass` reference may have reached it through.
fn prefixes_renamed(imported: &str, renamed_old: &HashSet<String>) -> bool {
    let prefix = format!("{}\\", imported.to_lowercase());
    renamed_old.iter().any(|old| old.starts_with(&prefix))
}

fn has_comment(trivia: Trivia<'_>) -> bool {
    trivia
        .unwrap_or_default()
        .iter()
        .any(|floating| floating.id == TokenId::T_COMMENT || floating.id == TokenId::T_DOC_COMMENT)
}
