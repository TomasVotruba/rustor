//! Spells out the null an untyped function returns when it also returns a
//! value: a bare `return;` becomes `return null;`, and a body whose end is
//! reachable gains a closing `return null;`. As in Rector, one returning a
//! value of an unknown type is left alone.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, ExprConstFetch, IntoNode, Name, Node, StmtReturn, Vec};
use php_parser::token::{Token, TokenId};

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{self, doc_comment, parse_return_line};
use rustor_base::rule::internal::flow::TypeMap;
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nativefunction;
use rustor_base::rule::internal::nodeutil::{identifier_name, name_part, text};
use rustor_base::rule::internal::nodewalk::{self, token_comments, token_text};
use rustor_base::rule::internal::tokens;

/// Makes the implicit null return of an untyped function explicit.
#[derive(Default)]
pub struct ExplicitReturnNull {
    signatures: Option<Arc<Collector>>,
}

impl ExplicitReturnNull {
    pub fn new() -> Self {
        Self::default()
    }

    /// Also types the calls of functions and methods of other scanned files.
    pub fn with_collector(signatures: Arc<Collector>) -> Self {
        ExplicitReturnNull {
            signatures: Some(signatures),
        }
    }
}

impl Rule for ExplicitReturnNull {
    fn name(&self) -> &'static str {
        "explicit-return-null"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let types = context.types(root, self.signatures.as_deref());
        let mut never_functions = HashSet::new();
        nodewalk::inspect(root, &mut |node| {
            if let Node::StmtFunction(function) = node
                && is_never(
                    function.return_type.as_ref(),
                    docblock::function_leading_token(function),
                )
                && let Some(Node::Identifier(name)) = &function.name
            {
                never_functions.insert(text(name.value).to_lowercase());
            }
            true
        });

        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            match node {
                Node::StmtFunction(_) => {
                    let analyser = Completion {
                        types: &types,
                        never_functions: &never_functions,
                        never_methods: HashSet::new(),
                    };
                    let indentation = nodewalk::indentation(node);
                    let Node::StmtFunction(function) = node else {
                        return true;
                    };
                    let Some(plan) = plan(
                        function.stmts.as_deref().unwrap_or_default(),
                        function.close_curly_bracket_tkn,
                        function.ampersand_tkn,
                        function.return_type.as_ref(),
                        &analyser,
                    ) else {
                        return true;
                    };
                    apply_plan(arena, &plan, &mut function.stmts, &indentation);
                    replace_void_in_return_tag(arena, docblock::function_leading_token_mut(function));
                    changed = true;
                }
                Node::StmtClass(class) => changed |= rewrite_methods(arena, &mut class.stmts, &types, &never_functions),
                Node::StmtTrait(class) => changed |= rewrite_methods(arena, &mut class.stmts, &types, &never_functions),
                Node::StmtEnum(class) => changed |= rewrite_methods(arena, &mut class.stmts, &types, &never_functions),
                _ => {}
            }
            true
        });
        changed
    }
}

fn rewrite_methods<'a>(
    arena: &'a Arena,
    class_statements: &mut Option<Vec<'a, Node<'a>>>,
    types: &TypeMap,
    never_functions: &HashSet<String>,
) -> bool {
    let mut changed = false;
    let mut analyser = Completion {
        types,
        never_functions,
        never_methods: HashSet::new(),
    };
    for statement in class_statements.iter().flatten() {
        if let Node::StmtClassMethod(method) = statement
            && is_never(method.return_type.as_ref(), docblock::method_leading_token(method))
            && let Some(Node::Identifier(name)) = &method.name
        {
            analyser.never_methods.insert(text(name.value).to_lowercase());
        }
    }

    for statement in class_statements.iter_mut().flatten() {
        let indentation = nodewalk::indentation(statement);
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        let Some(Node::Identifier(name)) = &method.name else {
            continue;
        };
        if text(name.value).eq_ignore_ascii_case("__construct") {
            continue;
        }
        let Some(Node::StmtStmtList(body)) = &mut method.stmt else {
            continue;
        };
        let Some(plan) = plan(
            body.stmts.as_deref().unwrap_or_default(),
            body.close_curly_bracket_tkn,
            method.ampersand_tkn,
            method.return_type.as_ref(),
            &analyser,
        ) else {
            continue;
        };
        apply_plan(arena, &plan, &mut body.stmts, &indentation);
        replace_void_in_return_tag(arena, docblock::method_leading_token_mut(method));
        changed = true;
    }
    changed
}

