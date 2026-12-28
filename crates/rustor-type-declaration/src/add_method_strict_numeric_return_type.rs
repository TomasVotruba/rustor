//! Adds an `int` or `float` return type to a method whose every return is a
//! number of that type by its syntax: a numeric literal, an int or float cast,
//! `<=>` or `%`, an `int` or `float` parameter the body never rebinds, its
//! increment, or `+`, `-` and `*` over such operands; or any other expression
//! with that native type, as a local holding one or a native function call.
//! Returns all of one kind a sibling rule covers are left to it. Requires PHP 7.0+.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::flow::{Atom, Kind as NativeKind, TypeMap};
use rustor_base::rule::internal::methodreturn;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Literal,
    Cast,
    Parameter,
    Operation,
}

/// Types methods returning numbers fixed by their syntax. A public or
/// protected method is held back when it may be overridden.
#[derive(Default)]
pub struct AddMethodStrictNumericReturnType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
    signatures: Option<Arc<Collector>>,
}

impl AddMethodStrictNumericReturnType {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves the hierarchy against project-wide data, so a parent declared
    /// in another file is read.
    pub fn with_registry(php_version: Option<Version>, class_registry: Option<Arc<Registry>>) -> Self {
        AddMethodStrictNumericReturnType {
            php_version,
            class_registry,
            signatures: None,
        }
    }
    /// Also types what the project's signatures prove a method call returns.
    pub fn with_signatures(mut self, signatures: Arc<Collector>) -> Self {
        self.signatures = Some(signatures);
        self
    }
}

impl Rule for AddMethodStrictNumericReturnType {
    fn name(&self) -> &'static str {
        "add-method-strict-numeric-return-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let parameter_types = methodreturn::method_parameter_types(root);
        let built;
        let class_registry = match &self.class_registry {
            Some(class_registry) => class_registry.as_ref(),
            None => {
                built = methodreturn::file_registry(root);
                &built
            }
        };
        let native_numbers = native_numbers(root, &context.types(root, self.signatures.as_deref()));
        let empty = HashMap::new();
        let mut changed = false;
        methodreturn::type_overridable_methods(context.arena, root, class_registry, &mut |returns, body| {
            if methodreturn::contains_yield(body) {
                return None;
            }
            let resolver = NumberResolver {
                parameter_types: parameter_types.get(&std::ptr::from_ref(body)).unwrap_or(&empty),
                body,
            };
            let mut type_name: Option<&str> = None;
            let mut kinds = HashSet::new();
            for return_node in returns {
                let expr = return_node.expr.as_ref()?;
                let (return_type, kind) = resolver
                    .resolve(expr)
                    .or_else(|| Some((*native_numbers.get(&std::ptr::from_ref(expr).addr())?, Kind::Operation)))?;
                if type_name.is_some_and(|type_name| type_name != return_type) {
                    return None;
                }
                type_name = Some(return_type);
                kinds.insert(kind);
            }
            // returns all of one sibling-covered kind belong to that rule
            if kinds.len() == 1 && !kinds.contains(&Kind::Operation) {
                return None;
            }
            changed |= type_name.is_some();
            type_name.map(str::to_string)
        });
        changed
    }
}

