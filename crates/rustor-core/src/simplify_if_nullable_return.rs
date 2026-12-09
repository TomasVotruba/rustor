//! Folds `$value = $this->find(); if (! $value instanceof Item) { return null; } return $value;` into
//! `return $this->find();`, and the flipped `if ($value instanceof Item) { return $value; } return null;` the
//! same way. It holds only when the call can yield nothing but an Item or null, so the call must reach a
//! method of the same class declaring the native return type `?Item` - an override may only narrow it. The
//! variable must be a local the method mentions nowhere else.

use std::collections::HashMap;

use php_parser::ast::{Arena, IntoNode, Node, StmtReturn, Vec};
use php_parser::token::TokenId;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{
    comment_text, inspect, leading_token, rewrite_statements, set_leading_trivia, token_comments, token_text,
};
use rustor_base::rule::internal::returnscope::variable_name;
use rustor_base::rule::internal::{notnullreturn, tokens, variablescope};

/// Name no class, so an instanceof against them proves nothing.
const RESERVED_TYPES: &[&str] = &[
    "array", "bool", "callable", "false", "float", "int", "iterable", "mixed", "never", "null", "object", "parent",
    "self", "static", "string", "true", "void",
];

/// Replaces a nullable call result checked by instanceof with the call.
#[derive(Default)]
pub struct SimplifyIfNullableReturn;

impl Rule for SimplifyIfNullableReturn {
    fn name(&self) -> &'static str {
        "simplify-if-nullable-return"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        // statement list address -> index of the first statement of the triple to fold
        let mut folds: HashMap<usize, usize> = HashMap::new();
        inspect(root, &mut |node| {
            let class_statements = match node {
                Node::StmtClass(class) => class.stmts.as_deref(),
                Node::StmtTrait(class) => class.stmts.as_deref(),
                _ => return true,
            };
            let class_statements = class_statements.unwrap_or_default();
            for statement in class_statements {
                plan_method(statement, class_statements, &mut folds);
            }
            true
        });
        if folds.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        rewrite_statements(root, &mut |statements| {
            if let Some(&index) = folds.get(&list_address(statements)) {
                fold(arena, statements, index);
                changed = true;
            }
        });
        changed
    }
}

fn list_address(statements: &Vec<'_, Node<'_>>) -> usize {
    std::ptr::from_ref(statements) as usize
}

/// Finds the first eligible statement triple of each statement list of one method body, leaving the bodies
/// of nested functions and classes, which have their own variables, alone.
fn plan_method(method_node: &Node<'_>, class_statements: &[Node<'_>], folds: &mut HashMap<usize, usize>) {
    let Node::StmtClassMethod(method) = method_node else {
        return;
    };
    let Some(body @ Node::StmtStmtList(_)) = &method.stmt else {
        return;
    };
    // a method returning by reference returns the variable, not the call result
    if method.ampersand_tkn.is_some() || variablescope::has_hidden_access(body) {
        return;
    }
    inspect(body, &mut |node| {
        let statements = match node {
            Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => {
                return false;
            }
            Node::StmtStmtList(list) => list.stmts.as_ref(),
            Node::StmtCase(case) => case.stmts.as_ref(),
            Node::StmtDefault(default) => default.stmts.as_ref(),
            Node::StmtCatch(catch) => catch.stmts.as_ref(),
            Node::StmtFinally(finally) => finally.stmts.as_ref(),
            Node::StmtTry(try_stmt) => try_stmt.stmts.as_ref(),
            _ => return true,
        };
        if let Some(statements) = statements
            && let Some(index) = statements
                .windows(3)
                .position(|triple| can_fold(triple, method_node, class_statements))
        {
            folds.insert(list_address(statements), index);
        }
        true
    });
}

