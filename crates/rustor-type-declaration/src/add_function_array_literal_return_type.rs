//! Adds an `array` return type to a named function when every return yields
//! a direct array literal, or the body itself returns one and every other return is an array. Requires PHP 7.0+.

use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::flow::TypeMap;
use rustor_base::rule::internal::methodreturn::{
    always_returns, collect_returns, contains_yield, returns_direct_array, type_identifier,
};
use rustor_base::rule::internal::nodewalk::inspect_mut;

/// Types functions returning array literals.
#[derive(Default)]
pub struct AddFunctionArrayLiteralReturnType {
    php_version: Option<Version>,
    signatures: Option<Arc<Collector>>,
}

impl AddFunctionArrayLiteralReturnType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddFunctionArrayLiteralReturnType {
            php_version,
            signatures: None,
        }
    }

    /// Reads the project's signatures to type the returns that are no literal.
    pub fn with_signatures(mut self, signatures: Arc<Collector>) -> Self {
        self.signatures = Some(signatures);
        self
    }
}

impl Rule for AddFunctionArrayLiteralReturnType {
    fn name(&self) -> &'static str {
        "add-function-array-literal-return-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let flow = context.types(root, self.signatures.as_deref());
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtFunction(function) = node
                && function.return_type.is_none()
                && returns_arrays(function.stmts.as_deref().unwrap_or_default(), &flow)
            {
                function.return_type = Some(type_identifier(context.arena, "array"));
                changed = true;
            }
            true
        });
        changed
    }
}

/// Whether the body ends in a return on every path, each of an array literal or, next to a literal the body
/// itself returns, of a proven array.
fn returns_arrays<'a>(statements: &[Node<'a>], flow: &TypeMap) -> bool {
    let returns: Vec<_> = statements.iter().flat_map(collect_returns).collect();
    !returns.is_empty()
        && statements.last().is_some_and(always_returns)
        && !statements.iter().any(contains_yield)
        && returns_direct_array(&returns, statements, flow)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&AddFunctionArrayLiteralReturnType::default(), source, expected);
    }

    fn unchanged(source: &str) {
        check(source, source);
    }

    #[test]
    fn types_a_function_returning_an_array_literal_itself_and_arrays_elsewhere() {
        check(
            "<?php\nfunction items(array $items, $flag)\n{\n    if ($flag) {\n        return $items;\n    }\n\n    return ['items' => $items];\n}",
            "<?php\nfunction items(array $items, $flag): array\n{\n    if ($flag) {\n        return $items;\n    }\n\n    return ['items' => $items];\n}",
        );
        unchanged(
            "<?php\nfunction items($items, $flag)\n{\n    if ($flag) {\n        return $items;\n    }\n\n    return [];\n}",
        );
    }

    #[test]
    fn types_a_function_returning_an_array_literal() {
        check(
            "<?php\nfunction setupUsers()\n{\n    $user = create();\n\n    return [$user, 'name'];\n}",
            "<?php\nfunction setupUsers(): array\n{\n    $user = create();\n\n    return [$user, 'name'];\n}",
        );
    }

    #[test]
    fn types_a_function_returning_array_literals_in_every_branch() {
        check(
            "<?php\nfunction run($flag)\n{\n    if ($flag) {\n        return [1];\n    }\n    return [];\n}",
            "<?php\nfunction run($flag): array\n{\n    if ($flag) {\n        return [1];\n    }\n    return [];\n}",
        );
    }

    #[test]
    fn leaves_other_functions_untouched() {
        unchanged("<?php\nfunction run($flag)\n{\n    if ($flag) {\n        return [1];\n    }\n}");
        unchanged("<?php\nfunction run($flag)\n{\n    if ($flag) {\n        return null;\n    }\n    return [];\n}");
        unchanged("<?php\nfunction run()\n{\n    yield 1;\n    return [];\n}");
        unchanged("<?php\nfunction run(): iterable\n{\n    return [];\n}");
        unchanged("<?php\nfunction run()\n{\n    throw new Exception();\n}");
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php\nfunction run()\n{\n    return [];\n}";
        assert_rule(
            &AddFunctionArrayLiteralReturnType::new(Some(Version::new(5, 6))),
            source,
            source,
        );
    }
}
