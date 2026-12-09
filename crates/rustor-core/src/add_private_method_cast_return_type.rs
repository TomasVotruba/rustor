//! Adds a scalar return type to a private method when every return is a cast
//! of the same kind: a cast forces its result's type, whatever the operand.
//! Requires PHP 7.0+.

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::methodreturn::{every_return, type_methods};

/// Types private methods returning casts.
#[derive(Default)]
pub struct AddPrivateMethodCastReturnType {
    php_version: Option<Version>,
}

impl AddPrivateMethodCastReturnType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddPrivateMethodCastReturnType { php_version }
    }
}

impl Rule for AddPrivateMethodCastReturnType {
    fn name(&self) -> &'static str {
        "add-private-method-cast-return-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let object_type_allowed = self
            .php_version
            .is_none_or(|version| !version.less(&Version::new(7, 2)));
        let mut classify = every_return(|expr| classify_cast_return(expr?, object_type_allowed));
        let mut resolved = false;
        type_methods(context.arena, root, &mut |returns, body| {
            let type_name = classify(returns, body);
            resolved |= type_name.is_some();
            type_name
        });
        resolved
    }
}

/// The type a cast guarantees. `(object)` needs the PHP 7.2 `object` type, and
/// `(unset)` yields null, which no type describes.
pub(crate) fn classify_cast_return(expr: &Node<'_>, object_type_allowed: bool) -> Option<&'static str> {
    match expr {
        Node::ExprCastArray(_) => Some("array"),
        Node::ExprCastBool(_) => Some("bool"),
        Node::ExprCastInt(_) => Some("int"),
        Node::ExprCastDouble(_) => Some("float"),
        Node::ExprCastString(_) => Some("string"),
        Node::ExprCastObject(_) if object_type_allowed => Some("object"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn returns(body: &str) -> String {
        format!("<?php\nclass Repository\n{{\n    private function handle($x)\n    {{\n        {body}\n    }}\n}}")
    }

    fn returns_typed(body: &str, return_type: &str) -> String {
        format!(
            "<?php\nclass Repository\n{{\n    private function handle($x){return_type}\n    {{\n        {body}\n    }}\n}}"
        )
    }

    fn assert_typed(body: &str, return_type: &str) {
        assert_rule(
            &AddPrivateMethodCastReturnType::default(),
            &returns(body),
            &returns_typed(body, return_type),
        );
    }

    fn assert_untouched(body: &str) {
        assert_rule(
            &AddPrivateMethodCastReturnType::default(),
            &returns(body),
            &returns(body),
        );
    }

    #[test]
    fn types_array_from_an_array_cast() {
        assert_typed("return (array) $this;", ": array");
    }

    #[test]
    fn types_string_from_a_string_cast() {
        assert_typed("return (string) $x;", ": string");
    }

    #[test]
    fn types_int_from_an_int_cast() {
        assert_typed("return (int) $x;", ": int");
    }

    #[test]
    fn types_float_from_a_double_cast() {
        assert_typed("return (float) $x;", ": float");
    }

    #[test]
    fn types_bool_from_a_bool_cast() {
        assert_typed("return (bool) $x;", ": bool");
    }

    #[test]
    fn types_object_from_an_object_cast_which_passes_an_object_operand_through() {
        assert_typed("return (object) $x;", ": object");
    }

    #[test]
    fn types_array_when_every_return_is_an_array_cast() {
        assert_typed("if ($x) { return (array) $a; }\n        return (array) $b;", ": array");
    }

    #[test]
    fn leaves_untyped_when_casts_disagree() {
        assert_untouched("if ($x) { return (array) $a; }\n        return (string) $b;");
    }

    #[test]
    fn leaves_a_non_cast_return_untouched() {
        assert_untouched("return $x;");
    }

    #[test]
    fn leaves_untyped_when_a_path_falls_through() {
        assert_untouched("if ($x) { return (array) $a; }");
    }

    #[test]
    fn skips_object_cast_below_php72() {
        let source = returns("return (object) $x;");
        assert_rule(
            &AddPrivateMethodCastReturnType::new(Some(Version::new(7, 1))),
            &source,
            &source,
        );
    }

    #[test]
    fn skips_below_php70() {
        let source = returns("return (array) $this;");
        assert_rule(
            &AddPrivateMethodCastReturnType::new(Some(Version::new(5, 6))),
            &source,
            &source,
        );
    }
}
