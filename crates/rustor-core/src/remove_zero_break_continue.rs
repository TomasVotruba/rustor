//! Drops the literal zero level from `break 0;` and `continue 0;`, which PHP
//! 5.4 made a fatal error. A variable level its scope only ever assigns an
//! integer literal takes that literal, any other variable level is dropped.

use std::collections::HashMap;

use php_parser::ast::{ExprVariable, IntoNode, Node, ScalarLnumber};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token};
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::variablescope::has_hidden_access;

/// Removes the zero level from break and continue statements.
#[derive(Default)]
pub struct RemoveZeroBreakContinue {
    pub php_version: Option<Version>,
}

impl RemoveZeroBreakContinue {
    pub fn new(php_version: Option<Version>) -> Self {
        RemoveZeroBreakContinue { php_version }
    }
}

type VariableLevels = HashMap<*const ExprVariable<'static>, i64>;

impl Rule for RemoveZeroBreakContinue {
    fn name(&self) -> &'static str {
        "remove-zero-break-continue"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["break", "continue"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(5, 4)))
        {
            return false;
        }
        let arena = context.arena;
        let variable_levels = resolve_variable_levels(root);
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let level = match node {
                Node::StmtBreak(statement) => &mut statement.expr,
                Node::StmtContinue(statement) => &mut statement.expr,
                _ => return true,
            };
            if is_zero_level(level.as_ref()) {
                *level = None;
                changed = true;
                return true;
            }
            let Some(variable @ Node::ExprVariable(expr_variable)) = level.as_ref() else {
                return true;
            };
            let carrier = leading_token(variable);
            if carries_comment(carrier) {
                return true;
            }
            match variable_levels.get(&address(expr_variable)) {
                None | Some(0) => {
                    *level = None;
                    changed = true;
                }
                Some(&value) if value > 0 => {
                    let number = tokens::token(arena, TokenId::T_LNUMBER, &value.to_string());
                    let number = tokens::with_trivia(arena, number, carrier.and_then(|carrier| carrier.free_floating));
                    *level = Some(
                        ScalarLnumber {
                            number_tkn: Some(number),
                            value: number.value,
                            ..Default::default()
                        }
                        .node(arena),
                    );
                    changed = true;
                }
                Some(_) => {}
            }
            true
        });
        changed
    }
}

