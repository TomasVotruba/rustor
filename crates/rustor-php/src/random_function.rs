//! Moves the legacy random functions onto their PHP 7.0 successors: `rand()` becomes `random_int()`, `srand()`
//! `mt_srand()` and `getrandmax()` `mt_getrandmax()`. A bare `rand()` gains the range `random_int()` requires, and
//! literal bounds written high-first are put in order, since `random_int()` throws on them where `rand()` swapped
//! them. A bound may also be a local still holding the integer literal it was assigned, or a `self::` constant the
//! enclosing class declares with one. `rand()` with other bounds, in a file that seeds the generator, or in tests,
//! stays.

use std::collections::HashMap;
use std::path::Path;

use php_parser::ast::{Arena, ExprClassConstFetch, ExprFunctionCall, IntoNode, Node, ScalarLnumber};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::literalvariable;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{comment_text, inspect, inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::tokens;

/// Renames the legacy random functions.
#[derive(Default)]
pub struct RandomFunction {
    php_version: Option<Version>,
}

impl RandomFunction {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        RandomFunction {
            php_version: Some(php_version),
        }
    }
}

impl Rule for RandomFunction {
    fn name(&self) -> &'static str {
        "random-function"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }

        // random_int() ignores the seed, and secure randomness is not relevant in tests
        let keeps_rand = is_seeded(root) || context.path.is_some_and(is_test_file);
        let bounds = known_bounds(root);
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::ExprFunctionCall(call) = node {
                changed |= rename(arena, call, keeps_rand, &bounds);
            }
            true
        });
        changed
    }
}

fn replacement(name: &str) -> Option<&'static str> {
    match name {
        "getrandmax" => Some("mt_getrandmax"),
        "srand" => Some("mt_srand"),
        "rand" => Some("random_int"),
        _ => None,
    }
}

/// The key a bound is known by: the address of the variable or the class constant fetch.
fn bound_address(node: &Node<'_>) -> Option<usize> {
    match node {
        Node::ExprVariable(variable) => Some(literalvariable::address(variable)),
        Node::ExprClassConstFetch(fetch) => Some(std::ptr::from_ref::<ExprClassConstFetch<'_>>(fetch) as usize),
        _ => None,
    }
}

/// Maps the `rand()` bounds that are no literal but provably hold one, by [`bound_address`], to its value: a
/// local still holding its assigned integer literal, or a `self::` constant of the enclosing class with one. A
/// closure may be bound to another class, so its `self` is not read.
fn known_bounds(root: &Node<'_>) -> HashMap<usize, i64> {
    let mut bounds = HashMap::new();
    let is_int = |literal: &Node<'_>| int_literal(literal).is_some();
    for index in 0..2 {
        for (variable, literal) in literalvariable::arguments(root, "rand", 2, index, &is_int) {
            if let Some(value) = int_literal(literal) {
                bounds.insert(variable, value);
            }
        }
    }
    inspect(root, &mut |node| {
        let Node::StmtClass(class) = node else {
            return true;
        };
        let statements = class.stmts.as_deref().unwrap_or_default();
        let mut constants: HashMap<&str, i64> = HashMap::new();
        for statement in statements {
            let Node::StmtClassConstList(constant_list) = statement else {
                continue;
            };
            for constant in constant_list.consts.iter().flatten() {
                let Node::StmtConstant(constant) = constant else {
                    continue;
                };
                if let Some(name) = identifier_name(constant.name.as_ref())
                    && let Some(value) = constant.expr.as_ref().and_then(int_literal)
                {
                    constants.insert(name, value);
                }
            }
        }
        for statement in statements {
            let Node::StmtClassMethod(method) = statement else {
                continue;
            };
            let Some(body) = method.stmt.as_ref() else {
                continue;
            };
            inspect(body, &mut |inner| match inner {
                Node::StmtClass(_) | Node::StmtFunction(_) | Node::ExprClosure(_) | Node::ExprArrowFunction(_) => false,
                Node::ExprClassConstFetch(fetch) => {
                    if let Some(name) = identifier_name(fetch.r#const.as_ref())
                        && let Some(&value) = constants.get(name)
                        && fetch.class.as_ref().is_some_and(is_self)
                        && let Some(address) = bound_address(inner)
                    {
                        bounds.insert(address, value);
                    }
                    true
                }
                _ => true,
            });
        }
        true
    });
    bounds
}

fn is_self(class: &Node<'_>) -> bool {
    let Node::Name(name) = class else {
        return false;
    };
    match name.parts.as_deref().unwrap_or_default() {
        [Node::NamePart(part)] => text(part.value).eq_ignore_ascii_case("self"),
        _ => false,
    }
}

/// Renames the call, reporting whether it did.
fn rename<'a>(
    arena: &'a Arena,
    call: &mut ExprFunctionCall<'a>,
    keeps_rand: bool,
    bounds: &HashMap<usize, i64>,
) -> bool {
    if !plain_arguments(call) {
        return false;
    }
    let Some(new_name) = replacement(&called_name(call)) else {
        return false;
    };

    if new_name == "random_int" {
        if keeps_rand {
            return false;
        }
        // random_int() throws on min > max, unlike rand()
        match call.args.as_deref().map_or(0, <[Node<'_>]>::len) {
            0 => add_full_range(arena, call),
            2 => {
                if !order_literal_bounds(arena, call, bounds) {
                    return false;
                }
            }
            _ => return false,
        }
    }
    funccall::rename(arena, call, new_name);
    true
}

/// Whether the file is named as a test or lies in a tests directory of the project; Pest tests have no class to
/// tell by.
fn is_test_file(path: &Path) -> bool {
    let current_directory = std::env::current_dir().unwrap_or_default();
    let relative = path.strip_prefix(current_directory).unwrap_or(path);
    let is_test_name = relative
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.ends_with("Test.php") || name.ends_with("TestCase.php"));
    is_test_name
        || relative.parent().is_some_and(|directory| {
            directory
                .components()
                .filter_map(|component| component.as_os_str().to_str())
                .any(|name| name.eq_ignore_ascii_case("tests") || name.eq_ignore_ascii_case("test"))
        })
}

/// Whether the file calls `srand()` or `mt_srand()`, whose seeded sequence `rand()` follows and `random_int()`
/// would not.
fn is_seeded(root: &Node<'_>) -> bool {
    let mut seeded = false;
    inspect(root, &mut |node| {
        if let Node::ExprFunctionCall(call) = node {
            let name = called_name(call);
            if name == "srand" || name == "mt_srand" {
                seeded = true;
            }
        }
        !seeded
    });
    seeded
}

/// The lowercased name of a plain global function call, or "" for any other callee.
fn called_name(call: &ExprFunctionCall<'_>) -> String {
    funccall::single_name_part(call.function.as_ref()).map_or_else(String::new, |part| text(part.value).to_lowercase())
}

/// Whether every argument is positional and plain; a first-class callable, a spread or a named argument is left
/// alone.
fn plain_arguments(call: &ExprFunctionCall<'_>) -> bool {
    call.args.iter().flatten().all(|argument| {
        matches!(argument, Node::Argument(argument) if argument.name.is_none() && argument.variadic_tkn.is_none())
    })
}

/// Turns `random_int()` into `random_int(0, mt_getrandmax())`, the range `rand()` drew from.
fn add_full_range<'a>(arena: &'a Arena, call: &mut ExprFunctionCall<'a>) {
    let zero = tokens::token(arena, TokenId::T_LNUMBER, "0");
    let minimum = ScalarLnumber {
        number_tkn: Some(zero),
        value: zero.value,
        ..Default::default()
    }
    .node(arena);
    let maximum = funccall::new(arena, "mt_getrandmax", Vec::new());
    if let Node::ExprFunctionCall(built) = funccall::new(arena, "random_int", vec![minimum, maximum]) {
        call.args = built.args.take();
        call.separator_tkns = built.separator_tkns.take();
    }
}

