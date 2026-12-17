//! Adds a `never` return type to a closure that always throws and whose body
//! holds no `return`. A body with a branch is left alone, as in Rector.
//! Requires PHP 8.1+.

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::methodnever::is_never_body;
use rustor_base::rule::internal::methodreturn::type_identifier;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};

/// Types closures that always throw `never`.
#[derive(Default)]
pub struct AddClosureNeverReturnType {
    php_version: Option<Version>,
}

impl AddClosureNeverReturnType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddClosureNeverReturnType { php_version }
    }
}

impl Rule for AddClosureNeverReturnType {
    fn name(&self) -> &'static str {
        "add-closure-never-return-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 1)))
        {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::ExprClosure(closure) = node else {
                return true;
            };
            if closure.return_type.is_some() || closure.ampersand_tkn.is_some() {
                return true;
            }
            let statements = closure.stmts.as_deref().unwrap_or_default();
            if is_never_body(statements) && !has_branch(statements) {
                closure.return_type = Some(type_identifier(context.arena, "never"));
                changed = true;
            }
            true
        });
        changed
    }
}

/// Whether the statements hold a condition, a loop but `for`, or a catch, outside nested functions and classes.
fn has_branch(statements: &[Node<'_>]) -> bool {
    let mut found = false;
    for statement in statements {
        inspect(statement, &mut |node| {
            found |= matches!(
                node,
                Node::StmtIf(_)
                    | Node::StmtWhile(_)
                    | Node::StmtDo(_)
                    | Node::StmtForeach(_)
                    | Node::StmtSwitch(_)
                    | Node::StmtCatch(_)
                    | Node::ExprMatch(_)
            );
            !found
                && !matches!(
                    node,
                    Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_)
                )
        });
    }
    found
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::AddClosureNeverReturnType;
    use rustor_base::testing::assert_rule;

    #[test]
    fn applies() {
        let cases = [
            // types a closure that always throws
            (
                r#"<?php
$fail = function ($message) {
    throw new RuntimeException($message);
};"#,
                r#"<?php
$fail = function ($message): never {
    throw new RuntimeException($message);
};"#,
            ),
            // leaves a closure with branches alone, though all throw
            (
                r#"<?php
$fail = static function ($message) use ($code) {
    if ($message === null) {
        throw new LogicException();
    } else {
        throw new RuntimeException($message, $code);
    }
};"#,
                r#"<?php
$fail = static function ($message) use ($code) {
    if ($message === null) {
        throw new LogicException();
    } else {
        throw new RuntimeException($message, $code);
    }
};"#,
            ),
            // leaves a closure that can leave through a return untouched
            (
                r#"<?php
$fail = function ($message) {
    if ($message === null) {
        return;
    }
    throw new RuntimeException($message);
};"#,
                r#"<?php
$fail = function ($message) {
    if ($message === null) {
        return;
    }
    throw new RuntimeException($message);
};"#,
            ),
            // leaves a closure that throws on one branch only untouched
            (
                r#"<?php
$check = function ($message) {
    if ($message === null) {
        throw new LogicException();
    }
};"#,
                r#"<?php
$check = function ($message) {
    if ($message === null) {
        throw new LogicException();
    }
};"#,
            ),
            // leaves a generator closure untouched
            (
                r#"<?php
$rows = function () {
    yield 1;
    throw new RuntimeException();
};"#,
                r#"<?php
$rows = function () {
    yield 1;
    throw new RuntimeException();
};"#,
            ),
            // leaves an already typed closure untouched
            (
                r#"<?php
$fail = function (): void {
    throw new RuntimeException();
};"#,
                r#"<?php
$fail = function (): void {
    throw new RuntimeException();
};"#,
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&AddClosureNeverReturnType::new(None), source, expected);
        }
    }

    #[test]
    fn skips_below_php81() {
        let source = r#"<?php
$fail = function () {
    throw new RuntimeException();
};"#;
        assert_rule(
            &AddClosureNeverReturnType::new(Some(Version::new(8, 0))),
            source,
            source,
        );
    }

    #[test]
    fn ignores_a_return_tag() {
        assert_rule(
            &AddClosureNeverReturnType::new(None),
            "<?php\n/** @return int */\nfunction ($value) { throw new Exception(); };",
            "<?php\n/** @return int */\nfunction ($value): never { throw new Exception(); };",
        );
    }
}