/// Whether an assignment, the instanceof check and the return after it fold into a direct return.
fn can_fold(triple: &[Node<'_>], method: &Node<'_>, class_statements: &[Node<'_>]) -> bool {
    let Node::StmtExpression(expression) = &triple[0] else {
        return false;
    };
    let Some(Node::ExprAssign(assign)) = &expression.expr else {
        return false;
    };
    let Some(name) = assign.var.as_ref().and_then(variable_name) else {
        return false;
    };
    if name == "$this" {
        return false;
    }
    let Some(class_name) = checked_class(&triple[1], &triple[2], name) else {
        return false;
    };
    let Some(return_type) = called_return_type(assign.expr.as_ref(), class_statements) else {
        return false;
    };
    if !return_type.eq_ignore_ascii_case(&class_name) {
        return false;
    }
    // the variable lives only in these three statements
    if variablescope::count_variable(method, name) != 3 {
        return false;
    }

    // a leading comment moves onto the return, a docblock typing the variable would be stale, and any other
    // comment would be lost
    let Some(leading) = leading_token(&triple[0]) else {
        return false;
    };
    if leading
        .free_floating
        .unwrap_or_default()
        .iter()
        .any(|trivia| trivia.id == TokenId::T_DOC_COMMENT)
    {
        return false;
    }
    comment_text(&triple[0]) == token_comments(Some(leading))
        && comment_text(&triple[1]).is_empty()
        && comment_text(&triple[2]).is_empty()
}

/// Replaces the triple at index with the direct return of the call.
fn fold<'a>(arena: &'a Arena, statements: &mut Vec<'a, Node<'a>>, index: usize) {
    statements.remove(index + 2);
    statements.remove(index + 1);
    let trivia = leading_token(&statements[index]).and_then(|leading| leading.free_floating);
    let Node::StmtExpression(expression) = &mut statements[index] else {
        return;
    };
    let Some(Node::ExprAssign(assign)) = &mut expression.expr else {
        return;
    };
    let Some(mut call) = assign.expr.take() else {
        return;
    };
    set_leading_trivia(arena, &mut call, tokens::whitespace(arena, " "));
    let return_tkn = tokens::with_trivia(arena, tokens::token(arena, TokenId::T_RETURN, "return"), trivia);
    statements[index] = StmtReturn {
        return_tkn: Some(return_tkn),
        expr: Some(call),
        semi_colon_tkn: expression.semi_colon_tkn,
        ..Default::default()
    }
    .node(arena);
}

/// Matches `if (! $name instanceof X) { return null; } return $name;` or
/// `if ($name instanceof X) { return $name; } return null;`, returning X.
fn checked_class(if_node: &Node<'_>, next: &Node<'_>, name: &str) -> Option<String> {
    let Node::StmtIf(if_stmt) = if_node else {
        return None;
    };
    if if_stmt.colon_tkn.is_some()
        || if_stmt.else_if.as_deref().is_some_and(|else_ifs| !else_ifs.is_empty())
        || if_stmt.r#else.is_some()
    {
        return None;
    }
    let guarded = only_return(if_stmt.stmt.as_ref()?)?;

    let mut cond = unwrap(if_stmt.cond.as_ref()?);
    let mut negated = false;
    if let Node::ExprBooleanNot(boolean_not) = cond {
        cond = unwrap(boolean_not.expr.as_ref()?);
        negated = true;
    }
    let Node::ExprInstanceOf(instance_of) = cond else {
        return None;
    };
    if !returns_variable(instance_of.expr.as_ref(), name) {
        return None;
    }

    let matched = if negated {
        notnullreturn::is_return_null(guarded) && returns_variable(return_expr(next), name)
    } else {
        returns_variable(return_expr(guarded), name) && notnullreturn::is_return_null(next)
    };
    if !matched {
        return None;
    }
    let (class_name, valid) = class_name(instance_of.class.as_ref());
    valid.then_some(class_name)
}

/// The class X of the `?X`, `X|null` or `null|X` native return type of the method a `$this->method()`,
/// `self::method()` or `static::method()` call reaches in the same class.
fn called_return_type(call: Option<&Node<'_>>, class_statements: &[Node<'_>]) -> Option<String> {
    let method_name = match call? {
        Node::ExprMethodCall(call) => {
            if call.var.as_ref().and_then(variable_name) != Some("$this") {
                return None;
            }
            call.method.as_ref()
        }
        Node::ExprStaticCall(call) => {
            // a named class may resolve to another class than the enclosing one
            let (class, _) = class_name(call.class.as_ref());
            if class != "self" && class != "static" {
                return None;
            }
            call.call.as_ref()
        }
        _ => return None,
    };
    let name = identifier_name(method_name)?;

    for statement in class_statements {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        if identifier_name(method.name.as_ref()).is_some_and(|declared| declared.eq_ignore_ascii_case(name)) {
            return nullable_class(method.return_type.as_ref());
        }
    }
    None
}

/// X of a `?X`, `X|null` or `null|X` type.
fn nullable_class(return_type: Option<&Node<'_>>) -> Option<String> {
    match return_type? {
        Node::Nullable(nullable) => {
            let (class_name, valid) = class_name(nullable.expr.as_ref());
            valid.then_some(class_name)
        }
        Node::Union(union) => {
            let types = union.types.as_deref().unwrap_or_default();
            if types.len() != 2 {
                return None;
            }
            for (index, type_node) in types.iter().enumerate() {
                if token_text(type_node).eq_ignore_ascii_case("null") {
                    let (class_name, valid) = class_name(types.get(1 - index));
                    return valid.then_some(class_name);
                }
            }
            None
        }
        _ => None,
    }
}

