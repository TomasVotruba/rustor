//! Native type coverage of param, return, property and constant positions, read-only.

use std::ops::AddAssign;

use php_parser::ast::{Node, StmtClassMethod};
use php_parser::visitor::walk::walk;

use crate::rule::internal::nodeutil::{identifier_name, is_return_type_forbidden};
use crate::rule::internal::privatize::has_modifier;

/// Typed slots against all slots of one position.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Tally {
    pub typed: usize,
    pub total: usize,
}

impl Tally {
    fn count(&mut self, typed: bool, amount: usize) {
        self.total += amount;
        if typed {
            self.typed += amount;
        }
    }

    /// Typed share in percent, 100 for an empty position: nothing is left to type.
    pub fn percent(&self) -> f64 {
        if self.total == 0 {
            return 100.0;
        }
        self.typed as f64 / self.total as f64 * 100.0
    }
}

impl AddAssign for Tally {
    fn add_assign(&mut self, other: Self) {
        self.typed += other.typed;
        self.total += other.total;
    }
}

/// One position split by visibility. Functions, closures and arrow functions have none,
/// so they count in `all` only.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Position {
    pub all: Tally,
    pub api: Tally,
    pub private: Tally,
}

impl Position {
    fn count(&mut self, typed: bool, amount: usize, private: Option<bool>) {
        self.all.count(typed, amount);
        match private {
            Some(true) => self.private.count(typed, amount),
            Some(false) => self.api.count(typed, amount),
            None => {}
        }
    }
}

impl AddAssign for Position {
    fn add_assign(&mut self, other: Self) {
        self.all += other.all;
        self.api += other.api;
        self.private += other.private;
    }
}

/// Coverage of one file or a whole project. `construct_param` is the `__construct` slice of `param`,
/// `closure_param` and `closure_return` the closure and arrow function slices of `param` and `return`.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Counts {
    pub param: Position,
    pub construct_param: Tally,
    pub closure_param: Tally,
    pub r#return: Position,
    pub closure_return: Tally,
    pub property: Position,
    pub constant: Position,
}

impl AddAssign for Counts {
    fn add_assign(&mut self, other: Self) {
        self.param += other.param;
        self.construct_param += other.construct_param;
        self.closure_param += other.closure_param;
        self.r#return += other.r#return;
        self.closure_return += other.closure_return;
        self.property += other.property;
        self.constant += other.constant;
    }
}

/// Counts the typed and untyped positions of one parsed file.
pub fn measure(root: &Node<'_>) -> Counts {
    let mut counts = Counts::default();
    walk(root, &mut |node| match node {
        Node::StmtClassMethod(method) => count_method(&mut counts, method),
        Node::StmtFunction(function) => {
            count_params(&mut counts, function.params.as_deref(), None);
            counts.r#return.count(function.return_type.is_some(), 1, None);
        }
        Node::ExprClosure(closure) => {
            count_closure(&mut counts, closure.params.as_deref(), closure.return_type.is_some())
        }
        Node::ExprArrowFunction(arrow) => {
            count_closure(&mut counts, arrow.params.as_deref(), arrow.return_type.is_some())
        }
        // one type is shared by every name of `private int $a, $b;`
        Node::StmtPropertyList(list) => counts.property.count(
            list.r#type.is_some(),
            declared(list.props.as_deref()),
            Some(has_modifier(list.modifiers.as_deref(), "private")),
        ),
        Node::StmtClassConstList(list) => counts.constant.count(
            list.r#type.is_some(),
            declared(list.consts.as_deref()),
            Some(has_modifier(list.modifiers.as_deref(), "private")),
        ),
        _ => {}
    });
    counts
}

/// Params bucket by the method visibility; the constructor, destructor and `__clone`
/// cannot declare a return type, so they stay out of the return tally.
fn count_method(counts: &mut Counts, method: &StmtClassMethod<'_>) {
    let private = has_modifier(method.modifiers.as_deref(), "private");
    let constructor =
        identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("__construct"));
    let params = count_params(counts, method.params.as_deref(), Some(private));
    if constructor {
        counts.construct_param += params;
    }
    if !is_return_type_forbidden(method) {
        counts.r#return.count(method.return_type.is_some(), 1, Some(private));
    }
}

