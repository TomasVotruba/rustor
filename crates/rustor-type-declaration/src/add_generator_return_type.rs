//! Adds a `\Generator` return type to a method or function whose own body
//! yields: calling it always returns a Generator. Requires PHP 7.0+. A public
//! or protected method whose hierarchy cannot be proven is held back.

use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::methodreturn;
use rustor_base::rule::internal::nodeutil::is_return_type_forbidden;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};

const GENERATOR_TYPE: &str = "\\Generator";

/// Types yielding methods and functions as `\Generator`.
#[derive(Default)]
pub struct AddGeneratorReturnType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl AddGeneratorReturnType {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        AddGeneratorReturnType {
            php_version: Some(php_version),
            ..Self::default()
        }
    }

    /// Resolves the hierarchy against project-wide data, so a parent declared
    /// in another file is read.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        AddGeneratorReturnType {
            php_version,
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for AddGeneratorReturnType {
    fn name(&self) -> &'static str {
        "add-generator-return-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["yield"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let built;
        let class_registry = match &self.class_registry {
            Some(class_registry) => class_registry.as_ref(),
            None => {
                built = methodreturn::file_registry(root);
                &built
            }
        };
        let is_typable = methodreturn::overridable_gate(root, class_registry);
        let check = methodreturn::OverrideCheck::new(root, class_registry);
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            match node {
                Node::StmtClassMethod(method) => {
                    if method.return_type.is_some() || !is_typable(method) || is_return_type_forbidden(method) {
                        return true;
                    }
                    let Some(Node::StmtStmtList(body)) = &method.stmt else {
                        return true;
                    };
                    if yields(body.stmts.as_deref()) && check.fits(method, GENERATOR_TYPE) {
                        method.return_type = Some(methodreturn::type_identifier(context.arena, GENERATOR_TYPE));
                        changed = true;
                    }
                }
                Node::StmtFunction(function) if function.return_type.is_none() && yields(function.stmts.as_deref()) => {
                    function.return_type = Some(methodreturn::type_identifier(context.arena, GENERATOR_TYPE));
                    changed = true;
                }
                _ => {}
            }
            true
        });
        changed
    }
}

/// Whether the statements yield in their own scope: a yield inside a nested
/// closure, function or class does not count. As Rector's `YieldNodeFinder`, only a body of expression statements
/// counts: it stops at any other statement, as a loop or an `if`, with no yield found.
fn yields(statements: Option<&[Node<'_>]>) -> bool {
    let statements = statements.unwrap_or_default();
    if !statements
        .iter()
        .all(|statement| matches!(statement, Node::StmtExpression(_)))
    {
        return false;
    }
    let mut found = false;
    for statement in statements {
        inspect(statement, &mut |node| {
            match node {
                Node::ExprYield(_) | Node::ExprYieldFrom(_) => found = true,
                Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => {
                    return false;
                }
                _ => {}
            }
            !found
        });
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn method(visibility: &str, params: &str, return_type: &str, body: &str) -> String {
        format!(
            "<?php\nclass Repository\n{{\n    {visibility}function handle({params}){return_type}\n    {{\n        {body}\n    }}\n}}"
        )
    }

    #[test]
    fn types_a_yielding_public_method() {
        assert_rule(
            &AddGeneratorReturnType::new(),
            &method("public ", "", "", "yield 1;"),
            &method("public ", "", ": \\Generator", "yield 1;"),
        );
    }

    #[test]
    fn types_an_empty_yield_and_a_yield_from() {
        assert_rule(
            &AddGeneratorReturnType::new(),
            &method("private ", "", "", "yield;\n        yield from $this->items;"),
            &method(
                "private ",
                "",
                ": \\Generator",
                "yield;\n        yield from $this->items;",
            ),
        );
    }

    #[test]
    fn leaves_a_body_with_other_statements_than_expressions_untouched() {
        // Rector's YieldNodeFinder stops at the first statement that is no expression
        for body in [
            "yield 1;\n        return 5;",
            "foreach ($this->items as $item) {\n            yield $item;\n        }",
        ] {
            assert_rule(
                &AddGeneratorReturnType::new(),
                &method("public ", "", "", body),
                &method("public ", "", "", body),
            );
        }
    }

    #[test]
    fn leaves_a_yield_inside_a_nested_closure_untouched() {
        assert_rule(
            &AddGeneratorReturnType::new(),
            &method("public ", "", "", "return function () { yield 1; };"),
            &method("public ", "", "", "return function () { yield 1; };"),
        );
    }

    #[test]
    fn leaves_a_method_with_a_return_type_untouched() {
        assert_rule(
            &AddGeneratorReturnType::new(),
            &method("public ", "", ": iterable", "yield 1;"),
            &method("public ", "", ": iterable", "yield 1;"),
        );
    }

    #[test]
    fn types_a_yielding_function() {
        assert_rule(
            &AddGeneratorReturnType::new(),
            r#"<?php
function items()
{
    yield 1;
}"#,
            r#"<?php
function items(): \Generator
{
    yield 1;
}"#,
        );
    }

    #[test]
    fn leaves_the_constructor_untouched() {
        assert_rule(
            &AddGeneratorReturnType::new(),
            r#"<?php
final class Repository
{
    public function __construct()
    {
        yield;
    }
}"#,
            r#"<?php
final class Repository
{
    public function __construct()
    {
        yield;
    }
}"#,
        );
    }

    #[test]
    fn skips_a_public_method_a_subclass_overrides() {
        assert_rule(
            &AddGeneratorReturnType::new(),
            r#"<?php
class Repository
{
    public function handle()
    {
        yield 1;
    }
}
class SpecialRepository extends Repository
{
    public function handle()
    {
        return [];
    }
}"#,
            r#"<?php
class Repository
{
    public function handle()
    {
        yield 1;
    }
}
class SpecialRepository extends Repository
{
    public function handle()
    {
        return [];
    }
}"#,
        );
    }

    #[test]
    fn skips_below_php70() {
        let source = method("public ", "", "", "yield 1;");
        assert_rule(
            &AddGeneratorReturnType::with_version(Version::new(5, 6)),
            &source,
            &source,
        );
    }
}