/// The written name of a class reference and whether it names a class: a reserved type name is still
/// returned lowercased, so a caller can tell self and static apart.
fn class_name(node: Option<&Node<'_>>) -> (String, bool) {
    let Some(node @ (Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_))) = node else {
        return (String::new(), false);
    };
    let text = token_text(node);
    let lower = text.to_lowercase();
    if RESERVED_TYPES.contains(&lower.as_str()) {
        return (lower, false);
    }
    (text, true)
}

fn returns_variable(expr: Option<&Node<'_>>, name: &str) -> bool {
    expr.and_then(variable_name) == Some(name)
}

fn return_expr<'t, 'a>(statement: &'t Node<'a>) -> Option<&'t Node<'a>> {
    match statement {
        Node::StmtReturn(return_stmt) => return_stmt.expr.as_ref(),
        _ => None,
    }
}

fn unwrap<'t, 'a>(mut expr: &'t Node<'a>) -> &'t Node<'a> {
    while let Node::ExprBrackets(brackets) = expr
        && let Some(inner) = brackets.expr.as_ref()
    {
        expr = inner;
    }
    expr
}

/// The single return statement an `if` body consists of, braced or not.
fn only_return<'t, 'a>(body: &'t Node<'a>) -> Option<&'t Node<'a>> {
    let body = match body {
        Node::StmtStmtList(list) => match list.stmts.as_deref() {
            Some([single]) => single,
            _ => return None,
        },
        _ => body,
    };
    matches!(body, Node::StmtReturn(_)).then_some(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    const FINDER: &str = "    private function find(): ?Item\n    {\n        return null;\n    }\n\n";

    fn check(source: &str, expected: &str) {
        assert_rule(&SimplifyIfNullableReturn, source, expected);
    }

    fn with_finder(body: &str) -> String {
        format!("<?php\nclass Repository\n{{\n{FINDER}{body}")
    }

    #[test]
    fn returns_the_nullable_call_directly() {
        check(
            &with_finder(
                "    public function run()\n    {\n        $item = $this->find();\n        if (! $item instanceof Item) {\n            return null;\n        }\n\n        return $item;\n    }\n}",
            ),
            &with_finder("    public function run()\n    {\n        return $this->find();\n    }\n}"),
        );
    }

    #[test]
    fn folds_the_flipped_check_on_a_union_type() {
        check(
            "<?php\nclass Repository\n{\n    private function find(): Item|null\n    {\n        return null;\n    }\n\n    public function run()\n    {\n        // look up\n        $item = self::find();\n        if ($item instanceof Item) {\n            return $item;\n        }\n        return null;\n    }\n}",
            "<?php\nclass Repository\n{\n    private function find(): Item|null\n    {\n        return null;\n    }\n\n    public function run()\n    {\n        // look up\n        return self::find();\n    }\n}",
        );
    }

    #[test]
    fn skips_a_different_checked_class() {
        let source = with_finder(
            "    public function run()\n    {\n        $item = $this->find();\n        if (! $item instanceof Other) {\n            return null;\n        }\n        return $item;\n    }\n}",
        );
        check(&source, &source);
    }

    #[test]
    fn skips_a_method_without_a_nullable_return_type() {
        let source = "<?php\nclass Repository\n{\n    private function find()\n    {\n        return null;\n    }\n\n    public function run()\n    {\n        $item = $this->find();\n        if (! $item instanceof Item) {\n            return null;\n        }\n        return $item;\n    }\n}";
        check(source, source);
    }

    #[test]
    fn skips_a_call_on_another_object() {
        let source = with_finder(
            "    public function run($other)\n    {\n        $item = $other->find();\n        if (! $item instanceof Item) {\n            return null;\n        }\n        return $item;\n    }\n}",
        );
        check(&source, &source);
    }

    #[test]
    fn skips_a_variable_used_elsewhere() {
        let source = with_finder(
            "    public function run()\n    {\n        global $item;\n        $item = $this->find();\n        if (! $item instanceof Item) {\n            return null;\n        }\n        return $item;\n    }\n}",
        );
        check(&source, &source);
    }

    #[test]
    fn skips_an_assignment_typed_by_a_docblock() {
        let source = with_finder(
            "    public function run()\n    {\n        /** @var Item|null $item */\n        $item = $this->find();\n        if (! $item instanceof Item) {\n            return null;\n        }\n        return $item;\n    }\n}",
        );
        check(&source, &source);
    }

    #[test]
    fn skips_a_method_returning_by_reference() {
        let source = with_finder(
            "    public function &run()\n    {\n        $item = $this->find();\n        if (! $item instanceof Item) {\n            return null;\n        }\n        return $item;\n    }\n}",
        );
        check(&source, &source);
    }
}