fn count_closure(counts: &mut Counts, params: Option<&[Node<'_>]>, return_typed: bool) {
    let params = count_params(counts, params, None);
    counts.closure_param += params;
    counts.r#return.count(return_typed, 1, None);
    counts.closure_return.count(return_typed, 1);
}

/// Counts the params into `param` and returns their tally for the slice they belong to.
fn count_params(counts: &mut Counts, params: Option<&[Node<'_>]>, private: Option<bool>) -> Tally {
    let mut tally = Tally::default();
    for param in params.unwrap_or_default() {
        let Node::Parameter(parameter) = param else {
            continue;
        };
        let typed = parameter.r#type.is_some();
        counts.param.count(typed, 1, private);
        tally.count(typed, 1);
    }
    tally
}

fn declared(names: Option<&[Node<'_>]>) -> usize {
    names.map_or(0, <[Node<'_>]>::len).max(1)
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::{Config, parse};

    use super::*;

    fn measure_source(source: &str) -> Counts {
        let arena = Arena::new();
        let config = Config {
            version: Some(Version::new(8, 3)),
        };
        let result = parse(&arena, source.as_bytes(), config).expect("parse");
        assert!(result.errors.is_empty(), "parse errors: {:?}", result.errors);
        measure(&result.root.expect("root"))
    }

    fn tally(typed: usize, total: usize) -> Tally {
        Tally { typed, total }
    }

    #[test]
    fn public_method_lands_in_api() {
        let counts = measure_source("<?php\nclass Sample\n{\n    public function run(int $a, $b) {}\n}");
        assert_eq!(counts.param.all, tally(1, 2));
        assert_eq!(counts.param.api, tally(1, 2));
        assert_eq!(counts.param.private, tally(0, 0));
        assert_eq!(counts.r#return.api, tally(0, 1));
    }

    #[test]
    fn private_method_lands_in_private() {
        let counts =
            measure_source("<?php\nclass Sample\n{\n    private function run(int $a, $b): string { return 'x'; }\n}");
        assert_eq!(counts.param.private, tally(1, 2));
        assert_eq!(counts.r#return.private, tally(1, 1));
        assert_eq!(counts.param.api, tally(0, 0));
    }

    #[test]
    fn protected_method_lands_in_api() {
        let counts = measure_source("<?php\nclass Sample\n{\n    protected function run(int $a) {}\n}");
        assert_eq!(counts.param.api, tally(1, 1));
        assert_eq!(counts.r#return.api, tally(0, 1));
    }

    #[test]
    fn promoted_parameter_is_a_param_not_a_property() {
        let counts = measure_source(
            "<?php\nclass Sample\n{\n    public function __construct(private LoggerInterface $logger, private $service) {}\n}",
        );
        assert_eq!(counts.param.api, tally(1, 2));
        assert_eq!(counts.construct_param, tally(1, 2));
        assert_eq!(counts.property.all, tally(0, 0));
        assert_eq!(counts.r#return.all, tally(0, 0));
    }

    #[test]
    fn magic_methods_skip_return() {
        let counts = measure_source(
            "<?php\nclass Sample\n{\n    public function __construct() {}\n    public function __destruct() {}\n    public function greet(): string { return 'hi'; }\n    public function total() { return 1; }\n}",
        );
        assert_eq!(counts.r#return.all, tally(1, 2));
        assert_eq!(counts.r#return.api, tally(1, 2));
    }

    #[test]
    fn one_type_spans_every_property_name() {
        let counts = measure_source("<?php\nclass Sample\n{\n    private int $a, $b, $c;\n    private $d, $e;\n}");
        assert_eq!(counts.property.all, tally(3, 5));
        assert_eq!(counts.property.private, tally(3, 5));
    }

    #[test]
    fn constants_without_visibility_land_in_api() {
        let counts = measure_source("<?php\nclass Sample\n{\n    const int BAR = 2;\n    const FOO = 1;\n}");
        assert_eq!(counts.constant.all, tally(1, 2));
        assert_eq!(counts.constant.api, tally(1, 2));
    }

    #[test]
    fn functions_and_closures_have_no_visibility() {
        let counts = measure_source(
            "<?php\nfunction handle(string $name, $flag): void {}\n$a = function ($x): int { return 1; };\n$b = fn (int $y) => $y;",
        );
        assert_eq!(counts.param.all, tally(2, 4));
        assert_eq!(counts.r#return.all, tally(2, 3));
        assert_eq!(counts.param.api, tally(0, 0));
        assert_eq!(counts.param.private, tally(0, 0));
    }

    #[test]
    fn closures_and_arrow_functions_count_on_their_own() {
        let counts = measure_source(
            "<?php\nfunction handle(string $name, $flag): void {}\n$a = function ($x, int $z): int { return 1; };\n$b = fn (int $y) => $y;\n$c = static fn ($w): bool => true;",
        );
        assert_eq!(counts.closure_param, tally(2, 4));
        assert_eq!(counts.closure_return, tally(2, 3));
        assert_eq!(counts.param.all, tally(3, 6));
        assert_eq!(counts.r#return.all, tally(3, 4));
    }

    #[test]
    fn empty_position_is_fully_covered() {
        assert_eq!(tally(0, 0).percent(), 100.0);
        assert_eq!(tally(1, 2).percent(), 50.0);
        assert_eq!(tally(3, 4).percent(), 75.0);
    }
}
