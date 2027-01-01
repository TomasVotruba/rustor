//! Deletes the `use` imports nothing references, as Rector's UnusedImportRemovingPostRector: per namespace,
//! the names written in code and the names of docblock tags count. A short function or constant name
//! never resolves through a class import, so it keeps none. An import of a list goes alone.

use std::collections::HashSet;

use php_parser::ast::{Arena, Node, StmtUse, StmtUseList, Vec};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::leading::{leading_token, leading_token_mut};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::commentwalk::{self, Edit};
use rustor_base::rule::internal::nodeutil::{name_text, node_id, text};
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::tokens;

/// Removes unused imports.
#[derive(Debug, Default)]
pub struct RemoveUnusedImports;

impl Rule for RemoveUnusedImports {
    fn name(&self) -> &'static str {
        "remove-unused-imports"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let Node::Root(file) = root else {
            return false;
        };
        let Some(statements) = file.stmts.as_mut() else {
            return false;
        };
        let unbracketed: std::vec::Vec<usize> = statements
            .iter()
            .enumerate()
            .filter(|(_, statement)| matches!(statement, Node::StmtNamespace(namespace) if namespace.stmts.is_none()))
            .map(|(index, _)| index)
            .collect();

        let mut plans = vec![Plan::Keep; statements.len()];
        if unbracketed.is_empty() {
            let first = usize::from(matches!(statements.first(), Some(Node::StmtDeclare(_))));
            let all = 0..statements.len();
            plan_scope(arena, statements, all, first, None, &[], &mut plans);
        } else {
            for (position, &start) in unbracketed.iter().enumerate() {
                let end = unbracketed.get(position + 1).copied().unwrap_or(statements.len());
                let namespace = namespace_name(&statements[start]);
                let own_docs = doc_comments(leading_token(&statements[start]));
                plan_scope(
                    arena,
                    statements,
                    start + 1..end,
                    start + 1,
                    namespace.as_deref(),
                    &own_docs,
                    &mut plans,
                );
            }
        }
        let (mut changed, rest) = prune(arena, statements, &plans);

        for statement in statements.iter_mut() {
            let namespace = namespace_name(statement);
            let own_docs = doc_comments(leading_token(statement));
            if let Node::StmtNamespace(braced) = statement
                && let Some(inner) = braced.stmts.as_mut()
            {
                let mut plans = vec![Plan::Keep; inner.len()];
                let all = 0..inner.len();
                plan_scope(arena, inner, all, 0, namespace.as_deref(), &own_docs, &mut plans);
                changed |= prune(arena, inner, &plans).0;
            }
        }

        // the imports were the last statements: their open tag stays ahead of the end
        if !rest.is_empty()
            && let Some(end) = file.end_tkn
        {
            let trivia = [rest, end.free_floating.unwrap_or_default()].concat();
            file.end_tkn = Some(tokens::with_trivia(arena, end, Some(arena.alloc_slice_copy(&trivia))));
        }
        changed
    }
}

/// What happens to a statement: kept, dropped, or an import list kept with only the flagged imports.
#[derive(Debug, Clone, PartialEq)]
enum Plan {
    Keep,
    Drop { keeps_comments: bool },
    Retain(std::vec::Vec<bool>),
}

/// The name of a namespace statement, `None` for any other statement or a namespace without name.
fn namespace_name(statement: &Node<'_>) -> Option<String> {
    match statement {
        Node::StmtNamespace(namespace) => namespace.name.as_ref().map(name_text),
        _ => None,
    }
}

/// The docblocks of the trivia ahead of a token.
fn doc_comments(token: Option<&Token<'_>>) -> std::vec::Vec<String> {
    token
        .and_then(|token| token.free_floating)
        .unwrap_or_default()
        .iter()
        .filter(|each| each.id == TokenId::T_DOC_COMMENT)
        .map(|each| String::from_utf8_lossy(each.bytes()).into_owned())
        .collect()
}