/// What a body needs: the bare returns to spell out, and whether a closing
/// return goes after its reachable end.
struct Plan {
    bare_returns: HashSet<usize>,
    append_return: bool,
}

fn plan(
    statements: &[Node<'_>],
    close_brace: Option<&Token<'_>>,
    ampersand: Option<&Token<'_>>,
    return_type: Option<&Node<'_>>,
    analyser: &Completion<'_>,
) -> Option<Plan> {
    if return_type.is_some() || ampersand.is_some() || close_brace.is_none() {
        return None;
    }
    let (bare_returns, has_value_return) = scan_body(statements, analyser.types)?;
    if !has_value_return {
        return None;
    }
    let append_return = analyser.sequence(statements);
    if !append_return && bare_returns.is_empty() {
        return None;
    }
    // a comment before the closing brace would end up above the new return
    if append_return && !token_comments(close_brace).is_empty() {
        return None;
    }
    Some(Plan {
        bare_returns,
        append_return,
    })
}

fn apply_plan<'a>(arena: &'a Arena, plan: &Plan, statements: &mut Option<Vec<'a, Node<'a>>>, indentation: &str) {
    for statement in statements.iter_mut().flatten() {
        nodewalk::inspect_mut(statement, &mut |node| {
            if let Node::StmtReturn(statement) = node
                && plan.bare_returns.contains(&address(statement))
            {
                statement.expr = Some(null_constant(arena));
            }
            true
        });
    }
    if plan.append_return {
        let return_tkn = tokens::with_trivia(
            arena,
            tokens::token(arena, TokenId::T_RETURN, "return"),
            tokens::whitespace(arena, &format!("\n{indentation}    ")),
        );
        statements.get_or_insert_with(|| Vec::new_in(arena)).push(
            StmtReturn {
                return_tkn: Some(return_tkn),
                expr: Some(null_constant(arena)),
                semi_colon_tkn: Some(tokens::char_token(arena, b';')),
                ..Default::default()
            }
            .node(arena),
        );
    }
}

fn address(statement: &StmtReturn<'_>) -> usize {
    statement as *const StmtReturn<'_> as usize
}

/// The bare returns of a body and whether it returns a value other than
/// null, skipping nested functions, closures and classes. None when a goto, a
/// label, a yield or a value of an unknown type shows up.
fn scan_body(statements: &[Node<'_>], types: &TypeMap) -> Option<(HashSet<usize>, bool)> {
    let mut bare_returns = HashSet::new();
    let mut has_value_return = false;
    let mut supported = true;
    for statement in statements {
        nodewalk::inspect(statement, &mut |node| {
            match node {
                Node::StmtFunction(_)
                | Node::ExprClosure(_)
                | Node::ExprArrowFunction(_)
                | Node::StmtClass(_)
                | Node::StmtInterface(_)
                | Node::StmtTrait(_)
                | Node::StmtEnum(_) => return false,
                Node::StmtGoto(_) | Node::StmtLabel(_) | Node::ExprYield(_) | Node::ExprYieldFrom(_) => {
                    supported = false;
                }
                Node::StmtReturn(statement) => match &statement.expr {
                    None => {
                        bare_returns.insert(address(statement));
                    }
                    Some(expr) if !funccall::is_constant(expr, "null") => {
                        has_value_return = true;
                        supported &= is_typed(expr, types);
                    }
                    Some(_) => {}
                },
                _ => {}
            }
            true
        });
    }
    supported.then_some((bare_returns, has_value_return))
}

/// Whether the type of a returned value is known.
fn is_typed(expr: &Node<'_>, types: &TypeMap) -> bool {
    // a repeated native call is left out of the flow types, as a check of the first may narrow it
    matches!(expr, Node::ExprCastObject(_))
        || types.get(expr).is_some()
        || nativefunction::return_type(expr)
            .or_else(|| nativefunction::union_return_type(expr))
            .or_else(|| nativefunction::call_return_type(expr))
            .is_some_and(|known| known != "mixed")
}

/// Answers whether control can run past the end of a statement, treating a
/// call to a function or method declared never-returning as an exit.
struct Completion<'s> {
    types: &'s TypeMap,
    never_functions: &'s HashSet<String>,
    never_methods: HashSet<String>,
}

