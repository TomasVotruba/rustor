//! Makes `__debugInfo()` return an empty array instead of null, since PHP 8.5
//! deprecates the null return.

use php_parser::ast::{ExprArray, IntoNode, Node};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token};
use rustor_base::rule::internal::tokens;

const DEBUG_INFO: &str = "__debugInfo";

/// Rewrites `return null;` and `return;` in `__debugInfo()` to `return [];`.
/// A file calling `__debugInfo()` by hand is left alone, and so is a
/// generator, whose return value `getReturn()` exposes.
#[derive(Default)]
pub struct NullDebugInfoReturn {
    pub php_version: Option<Version>,
}

impl NullDebugInfoReturn {
    pub fn new(php_version: Option<Version>) -> Self {
        NullDebugInfoReturn { php_version }
    }
}

impl Rule for NullDebugInfoReturn {
    fn name(&self) -> &'static str {
        "null-debug-info-return"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["__debuginfo"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 5)))
        {
            return false;
        }
        if calls_debug_info(root) {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClassMethod(method) = node else {
                return true;
            };
            if !identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case(DEBUG_INFO)) {
                return true;
            }
            let Some(body) = method.stmt.as_mut() else {
                return true;
            };
            if is_generator(body) {
                return true;
            }
            for_each_own_node(body, &mut |node| {
                let Node::StmtReturn(statement) = node else {
                    return;
                };
                if statement
                    .expr
                    .as_ref()
                    .is_some_and(|expr| !funccall::is_constant(expr, "null"))
                {
                    return;
                }
                let leading = match &statement.expr {
                    Some(expr) => leading_token(expr).and_then(|token| token.free_floating),
                    None => tokens::whitespace(arena, " "),
                };
                statement.expr = Some(
                    ExprArray {
                        open_bracket_tkn: Some(tokens::with_trivia(arena, tokens::char_token(arena, b'['), leading)),
                        close_bracket_tkn: Some(tokens::char_token(arena, b']')),
                        ..Default::default()
                    }
                    .node(arena),
                );
                changed = true;
            });
            true
        });
        changed
    }
}

/// Whether the file holds a direct `->__debugInfo()`, `?->__debugInfo()` or
/// `::__debugInfo()` call.
fn calls_debug_info(root: &Node<'_>) -> bool {
    let mut found = false;
    inspect(root, &mut |node| {
        let name = match node {
            Node::ExprMethodCall(call) => call.method.as_ref(),
            Node::ExprNullsafeMethodCall(call) => call.method.as_ref(),
            Node::ExprStaticCall(call) => call.call.as_ref(),
            _ => None,
        };
        if identifier_name(name).is_some_and(|name| name.eq_ignore_ascii_case(DEBUG_INFO)) {
            found = true;
        }
        !found
    });
    found
}

/// Whether a method body yields, outside nested functions and classes.
fn is_generator(body: &Node<'_>) -> bool {
    let mut generator = false;
    inspect(body, &mut |node| match node {
        Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => false,
        Node::ExprYield(_) | Node::ExprYieldFrom(_) => {
            generator = true;
            true
        }
        _ => true,
    });
    generator
}

/// Visits the nodes of a method body, skipping nested functions and classes,
/// which return on their own behalf.
fn for_each_own_node<'a>(body: &mut Node<'a>, visit: &mut dyn FnMut(&mut Node<'a>)) {
    inspect_mut(body, &mut |node| match node {
        Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => false,
        _ => {
            visit(node);
            true
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&NullDebugInfoReturn::default(), source, expected);
    }

    #[test]
    fn replaces_an_explicit_null_return() {
        check(
            "<?php class Item { public function __debugInfo(): ?array { return null; } }",
            "<?php class Item { public function __debugInfo(): ?array { return []; } }",
        );
    }

    #[test]
    fn replaces_a_bare_return() {
        check(
            "<?php class Item { public function __debugInfo() { return; } }",
            "<?php class Item { public function __debugInfo() { return []; } }",
        );
    }

    #[test]
    fn replaces_every_null_return_and_keeps_the_array_one() {
        check(
            "<?php class Item { public function __debugInfo() { if ($this->hidden) { return NULL; } return ['id' => 1]; } }",
            "<?php class Item { public function __debugInfo() { if ($this->hidden) { return []; } return ['id' => 1]; } }",
        );
    }

    #[test]
    fn replaces_a_root_qualified_null() {
        check(
            "<?php class Item { public function __debugInfo() { return \\null; } }",
            "<?php class Item { public function __debugInfo() { return []; } }",
        );
    }

    #[test]
    fn matches_the_method_name_in_any_case() {
        check(
            "<?php class Item { public function __DEBUGINFO() { return null; } }",
            "<?php class Item { public function __DEBUGINFO() { return []; } }",
        );
    }

    #[test]
    fn replaces_it_in_an_anonymous_class() {
        check(
            "<?php new class { public function __debugInfo() { return null; } };",
            "<?php new class { public function __debugInfo() { return []; } };",
        );
    }

    #[test]
    fn leaves_a_closure_return_untouched() {
        let source =
            "<?php class Item { public function __debugInfo() { $filter = function () { return null; }; return []; } }";
        check(source, source);
    }

    #[test]
    fn leaves_a_different_method_untouched() {
        let source = "<?php class Item { public function differentMethod() { return null; } }";
        check(source, source);
    }

    #[test]
    fn leaves_a_generator_untouched() {
        let source = "<?php class Item { public function __debugInfo() { yield 1; return; } }";
        check(source, source);
    }

    #[test]
    fn leaves_a_file_calling_debug_info_directly_untouched() {
        let source = "<?php class Item { public function __debugInfo() { return null; } } var_dump((new Item())->__debugInfo() === null);";
        check(source, source);
    }

    #[test]
    fn leaves_a_parent_call_file_untouched() {
        let source =
            "<?php class Item extends Base { public function __debugInfo() { return parent::__debugInfo(); } }";
        check(source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php class Item { public function __debugInfo() { return null; } }";
        assert_rule(&NullDebugInfoReturn::new(Some(Version::new(8, 4))), source, source);
    }
}