/// Plans the imports of the statements in range, one namespace, against the names they use.
fn plan_scope<'a>(
    arena: &'a Arena,
    statements: &mut [Node<'a>],
    range: std::ops::Range<usize>,
    first: usize,
    namespace: Option<&str>,
    own_docs: &[String],
    plans: &mut [Plan],
) {
    if !statements[range.clone()]
        .iter()
        .any(|statement| matches!(statement, Node::StmtUseList(_)))
    {
        return;
    }
    let mut names = std::vec::Vec::new();
    let mut short_names = std::vec::Vec::new();
    for doc in own_docs {
        names.extend(doc_names(doc));
    }
    for statement in &mut statements[range.clone()] {
        collect_code_names(statement, &mut names, &mut short_names);
        commentwalk::edit_with_id(arena, statement, &mut |id, comment| {
            if id == TokenId::T_DOC_COMMENT {
                names.extend(doc_names(comment));
            }
            Edit::Keep
        });
    }
    let mut seen = HashSet::new();
    names.retain(|name| seen.insert(name.clone()));
    let class_names: std::vec::Vec<String> = names.iter().map(|name| name.to_lowercase()).collect();
    names.extend(short_names.into_iter().filter(|name| seen.insert(name.clone())));
    let all_names: std::vec::Vec<String> = names.iter().map(|name| name.to_lowercase()).collect();

    for index in range {
        let Node::StmtUseList(use_list) = &statements[index] else {
            continue;
        };
        let is_constant = is_constant_list(use_list);
        let compared = match &use_list.r#type {
            _ if is_constant => &names,
            Some(_) => &all_names,
            None => &class_names,
        };
        let namespace = namespace.map(|name| {
            if is_constant {
                name.to_string()
            } else {
                name.to_lowercase()
            }
        });
        let used: std::vec::Vec<bool> = use_list
            .uses
            .iter()
            .flatten()
            .map(|single| match single {
                Node::StmtUse(single) => {
                    !names.is_empty() && is_used(single, is_constant, compared, namespace.as_deref())
                }
                _ => true,
            })
            .collect();
        plans[index] = if !used.contains(&true) {
            Plan::Drop {
                keeps_comments: index == first,
            }
        } else if used.contains(&false) {
            Plan::Retain(used)
        } else {
            Plan::Keep
        };
    }
}

