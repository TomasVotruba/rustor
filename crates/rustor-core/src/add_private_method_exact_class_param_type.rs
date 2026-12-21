//! Adds a class parameter type to an untyped private method parameter when
//! every `$this->method(...)` call passes an object of the same concrete class
//! at that position. On PHP 8.0+, calls passing different classes type the
//! parameter with their union, in call order, when every class is a bare name.

use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;

use php_parser::ast::{Node, StmtClass};
use php_parser::typescope::{self, Scopes};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docclass;
use rustor_base::rule::internal::inferparam::nullable_call_result_check;
use rustor_base::rule::internal::methodparam::{Call, type_parameters};
use rustor_base::rule::internal::nodeutil::text;

/// Types private method parameters with the class every call passes.
#[derive(Default)]
pub struct AddPrivateMethodExactClassParamType {
    php_version: Option<Version>,
    treat_classes_as_final: bool,
}

impl AddPrivateMethodExactClassParamType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddPrivateMethodExactClassParamType {
            php_version,
            treat_classes_as_final: false,
        }
    }

    /// Honours Rector's treatClassesAsFinal(): every class that is not
    /// abstract counts as final.
    pub fn treat_classes_as_final(&mut self) {
        self.treat_classes_as_final = true;
    }

    fn treats_as_final(&self, class: &StmtClass<'_>) -> bool {
        self.treat_classes_as_final
            && !class.modifiers.iter().flatten().any(|modifier| {
                matches!(modifier, Node::Identifier(identifier) if text(identifier.value).eq_ignore_ascii_case("abstract"))
            })
    }
}

impl Rule for AddPrivateMethodExactClassParamType {
    fn name(&self) -> &'static str {
        "add-private-method-exact-class-param-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["private", "protected"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let imports = docclass::collect(root);
        let union_allowed = self
            .php_version
            .is_none_or(|version| !version.less(&Version::new(8, 0)));
        let inferred = Rc::new(Cell::new(false));
        type_parameters(context.arena, root, &|class| self.treats_as_final(class), &|class| {
            let scopes = typescope::collect(class);
            let may_be_null = nullable_call_result_check(class);
            let imports = imports.clone();
            let inferred = Rc::clone(&inferred);
            Box::new(move |calls, index| {
                let type_name = infer_exact_class(calls, index, &scopes, &may_be_null, union_allowed)
                    .map(|type_name| imports.qualify_type(&type_name));
                inferred.set(inferred.get() || type_name.is_some());
                type_name
            })
        });
        inferred.get()
    }
}

/// The class every call resolves the argument at index to, or with
/// union_allowed the union of the distinct bare class names they resolve it to.
fn infer_exact_class(
    calls: &[Call<'_, '_>],
    index: usize,
    scopes: &Scopes<'_, '_>,
    may_be_null: &dyn Fn(&Node<'_>, Option<&php_parser::position::Position>) -> bool,
    union_allowed: bool,
) -> Option<String> {
    let mut class_names: Vec<String> = Vec::new();
    let mut seen = HashSet::new();
    for call in calls {
        let Some(Node::Argument(argument)) = call.args.get(index) else {
            return None;
        };
        let expr = argument.expr.as_ref()?;
        if may_be_null(expr, call.position) {
            return None;
        }
        let resolved = scopes.resolve_class(expr, call.position)?;
        let Some(first) = class_names.first() else {
            seen.insert(resolved.to_lowercase());
            class_names.push(resolved);
            continue;
        };
        if resolved == *first && class_names.len() == 1 {
            continue;
        }
        if !union_allowed || !is_bare_class_name(&resolved) || !is_bare_class_name(first) {
            return None;
        }
        if seen.insert(resolved.to_lowercase()) {
            class_names.push(resolved);
        }
    }
    (!class_names.is_empty()).then(|| class_names.join("|"))
}

/// Whether a class name is a single unqualified segment other than self,
/// static or parent, so it resolves through the file's imports.
fn is_bare_class_name(name: &str) -> bool {
    !["self", "static", "parent"]
        .iter()
        .any(|keyword| name.eq_ignore_ascii_case(keyword))
        && !name.contains('\\')
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&AddPrivateMethodExactClassParamType::default(), source, expected);
    }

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

    #[test]
    fn types_from_a_new_expression_at_the_call_site() {
        check(
            &body(r"        $this->handle(new Money(1));"),
            &body_typed(r"        $this->handle(new Money(1));", r"\Money "),
        );
    }

    #[test]
    fn types_from_a_variable_traced_to_a_new_expression() {
        check(
            &body(
                r"        $money = new Money(1);
        $this->handle($money);",
            ),
            &body_typed(
                r"        $money = new Money(1);
        $this->handle($money);",
                r"\Money ",
            ),
        );
    }

    #[test]
    fn types_when_direct_and_traced_new_agree_on_the_class() {
        check(
            &body(
                r"        $money = new Money(1);
        $this->handle($money);
        $this->handle(new Money(2));",
            ),
            &body_typed(
                r"        $money = new Money(1);
        $this->handle($money);
        $this->handle(new Money(2));",
                r"\Money ",
            ),
        );
    }

    #[test]
    fn types_varying_classes_with_their_union() {
        check(
            &body(
                r"        $this->handle(new Money(1));
        $this->handle(new Coupon());
        $this->handle(new Money(2));",
            ),
            &body_typed(
                r"        $this->handle(new Money(1));
        $this->handle(new Coupon());
        $this->handle(new Money(2));",
                r"\Money|\Coupon ",
            ),
        );
    }

    #[test]
    fn leaves_varying_classes_with_a_qualified_name_untouched() {
        check(
            &body(
                r"        $this->handle(new Money(1));
        $this->handle(new \Shop\Coupon());",
            ),
            &body(
                r"        $this->handle(new Money(1));
        $this->handle(new \Shop\Coupon());",
            ),
        );
    }

    #[test]
    fn leaves_a_scalar_literal_untouched() {
        check(&body(r"        $this->handle(5);"), &body(r"        $this->handle(5);"));
    }

    #[test]
    fn leaves_an_unresolved_variable_untouched() {
        check(
            &body(r"        $this->handle($unknown);"),
            &body(r"        $this->handle($unknown);"),
        );
    }

    #[test]
    fn skips_union_below_php80() {
        let source = body("        $this->handle(new Money(1));\n        $this->handle(new Coupon());");
        assert_rule(
            &AddPrivateMethodExactClassParamType::new(Some(Version::new(7, 4))),
            &source,
            &source,
        );
    }

    #[test]
    fn skips_an_argument_from_a_nullable_method_return() {
        let source = r"<?php
class NordbayernBridge
{
    private function findMostReadSection($main): ?simple_html_dom_node
    {
        return null;
    }

    private function isInsideSection($article, $section): bool
    {
        return $section === null;
    }

    public function handleNewsblock($main)
    {
        $mostRead = $this->findMostReadSection($main);
        return $this->isInsideSection($main, $mostRead);
    }
}";
        check(source, source);
    }
}