/// Whether both bounds are integer literals, swapping them when written high-first; the arguments keep the
/// whitespace of the slot they move into. Non-literal bounds may be unordered at runtime, and a comment would not
/// survive the swap, so both report false.
fn order_literal_bounds<'a>(arena: &'a Arena, call: &mut ExprFunctionCall<'a>, bounds: &HashMap<usize, i64>) -> bool {
    let Some([first_node, second_node]) = call.args.as_deref_mut() else {
        return false;
    };
    let has_comment = !comment_text(first_node).is_empty() || !comment_text(second_node).is_empty();
    let (Node::Argument(first), Node::Argument(second)) = (first_node, second_node) else {
        return false;
    };
    let (Some(first_expr), Some(second_expr)) = (first.expr.as_mut(), second.expr.as_mut()) else {
        return false;
    };
    let (Some(minimum), Some(maximum)) = (bound_value(first_expr, bounds), bound_value(second_expr, bounds)) else {
        return false;
    };
    if minimum <= maximum {
        return true;
    }
    if has_comment {
        return false;
    }

    let first_trivia = leading_token(first_expr).and_then(|token| token.free_floating);
    let second_trivia = leading_token(second_expr).and_then(|token| token.free_floating);
    set_leading_trivia(arena, first_expr, second_trivia);
    set_leading_trivia(arena, second_expr, first_trivia);
    std::mem::swap(first_expr, second_expr);
    true
}

fn bound_value(expr: &Node<'_>, bounds: &HashMap<usize, i64>) -> Option<i64> {
    if let Some(value) = bound_address(expr).and_then(|address| bounds.get(&address)) {
        return Some(*value);
    }
    int_literal(expr)
}

