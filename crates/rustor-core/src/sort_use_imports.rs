//! Orders each block of consecutive `use` imports alphabetically,
//! case-insensitively, by the name they import, changing only their order and
//! not the surrounding whitespace.

use php_parser::ast::{Arena, Node, StmtUseList};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::tokens;

/// Sorts every consecutive `use` import block alphabetically.
pub struct SortUseImports;

impl Rule for SortUseImports {
    fn name(&self) -> &'static str {
        "sort-use-imports"
    }

    /// Sorts the `use` blocks in the file root and inside every braced
    /// namespace, the two places imports live.
    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let Node::Root(file) = root else {
            return false;
        };
        let Some(statements) = file.stmts.as_mut() else {
            return false;
        };
        let mut changed = sort_statements(arena, statements);
        for statement in statements.iter_mut() {
            if let Node::StmtNamespace(namespace) = statement
                && namespace.open_curly_bracket_tkn.is_some()
                && let Some(statements) = namespace.stmts.as_mut()
            {
                changed |= sort_statements(arena, statements);
            }
        }
        changed
    }
}

/// Sorts each maximal run of adjacent `use` statements in place, returning
/// whether any run was out of order.
fn sort_statements<'a>(arena: &'a Arena, statements: &mut [Node<'a>]) -> bool {
    let mut changed = false;
    let mut block_start = 0;
    while block_start < statements.len() {
        if !matches!(statements[block_start], Node::StmtUseList(_)) {
            block_start += 1;
            continue;
        }
        let mut block_end = block_start;
        while block_end < statements.len() && matches!(statements[block_end], Node::StmtUseList(_)) {
            block_end += 1;
        }
        changed |= sort_use_block(arena, &mut statements[block_start..block_end]);
        block_start = block_end;
    }
    changed
}

/// Sorts one run of `use` statements, keeping the trivia before each `use`
/// keyword fixed to its slot. An already sorted run is left as is.
fn sort_use_block<'a>(arena: &'a Arena, block: &mut [Node<'a>]) -> bool {
    if block.len() < 2 {
        return false;
    }
    let keys: Vec<String> = block.iter().map(statement_sort_key).collect();
    if keys.is_sorted() {
        return false;
    }
    let leading_trivia: Vec<_> = block
        .iter()
        .map(|statement| match statement {
            Node::StmtUseList(use_list) => use_list.use_tkn.and_then(|token| token.free_floating),
            _ => None,
        })
        .collect();
    block.sort_by_cached_key(statement_sort_key);
    for (statement, trivia) in block.iter_mut().zip(leading_trivia) {
        if let Node::StmtUseList(use_list) = statement
            && let Some(use_tkn) = use_list.use_tkn
        {
            use_list.use_tkn = Some(tokens::with_trivia(arena, use_tkn, trivia));
        }
    }
    true
}

fn statement_sort_key(statement: &Node<'_>) -> String {
    match statement {
        Node::StmtUseList(use_list) => use_list_sort_key(use_list),
        _ => String::new(),
    }
}

/// The lowercased name a `use` statement imports. Grouped and empty
/// statements sort first.
fn use_list_sort_key(use_list: &StmtUseList<'_>) -> String {
    let Some(Node::StmtUse(use_statement)) = use_list.uses.as_deref().and_then(<[Node]>::first) else {
        return String::new();
    };
    let Some(name @ Node::Name(_)) = use_statement.r#use.as_ref() else {
        return String::new();
    };
    php_parser::ast::to_string(name).to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::SortUseImports;
    use rustor_base::testing::assert_rule;

    #[test]
    fn sorts_a_simple_use_block_alphabetically() {
        assert_rule(
            &SortUseImports,
            "<?php\nnamespace App;\n\nuse Zoo\\Bar;\nuse Apple\\Cat;\nuse Foo\\Baz;\n\nclass X {}\n",
            "<?php\nnamespace App;\n\nuse Apple\\Cat;\nuse Foo\\Baz;\nuse Zoo\\Bar;\n\nclass X {}\n",
        );
    }

    #[test]
    fn keeps_an_already_sorted_block_untouched() {
        let source = "<?php\nnamespace App;\n\nuse Apple\\Cat;\nuse Zoo\\Bar;\n";
        assert_rule(&SortUseImports, source, source);
    }

    #[test]
    fn sorts_case_insensitively() {
        let source = "<?php\nuse apple\\Thing;\nuse Banana\\Thing;\nuse Cherry\\Thing;\n";
        assert_rule(&SortUseImports, source, source);
    }

    #[test]
    fn orders_lowercase_and_uppercase_names_together() {
        assert_rule(
            &SortUseImports,
            "<?php\nuse Zebra\\A;\nuse apple\\B;\n",
            "<?php\nuse apple\\B;\nuse Zebra\\A;\n",
        );
    }

    #[test]
    fn preserves_the_blank_line_before_the_first_import_on_the_top_slot() {
        assert_rule(
            &SortUseImports,
            "<?php\nnamespace App;\n\nuse Sub\\Zed;\nuse Sub\\Abc;\n",
            "<?php\nnamespace App;\n\nuse Sub\\Abc;\nuse Sub\\Zed;\n",
        );
    }

    #[test]
    fn leaves_a_single_import_untouched() {
        let source = "<?php\nuse Only\\One;\n";
        assert_rule(&SortUseImports, source, source);
    }
}
