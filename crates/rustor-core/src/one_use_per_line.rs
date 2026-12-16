//! Splits a comma-separated import into one `use` statement per name, as
//! PSR-12 requires, `use function` and `use const` included. A class's multi-trait `use A, B;` splits the same way, each
//! trait taking the adaptations that name it; a statement with an adaptation
//! naming no trait, or a trait it does not list, is left alone.

use php_parser::ast::{Arena, Node, StmtTraitUse, StmtUseList, Vec};
use php_parser::token::{Token, TokenId};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{clone, inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::{blankline, tokens};

/// Rewrites every multi-name `use` statement into one statement per name.
#[derive(Default)]
pub struct OneUsePerLine;

impl OneUsePerLine {
    pub fn new() -> Self {
        OneUsePerLine
    }
}

impl Rule for OneUsePerLine {
    fn name(&self) -> &'static str {
        "one-use-per-line"
    }

    /// Splits the multi-name imports in the file root and inside every braced
    /// namespace, the two places import statements live.
    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let Node::Root(root_node) = root else {
            return false;
        };
        let mut changed = false;
        if let Some(statements) = root_node.stmts.as_mut() {
            changed |= expand_statements(arena, statements);
            for statement in statements.iter_mut() {
                // a semicolon namespace holds no statements of its own
                if let Node::StmtNamespace(namespace) = statement
                    && namespace.open_curly_bracket_tkn.is_some()
                    && let Some(inner) = namespace.stmts.as_mut()
                {
                    changed |= expand_statements(arena, inner);
                }
            }
        }
        inspect_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node
                && let Some(statements) = class.stmts.as_mut()
            {
                changed |= expand_trait_uses(arena, statements);
            }
            true
        });
        changed
    }
}

/// Replaces every multi-trait `use` statement of a class by one statement
/// per trait, spaced the way php-parser prints such a list. Returns whether any was split.
fn expand_trait_uses<'a>(arena: &'a Arena, statements: &mut Vec<'a, Node<'a>>) -> bool {
    let mut changed = false;
    let mut opened_by_split = false;
    let all = std::mem::replace(statements, Vec::new_in(arena));
    for mut statement in all {
        match &mut statement {
            Node::StmtTraitUse(trait_use)
                if trait_use.traits.as_ref().is_some_and(|traits| traits.len() > 1)
                    && adaptations_name_listed_traits(trait_use)
                    && !has_closing_comment(trait_use) =>
            {
                let mut split = split_trait_use(arena, trait_use);
                if statements.is_empty() {
                    opened_by_split = true;
                } else if let Some(first) = split.first_mut() {
                    blankline::collapse_before(arena, first);
                }
                statements.extend(split);
                changed = true;
            }
            _ => {
                if std::mem::take(&mut opened_by_split) {
                    blankline::collapse_before(arena, &mut statement);
                }
                statements.push(statement);
            }
        }
    }
    changed
}

/// Whether every adaptation names a trait the statement lists.
fn adaptations_name_listed_traits(trait_use: &StmtTraitUse<'_>) -> bool {
    let listed: std::vec::Vec<String> = trait_use.traits.iter().flatten().map(written_name).collect();
    trait_use
        .adaptations
        .iter()
        .flatten()
        .all(|adaptation| adaptation_trait(adaptation).is_some_and(|name| listed.contains(&written_name(name))))
}

/// Whether a comment sits before the statement's braces or semicolon, which
/// the split statements rebuild and so would drop it.
fn has_closing_comment(trait_use: &StmtTraitUse<'_>) -> bool {
    [
        trait_use.open_curly_bracket_tkn,
        trait_use.close_curly_bracket_tkn,
        trait_use.semi_colon_tkn,
    ]
    .into_iter()
    .flatten()
    .any(|closing| !tokens::whitespace_only(closing.free_floating))
}

