//! Replaces the Twig_Function_Method and Twig_Filter_Method of a Twig extension with Twig_SimpleFunction and
//! Twig_SimpleFilter, as Twig 1.34 deprecates them.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, ExprArrayItem, Node, StmtClassMethod, StmtReturn};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::positional_arguments;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token};
use rustor_base::rule::internal::phpstring::{decode, encode};
use rustor_base::rule::internal::snippet::parse_expression;
use rustor_base::rule::internal::symfony::{append_to_list, each_class, each_class_mut, set_leading, space};

/// The simple class replacing an old Twig class, by lowercased name.
fn new_class(old_class: &str) -> Option<&'static str> {
    match old_class.to_ascii_lowercase().as_str() {
        "twig_function_method" => Some("Twig_SimpleFunction"),
        "twig_filter_method" => Some("Twig_SimpleFilter"),
        _ => None,
    }
}

/// Turns `'name' => new \Twig_Function_Method($this, 'method')` returned by getFunctions() or getFilters() of a
/// Twig_Extension into `new \Twig_SimpleFunction('name', [$this, 'method'])`; a callable already passed as an array
/// keeps its place, and any options after the callable stay.
///
/// Unlike Rector, an old object built with a single non-array argument is left alone.
#[derive(Default)]
pub struct TwigSimpleFunctionAndFilter {
    class_registry: Option<Arc<Registry>>,
}

impl TwigSimpleFunctionAndFilter {
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        TwigSimpleFunctionAndFilter {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for TwigSimpleFunctionAndFilter {
    fn name(&self) -> &'static str {
        "twig-simple-function-and-filter"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut extensions: HashSet<String> = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = context.object_types(tree, self.class_registry.as_deref());
            each_class(tree, &mut |_, class_name| {
                if resolver.is_subtype(class_name, "Twig_Extension") {
                    extensions.insert(class_name.to_string());
                }
            });
        }
        if extensions.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        each_class_mut(root, &mut |class, class_name| {
            if !extensions.contains(class_name) {
                return;
            }
            for statement in class.stmts.as_deref_mut().unwrap_or_default() {
                let Node::StmtClassMethod(method) = statement else {
                    continue;
                };
                let name = identifier_name(method.name.as_ref()).unwrap_or_default();
                if !name.eq_ignore_ascii_case("getFunctions") && !name.eq_ignore_ascii_case("getFilters") {
                    continue;
                }
                if let Some(returned) = first_return(method)
                    && let Some(expr) = returned.expr.as_mut()
                {
                    changed |= refactor_return(arena, expr);
                }
            }
        });
        changed
    }
}

/// The first top-level return of the method that returns a value.
fn first_return<'t, 'a>(method: &'t mut StmtClassMethod<'a>) -> Option<&'t mut StmtReturn<'a>> {
    let Some(Node::StmtStmtList(body)) = method.stmt.as_mut() else {
        return None;
    };
    body.stmts
        .as_deref_mut()?
        .iter_mut()
        .find_map(|statement| match statement {
            Node::StmtReturn(returned) if returned.expr.is_some() => Some(&mut **returned),
            _ => None,
        })
}

fn refactor_return<'a>(arena: &'a Arena, expr: &mut Node<'a>) -> bool {
    let mut changed = false;
    inspect_mut(expr, &mut |node| {
        if let Node::ExprArrayItem(item) = node {
            changed |= refactor_item(arena, item);
        }
        true
    });
    changed
}

fn refactor_item<'a>(arena: &'a Arena, item: &mut ExprArrayItem<'a>) -> bool {
    let Some(Node::ExprNew(new_expr)) = item.val.as_mut() else {
        return false;
    };
    let Some(class) = new_expr
        .class
        .as_ref()
        .and_then(resolved_name)
        .and_then(|name| new_class(name.strip_prefix('\\').unwrap_or(name)))
    else {
        return false;
    };
    let Some(Node::ScalarString(key)) = item.key.as_ref() else {
        return false;
    };
    let Some((name, _)) = decode(key.value.unwrap_or_default()) else {
        return false;
    };
    let arguments = new_expr.args.as_deref().unwrap_or_default();
    if positional_arguments(arguments).is_none() || arguments.is_empty() {
        return false;
    }
    let first_is_array = matches!(arguments.first(), Some(Node::Argument(argument)) if matches!(argument.expr, Some(Node::ExprArray(_))));
    if !first_is_array && arguments.len() < 2 {
        return false;
    }
    let quoted = String::from_utf8_lossy(&encode(&name, b'\'')).into_owned();
    let Some(mut replacement) = simple_object(arena, class, &quoted, first_is_array) else {
        return false;
    };
    let Some(old_arguments) = new_expr.args.take() else {
        return false;
    };
    fill(arena, &mut replacement, old_arguments, first_is_array);
    if let Some(leading) = item.key.as_ref().and_then(leading_token) {
        set_leading(arena, &mut replacement, leading.free_floating);
    }
    item.key = None;
    item.double_arrow_tkn = None;
    item.val = Some(replacement);
    true
}