/// Whether the imports of the list are constants, compared case-sensitively.
fn is_constant_list(use_list: &StmtUseList<'_>) -> bool {
    matches!(&use_list.r#type, Some(Node::Identifier(kind)) if text(kind.value).eq_ignore_ascii_case("const"))
}

/// The names written in code, as written, the leading `\\` left out; imports are skipped, group uses read. The
/// functions called and constants read by a name of one part go to the short names.
fn collect_code_names(
    statement: &Node<'_>,
    names: &mut std::vec::Vec<String>,
    short_names: &mut std::vec::Vec<String>,
) {
    let mut function_or_constant = None;
    nodewalk::inspect(statement, &mut |node| {
        let parts = match node {
            Node::StmtUseList(_) => return false,
            Node::ExprFunctionCall(call) => {
                function_or_constant = call.function.as_ref().map(node_id);
                return true;
            }
            Node::ExprConstFetch(fetch) => {
                function_or_constant = fetch.r#const.as_ref().map(node_id);
                return true;
            }
            Node::Name(name) => name.parts.as_deref(),
            Node::NameFullyQualified(name) => name.parts.as_deref(),
            Node::NameRelative(name) => {
                let rest = join_parts(name.parts.as_deref().unwrap_or_default());
                names.push(format!("namespace\\{rest}"));
                return true;
            }
            _ => return true,
        };
        let parts = parts.unwrap_or_default();
        if parts.len() == 1 && function_or_constant == Some(node_id(node)) {
            short_names.push(join_parts(parts));
        } else {
            names.push(join_parts(parts));
        }
        true
    });
}

fn join_parts(parts: &[Node<'_>]) -> String {
    parts
        .iter()
        .filter_map(|part| match part {
            Node::NamePart(part) => Some(text(part.value)),
            _ => None,
        })
        .collect::<std::vec::Vec<_>>()
        .join("\\")
}

/// The names of a docblock Rector reads: those its tags write, and the inline `{@see Foo}` ones. The text ahead of
/// the first tag is a description; the descriptions of tags count too, a looser reading than Rector's.
fn doc_names(comment: &str) -> std::vec::Vec<String> {
    let mut names = std::vec::Vec::new();
    for marker in ["{@see", "{@uses", "{@used-by"] {
        for (at, _) in comment.match_indices(marker) {
            let rest = comment[at + marker.len()..].trim_start();
            let reference = rest
                .split(|each: char| each == '}' || each.is_whitespace())
                .next()
                .unwrap_or_default();
            let reference = reference.split('|').next().unwrap_or_default();
            let reference = reference.split("::").next().unwrap_or_default();
            if !reference.is_empty() {
                names.push(reference.to_string());
            }
        }
    }
    let mut offset = 0;
    let mut tags_start = None;
    for line in comment.split_inclusive('\n') {
        let content = line
            .trim_start()
            .trim_start_matches("/**")
            .trim_start()
            .trim_start_matches('*')
            .trim_start();
        if content.starts_with('@') {
            tags_start = Some(offset);
            break;
        }
        offset += line.len();
    }
    let Some(start) = tags_start else {
        return names;
    };
    let bytes = comment.as_bytes();
    let mut index = start;
    while index < bytes.len() {
        let byte = bytes[index];
        let opens = byte.is_ascii_alphabetic()
            || byte == b'_'
            || (byte == b'\\'
                && bytes
                    .get(index + 1)
                    .is_some_and(|next| next.is_ascii_alphabetic() || *next == b'_'));
        let after_word =
            index > 0 && (bytes[index - 1].is_ascii_alphanumeric() || matches!(bytes[index - 1], b'_' | b'$'));
        if !opens || after_word {
            index += 1;
            continue;
        }
        let begin = index;
        index += 1;
        while index < bytes.len() && (bytes[index].is_ascii_alphanumeric() || matches!(bytes[index], b'_' | b'\\')) {
            index += 1;
        }
        names.push(comment[begin..index].trim_end_matches('\\').to_string());
    }
    names
}

/// Whether one import is used by the names, Rector's isUseImportUsed.
fn is_used(single: &StmtUse<'_>, is_constant: bool, names: &[String], namespace: Option<&str>) -> bool {
    let mut compared = match &single.alias {
        Some(Node::Identifier(alias)) => text(alias.value).to_string(),
        _ => match &single.r#use {
            Some(Node::Name(name)) => join_parts(name.parts.as_deref().unwrap_or_default()),
            Some(Node::NameFullyQualified(name)) => join_parts(name.parts.as_deref().unwrap_or_default()),
            _ => return true,
        },
    };
    if !is_constant {
        compared = compared.to_lowercase();
    }
    if names.contains(&compared) {
        return true;
    }
    let last = compared.rsplit_once('\\').map_or("", |(_, last)| last);
    let compared_prefix = format!("{compared}\\");
    let last_prefix = format!("{last}\\");
    let prefix = if last.is_empty() {
        &compared_prefix
    } else {
        &last_prefix
    };
    for name in names {
        if name.starts_with('\\') {
            continue;
        }
        if is_sub_namespace(name, &compared, prefix) {
            return true;
        }
        if !name.starts_with(&last_prefix) {
            if name.starts_with(&compared_prefix) {
                return true;
            }
            continue;
        }
        match namespace {
            None => return true,
            Some(namespace) if !name.starts_with(&format!("{namespace}\\")) => return true,
            Some(_) => {}
        }
    }
    false
}

fn is_sub_namespace(name: &str, compared: &str, prefix: &str) -> bool {
    if !name.contains('\\') && compared.ends_with(&format!("\\{name}")) {
        return true;
    }
    name.strip_prefix(prefix).is_some_and(|sub| !sub.contains('\\'))
}

/// Applies the plans. The trivia ahead of the first import dropped in a run goes to the next kept import; its
/// comments only for the first statement of a namespace, as Rector keeps them in a Nop. A next statement of another
/// kind takes its open tag and kept comments. Reports whether anything changed, and the open tag when no statement
/// is left to carry it.
fn prune<'a>(arena: &'a Arena, statements: &mut Vec<'a, Node<'a>>, plans: &[Plan]) -> (bool, &'a [Token<'a>]) {
    if plans.iter().all(|plan| *plan == Plan::Keep) {
        return (false, &[]);
    }
    let old = std::mem::replace(statements, Vec::new_in(arena));
    let mut carried: Option<&'a [Token<'a>]> = None;
    for (mut statement, plan) in old.into_iter().zip(plans) {
        match plan {
            Plan::Drop { keeps_comments } => {
                if carried.is_none()
                    && let Node::StmtUseList(use_list) = &statement
                {
                    let trivia = use_list
                        .use_tkn
                        .and_then(|token| token.free_floating)
                        .unwrap_or_default();
                    carried = Some(if *keeps_comments {
                        trivia
                    } else {
                        without_comments(trivia)
                    });
                }
                continue;
            }
            Plan::Retain(used) => {
                if let Node::StmtUseList(use_list) = &mut statement {
                    retain_imports(arena, use_list, used);
                }
            }
            Plan::Keep => {}
        }
        if let Some(trivia) = carried.take() {
            let kept = kept_part(trivia);
            let has_comment = kept.iter().any(is_comment);
            let is_use = matches!(statement, Node::StmtUseList(_));
            if let Node::StmtUseList(use_list) = &mut statement
                && let Some(use_tkn) = use_list.use_tkn
                && !has_comment
            {
                use_list.use_tkn = Some(tokens::with_trivia(arena, use_tkn, Some(trivia)));
            } else if !kept.is_empty()
                && let Some(slot) = leading_token_mut(&mut statement)
            {
                // kept comments stand on a line of their own ahead of a next import, as Rector prints a Nop
                let mut trivia = kept.to_vec();
                if has_comment && is_use {
                    trivia.extend_from_slice(tokens::whitespace(arena, "\n").unwrap_or_default());
                }
                trivia.extend_from_slice(slot.free_floating.unwrap_or_default());
                *slot = tokens::with_trivia(arena, slot, Some(arena.alloc_slice_copy(&trivia)));
            }
        }
        statements.push(statement);
    }
    (true, carried.map(open_tag_part).unwrap_or_default())
}