/// One statement per trait, each keeping braces only when an adaptation
/// names its trait.
fn split_trait_use<'a>(arena: &'a Arena, trait_use: &mut StmtTraitUse<'a>) -> std::vec::Vec<Node<'a>> {
    let line_whitespace = line_leading_whitespace(trait_use.use_tkn);
    let traits: std::vec::Vec<Node<'a>> = trait_use.traits.take().into_iter().flatten().collect();
    let names: std::vec::Vec<String> = traits.iter().map(written_name).collect();
    let mut groups: std::vec::Vec<std::vec::Vec<Node<'a>>> = traits.iter().map(|_| std::vec::Vec::new()).collect();
    for adaptation in trait_use.adaptations.take().into_iter().flatten() {
        let name = adaptation_trait(&adaptation).map(written_name).unwrap_or_default();
        let matching: std::vec::Vec<usize> = (0..names.len()).filter(|&index| names[index] == name).collect();
        if let Some((&last, rest)) = matching.split_last() {
            for &index in rest {
                groups[index].push(clone(arena, &adaptation));
            }
            groups[last].push(adaptation);
        }
    }

    let mut statements = std::vec::Vec::with_capacity(traits.len());
    for (index, (mut trait_name, adaptations)) in traits.into_iter().zip(groups).enumerate() {
        let name_trivia = leading_token(&trait_name).and_then(|leading| leading.free_floating);
        if tokens::whitespace_only(name_trivia) {
            set_leading_trivia(arena, &mut trait_name, tokens::whitespace(arena, " "));
        }
        let use_keyword = if index == 0 {
            trait_use.use_tkn
        } else {
            Some(use_token(arena, &line_whitespace))
        };
        let mut trait_list = Vec::new_in(arena);
        trait_list.push(trait_name);
        let mut split = StmtTraitUse {
            use_tkn: use_keyword,
            traits: Some(trait_list),
            ..Default::default()
        };
        if adaptations.is_empty() {
            split.semi_colon_tkn = Some(tokens::char_token(arena, b';'));
        } else {
            let mut list = Vec::new_in(arena);
            list.extend(adaptations);
            split.adaptations = Some(list);
            split.open_curly_bracket_tkn = Some(tokens::with_trivia(
                arena,
                tokens::char_token(arena, b'{'),
                tokens::whitespace(arena, " "),
            ));
            split.close_curly_bracket_tkn = Some(tokens::with_trivia(
                arena,
                tokens::char_token(arena, b'}'),
                tokens::whitespace(arena, &line_whitespace),
            ));
        }
        statements.push(Node::StmtTraitUse(arena.alloc(split)));
    }
    statements
}

/// The trait an adaptation names before its `::`.
fn adaptation_trait<'t, 'a>(adaptation: &'t Node<'a>) -> Option<&'t Node<'a>> {
    match adaptation {
        Node::StmtTraitUseAlias(alias) => alias.r#trait.as_ref(),
        Node::StmtTraitUsePrecedence(precedence) => precedence.r#trait.as_ref(),
        _ => None,
    }
}

/// A name node as it was written in the source.
fn written_name(node: &Node<'_>) -> String {
    let (parts, prefix) = match node {
        Node::Name(name) => (name.parts.as_deref(), ""),
        Node::NameFullyQualified(name) => (name.parts.as_deref(), "\\"),
        Node::NameRelative(name) => (name.parts.as_deref(), "namespace\\"),
        _ => (None, ""),
    };
    let values: std::vec::Vec<&str> = parts
        .unwrap_or_default()
        .iter()
        .filter_map(|part| match part {
            Node::NamePart(part) => Some(text(part.value)),
            _ => None,
        })
        .collect();
    format!("{prefix}{}", values.join("\\"))
}

/// Replaces every multi-name `use` statement by one single-name statement
/// per import. Returns whether any was split.
fn expand_statements<'a>(arena: &'a Arena, statements: &mut Vec<'a, Node<'a>>) -> bool {
    let splittable = |statement: &Node<'_>| {
        matches!(statement, Node::StmtUseList(list)
            if list.uses.as_ref().is_some_and(|uses| uses.len() > 1))
    };
    if !statements.iter().any(splittable) {
        return false;
    }
    let all = std::mem::replace(statements, Vec::new_in(arena));
    let mut remaining = all.into_iter().enumerate().peekable();
    let mut follows_opening_split = false;
    let mut after_semicolon_namespace = false;
    while let Some((index, mut statement)) = remaining.next() {
        if std::mem::take(&mut follows_opening_split) {
            blankline::collapse_before(arena, &mut statement);
            // Rector keeps one blank line between the imports and the code
            if !matches!(statement, Node::StmtUseList(_) | Node::StmtGroupUseList(_)) {
                blankline::insert_before(arena, &mut statement);
            }
        }
        let is_semicolon_namespace =
            matches!(&statement, Node::StmtNamespace(namespace) if namespace.open_curly_bracket_tkn.is_none());
        if splittable(&statement)
            && let Node::StmtUseList(use_list) = &mut statement
        {
            let mut split = split_use_list(arena, use_list);
            // spaced the way php-parser prints a list where one statement
            // turned into several
            let opens_list = index == 0 || after_semicolon_namespace;
            if !opens_list {
                if let Some(first) = split.first_mut() {
                    blankline::collapse_before(arena, first);
                }
            } else if remaining
                .peek()
                .is_some_and(|(_, next)| !matches!(next, Node::StmtNamespace(_)))
            {
                follows_opening_split = true;
            }
            statements.extend(split);
        } else {
            statements.push(statement);
        }
        after_semicolon_namespace = is_semicolon_namespace;
    }
    true
}