fn address(variable: &ExprVariable<'_>) -> *const ExprVariable<'static> {
    (variable as *const ExprVariable<'_>).cast()
}

/// Maps each break or continue variable level to the integer literal its scope
/// assigns it, when that one assignment and the levels are the only places the
/// scope names the variable.
fn resolve_variable_levels(root: &Node<'_>) -> VariableLevels {
    let mut levels = VariableLevels::new();
    inspect(root, &mut |node| {
        if matches!(
            node,
            Node::Root(_) | Node::StmtFunction(_) | Node::StmtClassMethod(_) | Node::ExprClosure(_)
        ) && !has_hidden_access(node)
        {
            resolve_scope_levels(node, &mut levels);
        }
        true
    });
    levels
}

fn resolve_scope_levels(scope: &Node<'_>, levels: &mut VariableLevels) {
    let mut mentions: HashMap<String, usize> = HashMap::new();
    let mut assigned: HashMap<String, Vec<i64>> = HashMap::new();
    let mut level_variables: HashMap<String, Vec<*const ExprVariable<'static>>> = HashMap::new();
    inspect(scope, &mut |node| {
        if !std::ptr::eq(node, scope) && opens_scope(node) {
            return false;
        }
        match node {
            Node::ExprVariable(variable) => {
                if let Some(name) = identifier_name(variable.name.as_ref()) {
                    *mentions.entry(name.to_string()).or_default() += 1;
                }
            }
            Node::StmtExpression(statement) => {
                if let Some((name, value)) = integer_assignment(statement.expr.as_ref()) {
                    assigned.entry(name).or_default().push(value);
                }
            }
            Node::StmtBreak(statement) => add_level_variable(&mut level_variables, statement.expr.as_ref()),
            Node::StmtContinue(statement) => add_level_variable(&mut level_variables, statement.expr.as_ref()),
            _ => {}
        }
        true
    });
    for (name, variables) in level_variables {
        let Some([value]) = assigned.get(&name).map(Vec::as_slice) else {
            continue;
        };
        if mentions.get(&name).copied().unwrap_or_default() != 1 + variables.len() {
            continue;
        }
        for variable in variables {
            levels.insert(variable, *value);
        }
    }
}

/// Whether a node starts a variable scope or class body of its own.
fn opens_scope(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::StmtFunction(_)
            | Node::StmtClassMethod(_)
            | Node::ExprClosure(_)
            | Node::ExprArrowFunction(_)
            | Node::StmtClass(_)
            | Node::StmtInterface(_)
            | Node::StmtTrait(_)
            | Node::StmtEnum(_)
    )
}

fn add_level_variable(
    level_variables: &mut HashMap<String, Vec<*const ExprVariable<'static>>>,
    level: Option<&Node<'_>>,
) {
    let Some(Node::ExprVariable(variable)) = level else {
        return;
    };
    if let Some(name) = identifier_name(variable.name.as_ref()) {
        level_variables
            .entry(name.to_string())
            .or_default()
            .push(address(variable));
    }
}

/// Matches a `$name = 5;` statement.
fn integer_assignment(expression: Option<&Node<'_>>) -> Option<(String, i64)> {
    let Some(Node::ExprAssign(assign)) = expression else {
        return None;
    };
    let Some(Node::ScalarLnumber(number)) = assign.expr.as_ref() else {
        return None;
    };
    let Some(Node::ExprVariable(variable)) = assign.var.as_ref() else {
        return None;
    };
    let name = identifier_name(variable.name.as_ref())?;
    Some((name.to_string(), parse_int(text(number.value))?))
}

/// Whether an expression is an integer literal worth zero, read the way PHP
/// reads it, so `0`, `00`, `0x0` and `0b0` all count.
fn is_zero_level(level: Option<&Node<'_>>) -> bool {
    let Some(Node::ScalarLnumber(number)) = level else {
        return false;
    };
    !carries_comment(number.number_tkn) && parse_int(text(number.value)) == Some(0)
}

/// Whether a token has a comment among the trivia hanging off it.
fn carries_comment(token: Option<&Token<'_>>) -> bool {
    token
        .and_then(|token| token.free_floating)
        .is_some_and(|trivia| trivia.iter().any(|trivia| trivia.id != TokenId::T_WHITESPACE))
}

/// Parses an integer literal the way Go's `strconv.ParseInt(s, 0, 64)` does:
/// a `0x`, `0b`, `0o` or `0` prefix picks the base, underscores are allowed.
fn parse_int(literal: &str) -> Option<i64> {
    let digits = literal.replace('_', "");
    let lower = digits.to_ascii_lowercase();
    let (radix, rest) = if let Some(rest) = lower.strip_prefix("0x") {
        (16, rest)
    } else if let Some(rest) = lower.strip_prefix("0b") {
        (2, rest)
    } else if let Some(rest) = lower.strip_prefix("0o") {
        (8, rest)
    } else if lower.len() > 1 && lower.starts_with('0') {
        (8, &lower[1..])
    } else {
        (10, lower.as_str())
    };
    if rest.is_empty() || !rest.chars().all(|character| character.is_digit(radix)) {
        return None;
    }
    i64::from_str_radix(rest, radix).ok()
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::{Config, parse};

    use super::RemoveZeroBreakContinue;
    use rustor_base::rector::{FileContext, Rule};
    use rustor_base::testing::print;

    fn apply_and_print(rule: &RemoveZeroBreakContinue, source: &str, version: Version) -> String {
        let arena = Arena::new();
        let result = parse(&arena, source.as_bytes(), Config { version: Some(version) }).expect("supported version");
        assert!(result.errors.is_empty(), "parse errors: {:?}", result.errors);
        let mut root = result.root.expect("root node");
        let context = FileContext::new(&arena, &mut root);
        let before = print(&root);
        let changed = rule.apply(&mut root, &context);
        let after = print(&root);
        assert!(changed || before == after, "changed the tree but returned false");
        after
    }

    fn check(source: &str, expected: &str) {
        let actual = apply_and_print(&RemoveZeroBreakContinue::default(), source, Version::new(8, 0));
        assert_eq!(actual, expected, "\nexpected:\n{expected}\n\ngot:\n{actual}");
    }

    #[test]
    fn applies() {
        let cases = [
            // removes a zero break level in a while loop
            (
                "<?php\nwhile ($ok) {\n    break 0;\n}",
                "<?php\nwhile ($ok) {\n    break;\n}",
            ),
            // removes a zero continue level in a foreach loop
            (
                "<?php\nforeach ($items as $item) {\n    continue 0;\n}",
                "<?php\nforeach ($items as $item) {\n    continue;\n}",
            ),
            // removes a zero break level in a for loop
            (
                "<?php\nfor ($i = 0; $i < 10; ++$i) {\n    break 0;\n}",
                "<?php\nfor ($i = 0; $i < 10; ++$i) {\n    break;\n}",
            ),
            // removes a zero break level in a switch
            (
                "<?php\nswitch ($value) {\n    case 1:\n        break 0;\n}",
                "<?php\nswitch ($value) {\n    case 1:\n        break;\n}",
            ),
            // removes a zero continue level in a switch inside a loop
            (
                "<?php\nwhile ($ok) {\n    switch ($value) {\n        case 1:\n            continue 0;\n    }\n}",
                "<?php\nwhile ($ok) {\n    switch ($value) {\n        case 1:\n            continue;\n    }\n}",
            ),
            // removes a zero break level written in the alternative syntax
            (
                "<?php\nwhile ($ok):\n    break 0;\nendwhile;",
                "<?php\nwhile ($ok):\n    break;\nendwhile;",
            ),
            // removes a zero level inside a method
            (
                "<?php\nclass SomeClass\n{\n    public function run($items)\n    {\n        foreach ($items as $item) {\n            continue 0;\n        }\n    }\n}",
                "<?php\nclass SomeClass\n{\n    public function run($items)\n    {\n        foreach ($items as $item) {\n            continue;\n        }\n    }\n}",
            ),
            // keeps the spacing written before the semicolon
            ("<?php while ($ok) { break 0 ; }", "<?php while ($ok) { break ; }"),
            // removes a zero level written in hexadecimal
            ("<?php while ($ok) { break 0x0; }", "<?php while ($ok) { break; }"),
            // removes a zero level written with a leading zero
            ("<?php while ($ok) { break 00; }", "<?php while ($ok) { break; }"),
            // leaves a level-less break untouched
            (
                "<?php\nwhile ($ok) {\n    break;\n}",
                "<?php\nwhile ($ok) {\n    break;\n}",
            ),
            // leaves a level of one untouched
            (
                "<?php\nwhile ($ok) {\n    break 1;\n}",
                "<?php\nwhile ($ok) {\n    break 1;\n}",
            ),
            // leaves a level of two untouched
            (
                "<?php\nforeach ($rows as $row) {\n    foreach ($row as $cell) {\n        break 2;\n    }\n}",
                "<?php\nforeach ($rows as $row) {\n    foreach ($row as $cell) {\n        break 2;\n    }\n}",
            ),
            // leaves a continue level of two untouched
            (
                "<?php\nforeach ($rows as $row) {\n    foreach ($row as $cell) {\n        continue 2;\n    }\n}",
                "<?php\nforeach ($rows as $row) {\n    foreach ($row as $cell) {\n        continue 2;\n    }\n}",
            ),
            // drops an unresolved variable level
            (
                "<?php\nwhile ($ok) {\n    break $level;\n}",
                "<?php\nwhile ($ok) {\n    break;\n}",
            ),
            // replaces a variable continue level with the literal it is assigned
            (
                "<?php\nwhile ($ok) {\n    $level = 5;\n    continue $level;\n}",
                "<?php\nwhile ($ok) {\n    $level = 5;\n    continue 5;\n}",
            ),
            // drops a variable level assigned zero
            (
                "<?php\nfunction run()\n{\n    $level = 0;\n    while (true) {\n        break $level;\n    }\n}",
                "<?php\nfunction run()\n{\n    $level = 0;\n    while (true) {\n        break;\n    }\n}",
            ),
            // drops a variable level assigned more than once
            (
                "<?php\nfunction run()\n{\n    $level = 2;\n    $level = 3;\n    while (true) {\n        break $level;\n    }\n}",
                "<?php\nfunction run()\n{\n    $level = 2;\n    $level = 3;\n    while (true) {\n        break;\n    }\n}",
            ),
            // drops a variable level read elsewhere in its function
            (
                "<?php\nfunction run()\n{\n    $level = 2;\n    modify($level);\n    while (true) {\n        break $level;\n    }\n}",
                "<?php\nfunction run()\n{\n    $level = 2;\n    modify($level);\n    while (true) {\n        break;\n    }\n}",
            ),
            // drops a variable level assigned only in another function
            (
                "<?php\nfunction setUp()\n{\n    $level = 2;\n}\n\nfunction run()\n{\n    while (true) {\n        break $level;\n    }\n}",
                "<?php\nfunction setUp()\n{\n    $level = 2;\n}\n\nfunction run()\n{\n    while (true) {\n        break;\n    }\n}",
            ),
            // leaves a commented variable level untouched
            (
                "<?php\nwhile ($ok) {\n    break /* outer */ $level;\n}",
                "<?php\nwhile ($ok) {\n    break /* outer */ $level;\n}",
            ),
            // leaves a negative level untouched
            (
                "<?php\nwhile ($ok) {\n    break -1;\n}",
                "<?php\nwhile ($ok) {\n    break -1;\n}",
            ),
            // leaves a computed level untouched
            (
                "<?php\nwhile ($ok) {\n    break 1 - 1;\n}",
                "<?php\nwhile ($ok) {\n    break 1 - 1;\n}",
            ),
            // leaves a parenthesised level untouched
            (
                "<?php\nwhile ($ok) {\n    break (0);\n}",
                "<?php\nwhile ($ok) {\n    break (0);\n}",
            ),
            // leaves a constant level untouched
            (
                "<?php\nwhile ($ok) {\n    break LEVEL;\n}",
                "<?php\nwhile ($ok) {\n    break LEVEL;\n}",
            ),
            // leaves a commented level untouched
            (
                "<?php\nwhile ($ok) {\n    break /* outer */ 0;\n}",
                "<?php\nwhile ($ok) {\n    break /* outer */ 0;\n}",
            ),
            // leaves a return of zero untouched
            (
                "<?php\nfunction run()\n{\n    return 0;\n}",
                "<?php\nfunction run()\n{\n    return 0;\n}",
            ),
        ];
        for (source, expected) in cases {
            check(source, expected);
        }
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php\nwhile ($ok) {\n    break 0;\n}";
        let actual = apply_and_print(
            &RemoveZeroBreakContinue::new(Some(Version::new(5, 3))),
            source,
            Version::new(5, 3),
        );
        assert_eq!(actual, source);
    }

    #[test]
    fn applies_on_minimum_version() {
        let actual = apply_and_print(
            &RemoveZeroBreakContinue::new(Some(Version::new(5, 4))),
            "<?php\nwhile ($ok) {\n    break 0;\n}",
            Version::new(5, 4),
        );
        assert_eq!(actual, "<?php\nwhile ($ok) {\n    break;\n}");
    }

    /// Dropping the level leaves the keyword before its semicolon, which has to
    /// read back as a statement.
    #[test]
    fn rewrite_parses() {
        let sources = [
            "<?php\nwhile ($ok) {\n    break 0;\n}",
            "<?php\nforeach ($items as $item) {\n    continue 0;\n}",
            "<?php\nwhile ($ok):\n    break 0;\nendwhile;",
            "<?php\nswitch ($value) {\n    case 1:\n        break 0;\n}",
        ];
        for source in sources {
            let rewritten = apply_and_print(&RemoveZeroBreakContinue::default(), source, Version::new(8, 0));
            let arena = Arena::new();
            let result = parse(
                &arena,
                rewritten.as_bytes(),
                Config {
                    version: Some(Version::new(8, 0)),
                },
            )
            .expect("supported version");
            assert!(result.errors.is_empty(), "rewritten source does not parse: {rewritten}");
        }
    }
}