/// Reads an integer literal, negative ones included.
fn int_literal(expr: &Node<'_>) -> Option<i64> {
    let (sign, expr) = match expr {
        Node::ExprUnaryMinus(minus) => (-1, minus.expr.as_ref()?),
        _ => (1, expr),
    };
    let Node::ScalarLnumber(number) = expr else {
        return None;
    };
    let value: i64 = text(number.value).parse().ok()?;
    Some(sign * value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{apply_and_print_at, assert_rule};

    fn check(source: &str, expected: &str) {
        assert_rule(&RandomFunction::new(), source, expected);
    }

    #[test]
    fn gives_a_bare_rand_the_full_range() {
        check("<?php $a = rand();", "<?php $a = random_int(0, mt_getrandmax());");
    }

    #[test]
    fn leaves_rand_with_non_literal_bounds_which_may_be_unordered() {
        check(
            r"<?php $a = rand($min, $max); rand($a, \Other\Scope\mt_rand($a));",
            r"<?php $a = rand($min, $max); rand($a, \Other\Scope\mt_rand($a));",
        );
    }

    #[test]
    fn orders_bounds_held_by_a_local_and_a_self_constant() {
        check(
            "<?php class Dice { private const MAX = 10; function run() { $low = 5; rand($low, self::MAX); $high = 20; rand($high, self::MAX); } }",
            "<?php class Dice { private const MAX = 10; function run() { $low = 5; random_int($low, self::MAX); $high = 20; random_int(self::MAX, $high); } }",
        );
    }

    #[test]
    fn leaves_a_constant_read_inside_a_closure_which_may_be_bound_elsewhere() {
        check(
            "<?php class Dice { const MAX = 10; function run() { return function () { return rand(1, self::MAX); }; } }",
            "<?php class Dice { const MAX = 10; function run() { return function () { return rand(1, self::MAX); }; } }",
        );
    }

    #[test]
    fn renames_srand_and_getrandmax() {
        check(
            "<?php srand($seed); a(getrandmax());",
            "<?php mt_srand($seed); a(mt_getrandmax());",
        );
    }

    #[test]
    fn keeps_rand_in_a_file_seeded_by_srand() {
        check(
            "<?php srand(42); $a = rand(1, 6);",
            "<?php mt_srand(42); $a = rand(1, 6);",
        );
    }

    #[test]
    fn keeps_rand_in_a_file_seeded_by_mt_srand() {
        check(
            "<?php function a() { mt_srand(42); } $a = rand(1, 6);",
            "<?php function a() { mt_srand(42); } $a = rand(1, 6);",
        );
    }

    #[test]
    fn keeps_rand_in_tests() {
        let source = "<?php it('counts users', function () { $userCount = rand(1, 10); });";
        for path in [
            "app-modules/report/tests/Tenant/Unit/UserStats.php",
            "src/Core/Test/Users.php",
            "src/UserStatsTest.php",
            "src/UserTestCase.php",
        ] {
            assert_eq!(
                apply_and_print_at(&RandomFunction::new(), source, Path::new(path)),
                source,
                "{path}"
            );
        }
    }

    #[test]
    fn renames_rand_outside_tests() {
        for path in ["src/Dice.php", "src/Contest.php", "src/Testing/Dice.php"] {
            assert_eq!(
                apply_and_print_at(&RandomFunction::new(), "<?php rand(1, 6);", Path::new(path)),
                "<?php random_int(1, 6);",
                "{path}"
            );
        }
        let project = std::env::current_dir().unwrap().join("src/Dice.php");
        assert_eq!(
            apply_and_print_at(&RandomFunction::new(), "<?php rand(1, 6);", &project),
            "<?php random_int(1, 6);"
        );
    }

    #[test]
    fn leaves_rand_with_one_argument() {
        check("<?php rand(5);", "<?php rand(5);");
    }

    #[test]
    fn leaves_high_first_bounds_whose_comment_would_not_survive_the_swap() {
        check("<?php rand(5, /* low */ 1);", "<?php rand(5, /* low */ 1);");
    }

    #[test]
    fn renames_root_qualified_and_any_case_names() {
        check(r"<?php \RAND(1, 2);", r"<?php \random_int(1, 2);");
    }

    #[test]
    fn keeps_a_comment_between_name_and_arguments() {
        check("<?php srand/** bar */($a);", "<?php mt_srand/** bar */($a);");
    }

    #[test]
    fn orders_literal_bounds_written_high_first() {
        check("<?php rand(-2, -3);", "<?php random_int(-3, -2);");
    }

    #[test]
    fn leaves_ordered_literal_bounds_alone() {
        check("<?php rand(1, 6);", "<?php random_int(1, 6);");
    }

    #[test]
    fn renames_nested_calls() {
        check(
            "<?php rand(1, 2) + a(rand(3, 4));",
            "<?php random_int(1, 2) + a(random_int(3, 4));",
        );
    }

    #[test]
    fn leaves_mt_rand_and_namespaced_functions_untouched() {
        check(
            r"<?php mt_rand(3, 4); \Other\rand($a);",
            r"<?php mt_rand(3, 4); \Other\rand($a);",
        );
    }

    #[test]
    fn leaves_a_first_class_callable_untouched() {
        check("<?php $f = rand(...);", "<?php $f = rand(...);");
    }

    #[test]
    fn leaves_a_method_named_rand_untouched() {
        check("<?php $this->rand();", "<?php $this->rand();");
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php $a = rand();";
        assert_rule(&RandomFunction::with_version(Version::new(5, 6)), source, source);
    }
}
