//! Adds an `object` parameter type to an untyped private method parameter
//! when every `$this->method(...)` call in the same class passes an object
//! but at least two distinct classes appear across the calls. Requires
//! PHP 7.2+.

use std::cell::Cell;
use std::rc::Rc;

use php_parser::ast::{Node, StmtClass};
use php_parser::typescope::{self, Scopes};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::methodparam::{self, Call};
use rustor_base::rule::internal::nodeutil::text;

/// Types a private method parameter `object` from differing argument classes.
#[derive(Default)]
pub struct AddPrivateMethodObjectParamType {
    pub php_version: Option<Version>,
    treat_classes_as_final: bool,
}

impl AddPrivateMethodObjectParamType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddPrivateMethodObjectParamType {
            php_version,
            treat_classes_as_final: false,
        }
    }

    /// Treats every non-abstract class as final, like Rector's
    /// treatClassesAsFinal().
    pub fn treat_classes_as_final(&mut self) {
        self.treat_classes_as_final = true;
    }
}

impl Rule for AddPrivateMethodObjectParamType {
    fn name(&self) -> &'static str {
        "add-private-method-object-param-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 2)))
        {
            return false;
        }
        let treats_as_final = |class: &StmtClass<'a>| self.treat_classes_as_final && !is_abstract(class);
        let inferred = Rc::new(Cell::new(false));
        methodparam::type_parameters(context.arena, root, &treats_as_final, &|class| {
            let scopes = typescope::collect(class);
            let inferred = Rc::clone(&inferred);
            Box::new(move |calls, index| {
                let type_name = infer_object(calls, index, &scopes);
                inferred.set(inferred.get() || type_name.is_some());
                type_name
            })
        });
        inferred.get()
    }
}

fn is_abstract(class: &StmtClass<'_>) -> bool {
    class.modifiers.iter().flatten().any(|modifier| {
        matches!(modifier, Node::Identifier(identifier) if text(identifier.value).eq_ignore_ascii_case("abstract"))
    })
}

/// `object` when every call resolves the argument at index to a class and at
/// least two distinct classes appear across the calls. A single class across
/// all calls is the exact-class rule's job.
fn infer_object(calls: &[Call<'_, '_>], index: usize, scopes: &Scopes<'_, '_>) -> Option<String> {
    let mut first_class = String::new();
    let mut varying = false;
    for call in calls {
        let Some(Node::Argument(argument)) = call.args.get(index) else {
            return None;
        };
        let resolved = scopes.resolve_class(argument.expr.as_ref()?, call.position)?;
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

    use super::AddPrivateMethodObjectParamType;
    use rustor_base::rector::{FileContext, Rule};
    use rustor_base::testing::{assert_rule, print};

    fn body(call_body: &str) -> String {
        format!(
            "<?php
class Repository
{{
    public function run()
    {{
{call_body}
    }}

    private function handle($value)
    {{
        return $value;
    }}
}}"
        )
    }

    fn body_typed(call_body: &str, type_prefix: &str) -> String {
        format!(
            "<?php
class Repository
{{
    public function run()
    {{
{call_body}
    }}

    private function handle({type_prefix}$value)
    {{
        return $value;
    }}
}}"
        )
    }

    fn check(source: &str, expected: &str) {
        assert_rule(&AddPrivateMethodObjectParamType::default(), source, expected);
    }

    #[test]
    fn types_object_from_two_differing_classes() {
        let calls = "        $this->handle(new Money(1));\n        $this->handle(new Coupon());";
        check(&body(calls), &body_typed(calls, "object "));
    }

    #[test]
    fn types_object_from_a_traced_variable_and_a_differing_new() {
        let calls =
            "        $money = new Money(1);\n        $this->handle($money);\n        $this->handle(new Coupon());";
        check(&body(calls), &body_typed(calls, "object "));
    }

    #[test]
    fn leaves_a_single_class_to_the_exact_class_rule() {
        let calls = "        $this->handle(new Money(1));\n        $this->handle(new Money(2));";
        check(&body(calls), &body(calls));
    }

    #[test]
    fn leaves_a_lone_new_expression_to_the_exact_class_rule() {
        let calls = "        $this->handle(new Money(1));";
        check(&body(calls), &body(calls));
    }

    #[test]
    fn leaves_untyped_when_an_argument_is_not_an_object() {
        let calls = "        $this->handle(new Money(1));\n        $this->handle(5);";
        check(&body(calls), &body(calls));
    }

    #[test]
    fn skips_below_php_72() {
        let source = body("        $this->handle(new Money(1));\n        $this->handle(new Coupon());");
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
        AddPrivateMethodObjectParamType::new(Some(Version::new(7, 1))).apply(&mut root, &context);
        assert_eq!(print(&root), source);
    }
}