/// Builds `new \Twig_SimpleFunction('name')`, with a `[null, null]` callable to fill when the old callable is no
/// array.
fn simple_object<'a>(arena: &'a Arena, class: &str, quoted: &str, first_is_array: bool) -> Option<Node<'a>> {
    let code = if first_is_array {
        format!("new \\{class}({quoted})")
    } else {
        format!("new \\{class}({quoted}, [null, null])")
    };
    parse_expression(arena, &code).filter(|built| matches!(built, Node::ExprNew(_)))
}

/// Moves the old constructor arguments into the new object.
fn fill<'a>(
    arena: &'a Arena,
    replacement: &mut Node<'a>,
    old_arguments: php_parser::ast::Vec<'a, Node<'a>>,
    first_is_array: bool,
) {
    let Node::ExprNew(new_expr) = replacement else {
        return;
    };
    if first_is_array {
        for argument in old_arguments {
            append_to_list(arena, &mut new_expr.args, &mut new_expr.separator_tkns, argument);
        }
        return;
    }
    let mut options = Vec::new();
    {
        let Some(Node::Argument(callable)) = new_expr.args.as_mut().and_then(|arguments| arguments.get_mut(1)) else {
            return;
        };
        let Some(Node::ExprArray(callable)) = callable.expr.as_mut() else {
            return;
        };
        let Some(items) = callable.items.as_mut() else {
            return;
        };
        for (index, argument) in old_arguments.into_iter().enumerate() {
            if index >= 2 {
                options.push(argument);
                continue;
            }
            let Node::Argument(argument) = argument else {
                continue;
            };
            let Some(mut value) = argument.expr.take() else {
                continue;
            };
            let trivia = if index == 0 { None } else { space(arena) };
            set_leading(arena, &mut value, trivia);
            if let Some(Node::ExprArrayItem(item)) = items.get_mut(index) {
                item.val = Some(value);
            }
        }
    }
    for option in options {
        append_to_list(arena, &mut new_expr.args, &mut new_expr.separator_tkns, option);
    }
}

#[cfg(test)]
mod tests {
    use super::TwigSimpleFunctionAndFilter;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&TwigSimpleFunctionAndFilter::default(), source, expected);
    }

    #[test]
    fn turns_a_function_method_into_a_simple_function() {
        check(
            r#"<?php
final class SomeExtension extends \Twig_Extension
{
    public function getFunctions()
    {
        return [
            'is_mobile' => new \Twig_Function_Method($this, 'isMobile'),
        ];
    }
}"#,
            r#"<?php
final class SomeExtension extends \Twig_Extension
{
    public function getFunctions()
    {
        return [
            new \Twig_SimpleFunction('is_mobile', [$this, 'isMobile']),
        ];
    }
}"#,
        );
    }

    #[test]
    fn turns_a_filter_method_into_a_simple_filter() {
        check(
            r#"<?php
use Twig_Extension;
use Twig_Filter_Method;
final class SomeExtension2 extends Twig_Extension
{
    public function getFilters()
    {
        return [
            'is_mobile' => new Twig_Filter_Method($this, 'isMobile'),
        ];
    }
}"#,
            r#"<?php
use Twig_Extension;
use Twig_Filter_Method;
final class SomeExtension2 extends Twig_Extension
{
    public function getFilters()
    {
        return [
            new \Twig_SimpleFilter('is_mobile', [$this, 'isMobile']),
        ];
    }
}"#,
        );
    }

    #[test]
    fn keeps_an_array_callable_and_the_options() {
        check(
            r#"<?php
use Twig_Extension;
use Twig_Filter_Method;
final class SomeExtension3 extends Twig_Extension
{
    public function getFilters()
    {
        return [
            'sphinx_highlight' => new Twig_Filter_Method([$this, 'sphinx_highlight'], ['is_safe' => ['html']]),
        ];
    }
}"#,
            r#"<?php
use Twig_Extension;
use Twig_Filter_Method;
final class SomeExtension3 extends Twig_Extension
{
    public function getFilters()
    {
        return [
            new \Twig_SimpleFilter('sphinx_highlight', [$this, 'sphinx_highlight'], ['is_safe' => ['html']]),
        ];
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_class_that_is_no_twig_extension_untouched() {
        let source = r#"<?php
final class SomeExtension
{
    public function getFunctions()
    {
        return [
            'is_mobile' => new \Twig_Function_Method($this, 'isMobile'),
        ];
    }
}"#;
        check(source, source);
    }

    #[test]
    fn keeps_the_options_after_a_non_array_callable() {
        check(
            r#"<?php
final class KeepOptionsArg extends \Twig_Extension
{
    public function getFunctions()
    {
        return [
            'is_mobile' => new \Twig_Function_Method($this, 'isMobile', ['is_safe' => ['html']]),
        ];
    }
}"#,
            r#"<?php
final class KeepOptionsArg extends \Twig_Extension
{
    public function getFunctions()
    {
        return [
            new \Twig_SimpleFunction('is_mobile', [$this, 'isMobile'], ['is_safe' => ['html']]),
        ];
    }
}"#,
        );
    }
}