/// One statement per name. The first keeps the original `use` keyword and
/// the last the original semicolon; the rest get fresh ones.
fn split_use_list<'a>(arena: &'a Arena, use_list: &mut StmtUseList<'a>) -> std::vec::Vec<Node<'a>> {
    let line_whitespace = line_leading_whitespace(use_list.use_tkn);
    let uses: std::vec::Vec<Node<'a>> = use_list.uses.take().into_iter().flatten().collect();
    let count = uses.len();
    let mut statements = std::vec::Vec::with_capacity(count);
    for (index, single) in uses.into_iter().enumerate() {
        let use_keyword = if index == 0 {
            use_list.use_tkn
        } else {
            Some(use_token(arena, &line_whitespace))
        };
        let semicolon = if index + 1 < count {
            Some(tokens::char_token(arena, b';'))
        } else {
            use_list.semi_colon_tkn
        };
        let mut list = Vec::new_in(arena);
        list.push(single);
        statements.push(Node::StmtUseList(arena.alloc(StmtUseList {
            use_tkn: use_keyword,
            r#type: use_list.r#type.as_ref().map(|r#type| clone(arena, r#type)),
            uses: Some(list),
            semi_colon_tkn: semicolon,
            ..Default::default()
        })));
    }
    statements
}

fn use_token<'a>(arena: &'a Arena, line_whitespace: &str) -> &'a Token<'a> {
    tokens::with_trivia(
        arena,
        tokens::token(arena, TokenId::T_USE, "use"),
        tokens::whitespace(arena, line_whitespace),
    )
}