/// The returned expressions, by address, whose native type is `int` or `float`, as PHPStan reads it.
fn native_numbers(root: &Node<'_>, types: &TypeMap) -> HashMap<usize, &'static str> {
    let mut numbers = HashMap::new();
    inspect(root, &mut |node| {
        if let Node::StmtReturn(statement) = node
            && let Some(expr) = &statement.expr
        {
            let is_variable = matches!(expr, Node::ExprVariable(_));
            let type_name = match types.get(expr) {
                Some(known) if known.is(&Atom::Int) => "int",
                Some(known) if known.is(&Atom::Float) => "float",
                _ if is_variable => return true,
                _ => match types.kind(expr) {
                    NativeKind::Int => "int",
                    NativeKind::Float => "float",
                    _ => return true,
                },
            };
            numbers.insert(std::ptr::from_ref(expr).addr(), type_name);
        }
        true
    });
    numbers
}

struct NumberResolver<'r, 'a> {
    parameter_types: &'r HashMap<String, String>,
    body: &'r Node<'a>,
}

impl NumberResolver<'_, '_> {
    /// The number type an expression always yields and its kind.
    fn resolve(&self, expr: &Node<'_>) -> Option<(&'static str, Kind)> {
        match expr {
            Node::ExprBrackets(node) => self.resolve(node.expr.as_ref()?),
            Node::ScalarLnumber(_) => Some(("int", Kind::Literal)),
            Node::ScalarDnumber(_) => Some(("float", Kind::Literal)),
            Node::ExprCastInt(_) => Some(("int", Kind::Cast)),
            Node::ExprCastDouble(_) => Some(("float", Kind::Cast)),
            Node::ExprBinarySpaceship(_) | Node::ExprBinaryMod(_) => Some(("int", Kind::Operation)),
            Node::ExprUnaryMinus(node) => self.resolve_signed(node.expr.as_ref()),
            Node::ExprUnaryPlus(node) => self.resolve_signed(node.expr.as_ref()),
            Node::ExprPreInc(node) => self.resolve_increment(node.var.as_ref()),
            Node::ExprPreDec(node) => self.resolve_increment(node.var.as_ref()),
            Node::ExprPostInc(node) => self.resolve_increment(node.var.as_ref()),
            Node::ExprPostDec(node) => self.resolve_increment(node.var.as_ref()),
            Node::ExprBinaryPlus(node) => self.resolve_arithmetic(node.left.as_ref(), node.right.as_ref()),
            Node::ExprBinaryMinus(node) => self.resolve_arithmetic(node.left.as_ref(), node.right.as_ref()),
            Node::ExprBinaryMul(node) => self.resolve_arithmetic(node.left.as_ref(), node.right.as_ref()),
            Node::ExprVariable(_) => Some((self.parameter_type(expr, methodreturn::is_written)?, Kind::Parameter)),
            _ => None,
        }
    }

    /// A signed literal stays a literal, so `return -1;` stays with the
    /// literal rule.
    fn resolve_signed(&self, operand: Option<&Node<'_>>) -> Option<(&'static str, Kind)> {
        let (type_name, kind) = self.resolve(operand?)?;
        Some((type_name, if kind == Kind::Literal { kind } else { Kind::Operation }))
    }

    /// `++$number` on a numeric parameter nothing but increments rebinds.
    fn resolve_increment(&self, target: Option<&Node<'_>>) -> Option<(&'static str, Kind)> {
        let target = target?;
        if !matches!(target, Node::ExprVariable(_)) {
            return None;
        }
        let type_name = self.parameter_type(target, methodreturn::is_written_besides_increment)?;
        Some((type_name, Kind::Operation))
    }

    fn resolve_arithmetic(&self, left: Option<&Node<'_>>, right: Option<&Node<'_>>) -> Option<(&'static str, Kind)> {
        let (left_type, _) = self.resolve(left?)?;
        let (right_type, _) = self.resolve(right?)?;
        if left_type == "float" || right_type == "float" {
            return Some(("float", Kind::Operation));
        }
        Some(("int", Kind::Operation))
    }

    fn parameter_type(&self, variable: &Node<'_>, is_written: fn(&Node<'_>, &str) -> bool) -> Option<&'static str> {
        let Node::ExprVariable(variable) = variable else {
            return None;
        };
        let name = identifier_name(variable.name.as_ref())?;
        let type_name = match self.parameter_types.get(name).map(String::as_str) {
            Some("int") => "int",
            Some("float") => "float",
            _ => return None,
        };
        (!is_written(self.body, name)).then_some(type_name)
    }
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
    fn types_int_from_an_increment_of_an_int_parameter() {
        assert_rule(
            &AddMethodStrictNumericReturnType::new(),
            &method("public ", "int $value", "", "return ++$value;"),
            &method("public ", "int $value", ": int", "return ++$value;"),
        );
    }

    #[test]
    fn types_int_from_a_local_a_passed_closure_increments_by_reference() {
        let body = "$total = 0;\n        $this->items->each(function ($item) use (&$total) {\n            $total++;\n        });\n        return $total;";
        assert_rule(
            &AddMethodStrictNumericReturnType::new(),
            &method("public ", "", "", body),
            &method("public ", "", ": int", body),
        );
    }

    #[test]
    fn skips_a_local_a_closure_held_in_a_variable_takes_by_reference() {
        let body = "$total = 0;\n        $count = function () use (&$total) {\n            $total = 'many';\n        };\n        $total = 1;\n        $count();\n        return $total;";
        assert_rule(
            &AddMethodStrictNumericReturnType::new(),
            &method("public ", "", "", body),
            &method("public ", "", "", body),
        );
    }

    #[test]
    fn types_int_when_a_literal_mixes_with_a_local_every_branch_assigns_an_int() {
        let body = "foreach ($this->elements as $element) {\n            $id = (int) $element->value;\n            if ($id > 10) { return $id; }\n        }\n        return 0;";
        assert_rule(
            &AddMethodStrictNumericReturnType::new(),
            &method("private ", "", "", body),
            &method("private ", "", ": int", body),
        );
    }

    #[test]
    fn types_int_from_a_native_function_call() {
        assert_rule(
            &AddMethodStrictNumericReturnType::new(),
            &method("private ", "$text", "", "return strlen(trim($text));"),
            &method("private ", "$text", ": int", "return strlen(trim($text));"),
        );
    }

    #[test]
    fn types_int_from_the_spaceship_operator() {
        assert_rule(
            &AddMethodStrictNumericReturnType::new(),
            &method("public ", "$first, $second", "", "return $first <=> $second;"),
            &method("public ", "$first, $second", ": int", "return $first <=> $second;"),
        );
    }

    #[test]
    fn types_int_when_a_literal_mixes_with_a_modulo() {
        assert_rule(
            &AddMethodStrictNumericReturnType::new(),
            &method(
                "private ",
                "$value",
                "",
                "if (!$value) { return 0; }\n        return $value % 7;",
            ),
            &method(
                "private ",
                "$value",
                ": int",
                "if (!$value) { return 0; }\n        return $value % 7;",
            ),
        );
    }

    #[test]
    fn types_float_when_arithmetic_mixes_an_int_and_a_float_parameter() {
        assert_rule(
            &AddMethodStrictNumericReturnType::new(),
            &method("public ", "int $first, float $second", "", "return $first * $second;"),
            &method(
                "public ",
                "int $first, float $second",
                ": float",
                "return $first * $second;",
            ),
        );
    }

    #[test]
    fn types_int_when_a_literal_mixes_with_an_int_parameter() {
        assert_rule(
            &AddMethodStrictNumericReturnType::new(),
            &method(
                "public ",
                "int $value",
                "",
                "if ($value > 10) { return 10; }\n        return $value;",
            ),
            &method(
                "public ",
                "int $value",
                ": int",
                "if ($value > 10) { return 10; }\n        return $value;",
            ),
        );
    }

    #[test]
    fn leaves_only_literals_to_the_literal_rule() {
        assert_rule(
            &AddMethodStrictNumericReturnType::new(),
            &method(
                "public ",
                "$value",
                "",
                "if ($value) { return 1; }\n        return -400;",
            ),
            &method(
                "public ",
                "$value",
                "",
                "if ($value) { return 1; }\n        return -400;",
            ),
        );
    }

    #[test]
    fn leaves_only_parameters_to_the_parameter_rule() {
        assert_rule(
            &AddMethodStrictNumericReturnType::new(),
            &method("private ", "int $value", "", "return $value;"),
            &method("private ", "int $value", "", "return $value;"),
        );
    }

    #[test]
    fn leaves_an_int_mixed_with_a_float_untouched() {
        assert_rule(
            &AddMethodStrictNumericReturnType::new(),
            &method(
                "public ",
                "int $value",
                "",
                "if ($value) { return 1.5; }\n        return $value + 1;",
            ),
            &method(
                "public ",
                "int $value",
                "",
                "if ($value) { return 1.5; }\n        return $value + 1;",
            ),
        );
    }

    #[test]
    fn leaves_an_untyped_operand_untouched() {
        assert_rule(
            &AddMethodStrictNumericReturnType::new(),
            &method("public ", "$value", "", "return $value + 1;"),
            &method("public ", "$value", "", "return $value + 1;"),
        );
    }

    #[test]
    fn types_a_nullable_parameter_by_null_counting_as_zero() {
        assert_rule(
            &AddMethodStrictNumericReturnType::new(),
            &method("public ", "?int $value", "", "return $value + 1;"),
            &method("public ", "?int $value", ": int", "return $value + 1;"),
        );
    }

    #[test]
    fn leaves_a_reassigned_parameter_untouched() {
        assert_rule(
            &AddMethodStrictNumericReturnType::new(),
            &method("public ", "int $value", "", "$value = 'x';\n        return $value + 1;"),
            &method("public ", "int $value", "", "$value = 'x';\n        return $value + 1;"),
        );
    }

    #[test]
    fn leaves_division_which_may_yield_a_float_untouched() {
        assert_rule(
            &AddMethodStrictNumericReturnType::new(),
            &method("public ", "int $value", "", "return $value / 2;"),
            &method("public ", "int $value", "", "return $value / 2;"),
        );
    }

    #[test]
    fn leaves_a_path_that_falls_through_untouched() {
        assert_rule(
            &AddMethodStrictNumericReturnType::new(),
            &method("public ", "int $value", "", "if ($value) { return $value + 1; }"),
            &method("public ", "int $value", "", "if ($value) { return $value + 1; }"),
        );
    }

    #[test]
    fn types_a_public_method_a_subclass_overrides() {
        assert_rule(
            &AddMethodStrictNumericReturnType::new(),
            r#"<?php
class Repository
{
    public function handle(int $value)
    {
        return $value + 1;
    }
}
class SpecialRepository extends Repository
{
    public function handle(int $value)
    {
        return 'x';
    }
}"#,
            r#"<?php
class Repository
{
    public function handle(int $value): int
    {
        return $value + 1;
    }
}
class SpecialRepository extends Repository
{
    public function handle(int $value)
    {
        return 'x';
    }
}"#,
        );
    }

    #[test]
    fn skips_below_php70() {
        let source = method("public ", "$first, $second", "", "return $first <=> $second;");
        assert_rule(
            &AddMethodStrictNumericReturnType::with_registry(Some(Version::new(5, 6)), None),
            &source,
            &source,
        );
    }

    #[test]
    fn types_a_number_proven_along_the_paths() {
        let cases = [
            ("return match ($value) { 1 => 10, default => strlen($value) };", ": int"),
            ("if ($value) { $total = 1.5; }\n        return $total;", ": float"),
            ("if (! is_int($value)) { return 0; }\n        return $value;", ": int"),
            (
                "$total = 1.5;\n        if ($value) { $total = 2; }\n        return $total;",
                "",
            ),
        ];
        for (body, return_type) in cases {
            assert_rule(
                &AddMethodStrictNumericReturnType::new(),
                &method("private ", "$value", "", body),
                &method("private ", "$value", return_type, body),
            );
        }
    }
}