impl Completion<'_> {
    fn sequence(&self, statements: &[Node<'_>]) -> bool {
        statements.iter().all(|statement| self.completes(statement))
    }

    fn completes_option(&self, statement: Option<&Node<'_>>) -> bool {
        statement.is_none_or(|statement| self.completes(statement))
    }

    fn completes(&self, statement: &Node<'_>) -> bool {
        match statement {
            Node::StmtReturn(_)
            | Node::StmtThrow(_)
            | Node::StmtGoto(_)
            | Node::StmtBreak(_)
            | Node::StmtContinue(_) => false,
            Node::StmtExpression(node) => !node.expr.as_ref().is_some_and(|expr| self.exits(expr)),
            Node::StmtStmtList(node) => self.sequence(node.stmts.as_deref().unwrap_or_default()),
            Node::StmtIf(node) => {
                if node.r#else.is_none()
                    || self.completes_option(node.stmt.as_ref())
                    || self.completes_option(node.r#else.as_ref())
                {
                    return true;
                }
                node.else_if.iter().flatten().any(|else_if| self.completes(else_if))
            }
            Node::StmtElseIf(node) => self.completes_option(node.stmt.as_ref()),
            Node::StmtElse(node) => self.completes_option(node.stmt.as_ref()),
            Node::StmtWhile(node) => !is_true(node.cond.as_ref()) || leaves_loop(node.stmt.as_ref(), false),
            Node::StmtFor(node) => {
                if let Some(last) = node.cond.as_deref().unwrap_or_default().last()
                    && !is_true(Some(last))
                {
                    return true;
                }
                leaves_loop(node.stmt.as_ref(), false)
            }
            Node::StmtDo(node) => {
                if is_true(node.cond.as_ref()) {
                    return leaves_loop(node.stmt.as_ref(), false);
                }
                self.completes_option(node.stmt.as_ref()) || leaves_loop(node.stmt.as_ref(), true)
            }
            Node::StmtSwitch(node) => self.switch_completes(node.cases.as_deref().unwrap_or_default()),
            Node::StmtTry(node) => {
                if let Some(Node::StmtFinally(finally)) = &node.finally
                    && !self.sequence(finally.stmts.as_deref().unwrap_or_default())
                {
                    return false;
                }
                if self.sequence(node.stmts.as_deref().unwrap_or_default()) {
                    return true;
                }
                node.catches.iter().flatten().any(|catch| {
                    matches!(catch, Node::StmtCatch(catch) if self.sequence(catch.stmts.as_deref().unwrap_or_default()))
                })
            }
            _ => true,
        }
    }

    /// Without a default an unmatched value skips the switch, a break leaves
    /// it, and otherwise every case falls through to the last one.
    fn switch_completes(&self, cases: &[Node<'_>]) -> bool {
        let has_default = cases.iter().any(|case| matches!(case, Node::StmtDefault(_)));
        if !has_default || cases.is_empty() {
            return true;
        }
        if cases.iter().any(|case| leaves_loop(Some(case), true)) {
            return true;
        }
        match cases.last() {
            Some(Node::StmtCase(last)) => self.sequence(last.stmts.as_deref().unwrap_or_default()),
            Some(Node::StmtDefault(last)) => self.sequence(last.stmts.as_deref().unwrap_or_default()),
            _ => true,
        }
    }

    /// Whether an expression statement never lets control continue.
    fn exits(&self, expr: &Node<'_>) -> bool {
        match expr {
            Node::ExprExit(_) | Node::ExprThrow(_) => true,
            Node::ExprFunctionCall(node) => funccall::single_name_part(node.function.as_ref())
                .is_some_and(|part| self.never_functions.contains(&text(part.value).to_lowercase())),
            Node::ExprMethodCall(node) => {
                let Some(variable @ Node::ExprVariable(_)) = &node.var else {
                    return false;
                };
                token_text(variable) == "$this" && self.is_never_method(node.method.as_ref())
            }
            Node::ExprStaticCall(node) => {
                let class_name = node.class.as_ref().map(token_text).unwrap_or_default().to_lowercase();
                (class_name == "self" || class_name == "static") && self.is_never_method(node.call.as_ref())
            }
            _ => false,
        }
    }

    fn is_never_method(&self, name: Option<&Node<'_>>) -> bool {
        matches!(name, Some(Node::Identifier(_)))
            && identifier_name(name).is_some_and(|name| self.never_methods.contains(&name.to_lowercase()))
    }
}

/// Whether a break - or, when continues count, a continue - inside the body
/// targets the loop or switch owning it.
fn leaves_loop(body: Option<&Node<'_>>, count_continue: bool) -> bool {
    let Some(body) = body else {
        return false;
    };
    let mut found = false;
    walk_jumps(body, 1, count_continue, &mut found);
    found
}

fn walk_jumps(node: &Node<'_>, depth: usize, count_continue: bool, found: &mut bool) {
    nodewalk::inspect(node, &mut |child| {
        if *found {
            return false;
        }
        match child {
            Node::StmtFunction(_)
            | Node::ExprClosure(_)
            | Node::ExprArrowFunction(_)
            | Node::StmtClass(_)
            | Node::StmtInterface(_)
            | Node::StmtTrait(_)
            | Node::StmtEnum(_) => return false,
            Node::StmtWhile(_) | Node::StmtFor(_) | Node::StmtForeach(_) | Node::StmtDo(_) | Node::StmtSwitch(_)
                if !std::ptr::eq(child, node) =>
            {
                walk_jumps(child, depth + 1, count_continue, found);
                return false;
            }
            Node::StmtBreak(statement) => *found = jump_level(statement.expr.as_ref()) == depth,
            Node::StmtContinue(statement) => {
                *found = count_continue && jump_level(statement.expr.as_ref()) == depth;
            }
            _ => {}
        }
        true
    });
}

/// The level of a break or continue; a level it cannot read counts as
/// targeting the innermost loop.
fn jump_level(expr: Option<&Node<'_>>) -> usize {
    let Some(Node::ScalarLnumber(number)) = expr else {
        return 1;
    };
    match text(number.value).parse::<i64>() {
        Ok(level) if level >= 1 => usize::try_from(level).unwrap_or(1),
        _ => 1,
    }
}

fn is_true(expr: Option<&Node<'_>>) -> bool {
    match expr {
        Some(Node::ExprBrackets(brackets)) => is_true(brackets.expr.as_ref()),
        Some(expr) => funccall::is_constant(expr, "true"),
        None => false,
    }
}

/// Whether a declaration returns never, natively or by its @return tag.
fn is_never(return_type: Option<&Node<'_>>, doc_carrier: Option<&Token<'_>>) -> bool {
    if let Some(return_type) = return_type {
        return token_text(return_type).eq_ignore_ascii_case("never");
    }
    let Some((_, comment)) = doc_comment(doc_carrier) else {
        return false;
    };
    comment
        .split('\n')
        .any(|line| parse_return_line(line).is_some_and(|tag| tag.r#type.eq_ignore_ascii_case("never")))
}

/// Turns `@return X|void` into `@return X|null`, dropping void when null is
/// already a member.
fn replace_void_in_return_tag<'a>(arena: &'a Arena, carrier: Option<&mut &'a Token<'a>>) {
    let Some(carrier) = carrier else {
        return;
    };
    let Some((doc_index, comment)) = doc_comment(Some(*carrier)) else {
        return;
    };
    let mut lines: std::vec::Vec<String> = comment.split('\n').map(str::to_string).collect();
    let mut changed = false;
    for line in &mut lines {
        let Some(tag) = parse_return_line(line) else {
            continue;
        };
        if !tag.r#type.contains('|') {
            continue;
        }
        let members: std::vec::Vec<&str> = tag.r#type.split('|').collect();
        let has_null = members.iter().any(|member| member.eq_ignore_ascii_case("null"));
        let has_void = members.iter().any(|member| member.eq_ignore_ascii_case("void"));
        if !has_void {
            continue;
        }
        let new_members: std::vec::Vec<&str> = members
            .iter()
            .filter_map(|member| match member.eq_ignore_ascii_case("void") {
                true if has_null => None,
                true => Some("null"),
                false => Some(*member),
            })
            .collect();
        *line = line.replacen(&tag.r#type, &new_members.join("|"), 1);
        changed = true;
    }
    if changed {
        docblock::update(arena, carrier, doc_index, &lines.join("\n"));
    }
}

fn null_constant(arena: &Arena) -> Node<'_> {
    let mut parts = Vec::new_in(arena);
    parts.push(name_part(arena, "null", tokens::whitespace(arena, " ")));
    ExprConstFetch {
        r#const: Some(
            Name {
                parts: Some(parts),
                ..Default::default()
            }
            .node(arena),
        ),
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use super::ExplicitReturnNull;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&ExplicitReturnNull::new(), source, expected);
    }

    #[test]
    fn appends_return_null_after_a_reachable_end() {
        check(
            "<?php\nclass Demo\n{\n    public function run($number)\n    {\n        if ($number > 50) {\n            return 'yes';\n        }\n    }\n}",
            "<?php\nclass Demo\n{\n    public function run($number)\n    {\n        if ($number > 50) {\n            return 'yes';\n        }\n        return null;\n    }\n}",
        );
    }

    #[test]
    fn spells_a_bare_return_and_swaps_void_for_null_in_the_doc() {
        check(
            "<?php\n/**\n * @return int|void\n */\nfunction run($number)\n{\n    if ($number > 50) {\n        return;\n    }\n    return 100;\n}",
            "<?php\n/**\n * @return int|null\n */\nfunction run($number)\n{\n    if ($number > 50) {\n        return null;\n    }\n    return 100;\n}",
        );
    }

    #[test]
    fn drops_void_when_null_is_already_in_the_doc_union() {
        check(
            "<?php\n/**\n * @return int|null|void\n */\nfunction run($number)\n{\n    if ($number > 50) {\n        return;\n    }\n    return 100;\n}",
            "<?php\n/**\n * @return int|null\n */\nfunction run($number)\n{\n    if ($number > 50) {\n        return null;\n    }\n    return 100;\n}",
        );
    }

    #[test]
    fn appends_after_a_while_true_left_by_break_2_from_a_nested_loop() {
        check(
            "<?php\nfunction run($items)\n{\n    while (true) {\n        foreach ($items as $item) {\n            break 2;\n        }\n        return 1;\n    }\n}",
            "<?php\nfunction run($items)\n{\n    while (true) {\n        foreach ($items as $item) {\n            break 2;\n        }\n        return 1;\n    }\n    return null;\n}",
        );
    }

    #[test]
    fn keeps_a_typed_function() {
        let source = "<?php\nfunction run($number): ?string\n{\n    if ($number) {\n        return 'yes';\n    }\n    return;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_by_reference_function() {
        let source = "<?php\nfunction &run($number)\n{\n    if ($number) {\n        return $number;\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_constructor() {
        let source = "<?php\nclass Demo\n{\n    public function __construct($number)\n    {\n        if ($number) {\n            return 'yes';\n        }\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_generator() {
        let source = "<?php\nfunction run($number)\n{\n    if ($number) {\n        return 1;\n    }\n    yield 2;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_body_ending_in_a_never_returning_static_call() {
        let source = "<?php\nclass Demo\n{\n    public function run($number)\n    {\n        if ($number) {\n            return 1;\n        }\n        static::fail();\n    }\n\n    /**\n     * @return never\n     */\n    private static function fail()\n    {\n        throw new \\Exception();\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_body_ending_in_an_endless_loop() {
        let source = "<?php\nfunction run()\n{\n    for (;;) {\n        if (mt_rand() === 0) {\n            return 'yay';\n        }\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_body_that_only_returns_null() {
        let source = "<?php\nfunction run($number)\n{\n    if ($number) {\n        return null;\n    }\n}";
        check(source, source);
    }

    #[test]
    fn ignores_a_value_returned_by_a_nested_closure() {
        let source = "<?php\nfunction run()\n{\n    $callback = function () {\n        return 1;\n    };\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_body_whose_closing_brace_carries_a_comment() {
        let source = "<?php\nfunction run($number)\n{\n    if ($number) {\n        return 1;\n    }\n    // done\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_function_returning_a_value_of_an_unknown_type() {
        for value in ["$this->load($name)", "$name", "call_user_func($name)"] {
            let source = format!(
                "<?php\nclass Demo\n{{\n    public function run($name)\n    {{\n        if ($name === 'one') {{\n            return 'one';\n        }}\n        if ($name) {{\n            return {value};\n        }}\n    }}\n}}"
            );
            check(&source, &source);
        }
    }

    #[test]
    fn spells_the_null_next_to_a_value_of_any_type_a_check_proves_falsy() {
        let source = |end: &str| {
            format!(
                "<?php\nclass Demo\n{{\n    public function run($name)\n    {{\n        if ($name === 'one') {{\n            return 'one';\n        }}\n        if ($name) {{\n            return $name ? 'yes' : $name;\n        }}{end}\n    }}\n}}"
            )
        };
        check(&source(""), &source("\n        return null;"));
    }

    #[test]
    fn spells_a_bare_return_next_to_a_typed_call_and_an_object_cast() {
        check(
            "<?php\nfunction run($name)\n{\n    if ($name === 1) {\n        return;\n    }\n    if ($name === 2) {\n        return (object) $name;\n    }\n    return strtolower($name);\n}",
            "<?php\nfunction run($name)\n{\n    if ($name === 1) {\n        return null;\n    }\n    if ($name === 2) {\n        return (object) $name;\n    }\n    return strtolower($name);\n}",
        );
    }
}