/// The newline and indentation printed before the `use` keyword, from the
/// last whitespace's final newline on, or a single newline.
fn line_leading_whitespace(use_token: Option<&Token<'_>>) -> String {
    let mut whitespace: &[u8] = b"";
    for item in use_token.and_then(|token| token.free_floating).unwrap_or_default() {
        if item.id == TokenId::T_WHITESPACE {
            whitespace = item.bytes();
        }
    }
    match whitespace.iter().rposition(|&byte| byte == b'\n') {
        Some(index) => String::from_utf8_lossy(&whitespace[index..]).into_owned(),
        None => "\n".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&OneUsePerLine::new(), source, expected);
    }

    fn unchanged(source: &str) {
        check(source, source);
    }

    #[test]
    fn splits_a_two_name_import_onto_its_own_lines() {
        check("<?php\nuse Foo\\A, Bar\\B;\n", "<?php\nuse Foo\\A;\nuse Bar\\B;\n");
    }

    #[test]
    fn keeps_the_blank_line_after_an_import_opening_the_namespace() {
        check(
            "<?php\nnamespace App;\n\nuse Foo\\A, Bar\\B;\n\nclass SomeClass\n{\n}\n",
            "<?php\nnamespace App;\n\nuse Foo\\A;\nuse Bar\\B;\n\nclass SomeClass\n{\n}\n",
        );
    }

    #[test]
    fn splits_a_three_name_import() {
        check(
            "<?php\nuse Foo\\A, Bar\\B, Baz;\n",
            "<?php\nuse Foo\\A;\nuse Bar\\B;\nuse Baz;\n",
        );
    }

    #[test]
    fn splits_an_import_sharing_the_open_tag_line() {
        check("<?php use Foo\\A, Bar\\B;", "<?php use Foo\\A;\nuse Bar\\B;");
    }

    #[test]
    fn keeps_a_semicolon_namespace_unbraced_while_splitting() {
        check(
            "<?php\n\nnamespace App;\n\nuse Foo\\A, Bar\\B;\n",
            "<?php\n\nnamespace App;\n\nuse Foo\\A;\nuse Bar\\B;\n",
        );
    }

    #[test]
    fn splits_imports_inside_a_braced_namespace() {
        check(
            "<?php\nnamespace App {\n    use Foo\\A, Bar\\B;\n}\n",
            "<?php\nnamespace App {\n    use Foo\\A;\n    use Bar\\B;\n}\n",
        );
    }

    #[test]
    fn leaves_single_imports_untouched() {
        unchanged("<?php\nuse Foo\\A;\nuse Bar\\B;\n");
    }

    #[test]
    fn splits_a_multi_trait_use_inside_a_class() {
        check(
            "<?php\nclass Foo\n{\n    use A, B;\n}\n",
            "<?php\nclass Foo\n{\n    use A;\n    use B;\n}\n",
        );
    }

    #[test]
    fn joins_the_member_after_a_trait_use_opening_the_class_on_the_next_line() {
        check(
            "<?php\nclass Foo\n{\n    use A, B;\n\n    /** @var int */\n    public $a;\n\n    public $b;\n}\n",
            "<?php\nclass Foo\n{\n    use A;\n    use B;\n    /** @var int */\n    public $a;\n\n    public $b;\n}\n",
        );
    }

    #[test]
    fn joins_a_split_trait_use_to_the_member_before_it() {
        check(
            "<?php\nclass Foo\n{\n    use A;\n\n    use B, C;\n\n    public $b;\n}\n",
            "<?php\nclass Foo\n{\n    use A;\n    use B;\n    use C;\n\n    public $b;\n}\n",
        );
    }

    #[test]
    fn puts_a_trait_listed_on_its_own_line_back_after_the_keyword() {
        check(
            "<?php\nclass Foo\n{\n    use A,\n        B;\n}\n",
            "<?php\nclass Foo\n{\n    use A;\n    use B;\n}\n",
        );
    }

    #[test]
    fn splits_trait_adaptations_to_the_trait_each_names() {
        check(
            "<?php\nclass Foo\n{\n    use A, B {\n        B::exec as execB;\n        A::exec insteadof B;\n    }\n}\n",
            "<?php\nclass Foo\n{\n    use A {\n        A::exec insteadof B;\n    }\n    use B {\n        B::exec as execB;\n    }\n}\n",
        );
    }

    #[test]
    fn splits_a_multi_trait_use_inside_an_anonymous_class() {
        check(
            "<?php\n$foo = new class {\n    use A, B;\n};\n",
            "<?php\n$foo = new class {\n    use A;\n    use B;\n};\n",
        );
    }

    #[test]
    fn leaves_a_trait_use_with_an_adaptation_naming_no_trait() {
        unchanged("<?php\nclass Foo\n{\n    use A, B {\n        exec as execAll;\n    }\n}\n");
    }

    #[test]
    fn leaves_a_trait_use_with_an_adaptation_naming_another_statement_s_trait() {
        unchanged("<?php\nclass Foo\n{\n    use C;\n    use A, B {\n        C::exec insteadof A;\n    }\n}\n");
    }

    #[test]
    fn leaves_a_trait_use_with_a_comment_before_its_closing_brace() {
        unchanged("<?php\nclass Foo\n{\n    use A, B {\n        A::exec as execA;\n        // keep\n    }\n}\n");
    }

    #[test]
    fn keeps_the_type_of_function_and_const_imports() {
        check(
            "<?php\nuse function foo, bar;\nuse const X, Y;\n",
            "<?php\nuse function foo;\nuse function bar;\nuse const X;\nuse const Y;\n",
        );
    }

    #[test]
    fn splits_several_imports_of_one_namespace() {
        check(
            "<?php\nnamespace App;\n\nuse A, B;\nuse C;\nuse D, E;\n\nclass Foo\n{\n}\n",
            "<?php\nnamespace App;\n\nuse A;\nuse B;\nuse C;\nuse D;\nuse E;\n\nclass Foo\n{\n}\n",
        );
    }
}
