//! Adds an `object` return type to a private method when every path returns
//! an object but not always of the same class. Requires PHP 7.2+.

use php_parser::ast::{Node, StmtReturn};
use php_parser::typescope::{self, Scopes};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::methodreturn;

/// Types a private method `object` from differing returned classes.
#[derive(Default)]
pub struct AddPrivateMethodObjectReturnType {
    pub php_version: Option<Version>,
}

impl AddPrivateMethodObjectReturnType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddPrivateMethodObjectReturnType { php_version }
    }
}

impl Rule for AddPrivateMethodObjectReturnType {
    fn name(&self) -> &'static str {
        "add-private-method-object-return-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 2)))
        {
            return false;
        }
        let types = {
            let scopes = typescope::collect(root);
            methodreturn::private_method_types(root, &mut |returns, _| resolve_object_return(returns, &scopes))
        };
        if types.is_empty() {
            return false;
        }
        methodreturn::add_types(context.arena, root, &types);
        true
    }
}

/// `object` when every return resolves to a class and at least two distinct
/// classes appear. A single class across all returns is the exact-class
/// rule's job.
fn resolve_object_return(returns: &[&StmtReturn<'_>], scopes: &Scopes<'_, '_>) -> Option<String> {
    let mut first_class = String::new();
    let mut varying = false;
    for return_node in returns {
        let resolved = scopes.resolve_class(return_node.expr.as_ref()?, return_node.position.as_ref())?;
        if first_class.is_empty() {
            first_class = resolved;
        } else if first_class != resolved {
            varying = true;
        }
    }
    (!first_class.is_empty() && varying).then(|| "object".to_string())
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::{Config, parse};

    use super::AddPrivateMethodObjectReturnType;
    use rustor_base::rector::{FileContext, Rule};
    use rustor_base::testing::{assert_rule, print};

    fn returns(body: &str) -> String {
        format!("<?php\nclass Repository\n{{\n    private function handle($x)\n    {{\n        {body}\n    }}\n}}")
    }

    fn returns_typed(body: &str, return_type: &str) -> String {
        format!(
            "<?php\nclass Repository\n{{\n    private function handle($x){return_type}\n    {{\n        {body}\n    }}\n}}"
        )
    }

    fn check(source: &str, expected: &str) {
        assert_rule(&AddPrivateMethodObjectReturnType::default(), source, expected);
    }

    #[test]
    fn types_object_from_two_differing_classes() {
        let body = "if ($x) { return new Money(1); }\n        return new Coupon();";
        check(&returns(body), &returns_typed(body, ": object"));
    }

    #[test]
    fn types_object_from_a_traced_variable_and_a_differing_new() {
        let body = "$money = new Money(1);\n        if ($x) { return $money; }\n        return new Coupon();";
        check(&returns(body), &returns_typed(body, ": object"));
    }

    #[test]
    fn leaves_a_single_class_to_the_exact_class_rule() {
        let body = "if ($x) { return new Money(1); }\n        return new Money(2);";
        check(&returns(body), &returns(body));
    }

    #[test]
    fn leaves_untyped_when_a_return_is_not_an_object() {
        let body = "if ($x) { return new Money(1); }\n        return 5;";
        check(&returns(body), &returns(body));
    }

    #[test]
    fn leaves_untyped_when_a_path_falls_through() {
        let body = "if ($x) { return new Money(1); }\n        if ($y) { return new Coupon(); }";
        check(&returns(body), &returns(body));
    }

    #[test]
    fn skips_below_php_72() {
        let source = returns("if ($x) { return new Money(1); }\n        return new Coupon();");
        let arena = Arena::new();
        let result = parse(
            &arena,
            source.as_bytes(),
            Config {
                version: Some(Version::new(7, 1)),
            },
        )
        .expect("supported version");
        let mut root = result.root.expect("root node");
        let context = FileContext::new(&arena, &mut root);
        AddPrivateMethodObjectReturnType::new(Some(Version::new(7, 1))).apply(&mut root, &context);
        assert_eq!(print(&root), source);
    }
}