/// The trivia up to and with its open tag, empty without one.
fn open_tag_part<'a>(trivia: &'a [Token<'a>]) -> &'a [Token<'a>] {
    trivia
        .iter()
        .position(|token| token.id == TokenId::T_OPEN_TAG)
        .map_or(&[], |index| &trivia[..=index])
}

/// The trivia ahead of its first comment.
fn without_comments<'a>(trivia: &'a [Token<'a>]) -> &'a [Token<'a>] {
    let end = trivia.iter().position(is_comment).unwrap_or(trivia.len());
    &trivia[..end]
}

/// The trivia up to its last open tag or comment, empty without one.
fn kept_part<'a>(trivia: &'a [Token<'a>]) -> &'a [Token<'a>] {
    trivia
        .iter()
        .rposition(|token| token.id == TokenId::T_OPEN_TAG || is_comment(token))
        .map_or(&[], |index| &trivia[..=index])
}

pub(crate) fn is_comment(token: &Token<'_>) -> bool {
    token.id == TokenId::T_COMMENT || token.id == TokenId::T_DOC_COMMENT
}

/// Keeps the flagged imports of a list, each but the last with its separator.
fn retain_imports<'a>(arena: &'a Arena, use_list: &mut StmtUseList<'a>, used: &[bool]) {
    let Some(uses) = use_list.uses.take() else {
        return;
    };
    let separators: std::vec::Vec<&'a Token<'a>> = use_list.separator_tkns.take().into_iter().flatten().collect();
    let mut kept_uses = Vec::new_in(arena);
    let mut kept_separators = Vec::new_in(arena);
    for (index, single) in uses.into_iter().enumerate() {
        if !used.get(index).copied().unwrap_or(true) {
            continue;
        }
        if !kept_uses.is_empty()
            && let Some(separator) = separators.get(index.saturating_sub(1)).copied()
        {
            kept_separators.push(separator);
        }
        kept_uses.push(single);
    }
    use_list.uses = Some(kept_uses);
    use_list.separator_tkns = Some(kept_separators);
}

#[cfg(test)]
mod tests {
    use super::RemoveUnusedImports;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveUnusedImports, source, expected);
    }

    #[test]
    fn removes_a_class_import_named_as_a_called_function_or_constant() {
        check(
            "<?php\nuse App\\Config;\nuse App\\Status;\nuse App\\Used;\nuse function App\\config;\nuse const App\\STATUS;\n\nconfig('a') . STATUS . Used\\run();\n",
            "<?php\nuse App\\Used;\nuse function App\\config;\nuse const App\\STATUS;\n\nconfig('a') . STATUS . Used\\run();\n",
        );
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
    fn removes_an_unused_name_of_a_multi_name_import() {
        check(
            "<?php\nuse App\\Foo, App\\Bar, App\\Baz;\n\nnew Bar();\nnew Baz();\n",
            "<?php\nuse App\\Bar, App\\Baz;\n\nnew Bar();\nnew Baz();\n",
        );
    }

    #[test]
    fn compares_constant_imports_case_sensitively() {
        check(
            "<?php\nuse const Foo\\Bar;\nuse const Baz\\bar;\n\nvar_dump(bar);\n",
            "<?php\nuse const Baz\\bar;\n\nvar_dump(bar);\n",
        );
    }

    #[test]
    fn keeps_an_import_a_partial_name_starts_with() {
        check(
            "<?php\nnamespace App;\n\nuse App\\Animal;\nuse Lib\\Other;\n\nnew Animal\\Dog();\n",
            "<?php\nnamespace App;\n\nuse App\\Animal;\n\nnew Animal\\Dog();\n",
        );
    }

    #[test]
    fn reads_tags_of_a_docblock_not_its_description() {
        check(
            "<?php\nuse App\\Request;\nuse App\\Response;\n\n/**\n * Handles a Request.\n *\n * @return Response\n */\nfunction run() {}\n",
            "<?php\nuse App\\Response;\n\n/**\n * Handles a Request.\n *\n * @return Response\n */\nfunction run() {}\n",
        );
    }

    #[test]
    fn ignores_names_in_plain_comments() {
        check(
            "<?php\nuse App\\Foo;\nuse App\\Bar;\n\n// new Foo();\nnew Bar();\n",
            "<?php\nuse App\\Bar;\n\n// new Foo();\nnew Bar();\n",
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
    fn keeps_the_comment_of_a_removed_first_import() {
        check(
            "<?php\n// keep me\nuse App\\Foo;\n\nnew Bar();\n",
            "<?php\n// keep me\n\n\nnew Bar();\n",
        );
    }

    #[test]
    fn drops_the_comment_of_a_removed_later_import() {
        check(
            "<?php\nuse App\\Bar;\n// gone\nuse App\\Foo;\n\nnew Bar();\n",
            "<?php\nuse App\\Bar;\n\nnew Bar();\n",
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
    fn keeps_a_used_import_of_the_own_namespace() {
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

use App\Entity\Account;
use App\Other\Helper;

new Account();
new Helper();
"#,
        );
    }

    #[test]
    fn keeps_the_used_import_of_a_braced_namespace() {
        check(
            r#"<?php
namespace App {
    use App\Foo;
    use App\Bar;

    new Bar();
}
"#,
            "<?php\nnamespace App {\n    use App\\Bar;\n\n    new Bar();\n}\n",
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

    #[test]
    fn keeps_the_open_tag_of_a_file_of_unused_imports_only() {
        check("<?php\n\nuse App\\Foo;\nuse App\\Bar;\n", "<?php\n");
    }

    #[test]
    fn keeps_the_comment_of_a_removed_first_import_on_its_own_line() {
        check(
            "<?php\n\n/**\n * @license MIT\n */\nuse App\\Foo;\nuse App\\Bar;\n\nnew Bar();\n",
            "<?php\n\n/**\n * @license MIT\n */\n\nuse App\\Bar;\n\nnew Bar();\n",
        );
    }
}
