//! Reorders the named arguments of a call to follow the callee's parameter
//! order. Every named argument must be pure, and names the callee does not
//! declare keep their relative order after the declared ones. The callee must
//! be declared in the same file, or be one of a few native functions whose
//! parameter names are known.

use std::collections::HashMap;

use php_parser::ast::{Arena, ExprStaticCall, Node, StmtClass, StmtClassMethod, Vec as ArenaVec};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name, text};
use rustor_base::rule::internal::samefile::{self, Declarations};
use rustor_base::rule::internal::{nodewalk, sideeffect};

/// The parameters of native functions in declaration order.
const NATIVE_PARAMETER_NAMES: [(&str, &[&str]); 5] = [
    ("array_map", &["callback", "array"]),
    ("array_filter", &["array", "callback", "mode"]),
    ("array_reduce", &["array", "callback", "initial"]),
    ("in_array", &["needle", "haystack", "strict"]),
    ("array_search", &["needle", "haystack", "strict"]),
];

/// Sorts named arguments into parameter order.
#[derive(Default)]
pub struct SortCallLikeNamedArgs {
    php_version: Option<Version>,
}

impl SortCallLikeNamedArgs {
    pub fn with_version(php_version: Option<Version>) -> Self {
        SortCallLikeNamedArgs { php_version }
    }
}

/// Where the named arguments of a call start, and the slots they move to: the
/// argument at `first_named + order[slot]` lands in slot `first_named + slot`.
struct Reorder {
    first_named: usize,
    order: Vec<usize>,
}

impl Rule for SortCallLikeNamedArgs {
    fn name(&self) -> &'static str {
        "sort-call-like-named-args"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return false;
        }
        let reorders = plan(root);
        if reorders.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let Some(reorder) = reorders.get(&address(node)) else {
                return true;
            };
            let arguments = match node {
                Node::ExprFunctionCall(call) => &mut call.args,
                Node::ExprNew(call) => &mut call.args,
                Node::ExprMethodCall(call) => &mut call.args,
                Node::ExprStaticCall(call) => &mut call.args,
                _ => return true,
            };
            if let Some(arguments) = arguments {
                apply_reorder(arena, arguments, reorder);
                changed = true;
            }
            true
        });
        changed
    }
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

/// The calls whose named arguments move, by address.
fn plan(root: &Node<'_>) -> HashMap<usize, Reorder> {
    let mut reorders = HashMap::new();
    let Some(declarations) = samefile::collect(root) else {
        return reorders;
    };

    // calls whose `$this`, `self` and `static` are a same-file class
    let mut enclosing_classes = HashMap::new();
    for class in declarations.classes.values() {
        for statement in class.stmts.iter().flatten() {
            if let Node::StmtClassMethod(method) = statement
                && let Some(body) = &method.stmt
            {
                mark_class_scope(body, class, &mut enclosing_classes);
            }
        }
    }

    nodewalk::inspect(root, &mut |node| {
        let arguments = match node {
            Node::ExprFunctionCall(call) => call.args.as_deref(),
            Node::ExprNew(call) => call.args.as_deref(),
            Node::ExprMethodCall(call) => call.args.as_deref(),
            Node::ExprStaticCall(call) => call.args.as_deref(),
            _ => return true,
        };
        let arguments = arguments.unwrap_or_default();
        let enclosing = enclosing_classes.get(&address(node)).copied();
        let reorder = match node {
            Node::ExprFunctionCall(call) => samefile::unqualified_name(call.function.as_ref()).and_then(|name| {
                let lower_name = name.to_lowercase();
                if let Some(function) = declarations.functions.get(&lower_name) {
                    sort_arguments(arguments, function.params.as_deref())
                } else {
                    let (_, names) = NATIVE_PARAMETER_NAMES
                        .iter()
                        .find(|(function, _)| *function == lower_name)?;
                    sort_arguments_in_order(arguments, &native_order(names), false)
                }
            }),
            Node::ExprNew(call) => samefile::unqualified_name(call.class.as_ref()).and_then(|name| {
                let class = declarations.classes.get(&name.to_lowercase()).copied();
                let method = samefile::find_method(class, "__construct")?;
                sort_arguments(arguments, method.params.as_deref())
            }),
            Node::ExprMethodCall(call) => overridable_method(enclosing, call.var.as_ref(), call.method.as_ref())
                .and_then(|method| sort_arguments(arguments, method.params.as_deref())),
            Node::ExprStaticCall(call) => static_call_method(&declarations, call, enclosing)
                .and_then(|method| sort_arguments(arguments, method.params.as_deref())),
            _ => None,
        };
        if let Some(reorder) = reorder {
            reorders.insert(address(node), reorder);
        }
        true
    });
    reorders
}

/// Records the calls a method body makes with the class as their `$this` and
/// `self`. A closure may be rebound, and a nested class or function has its
/// own scope, so the walk stops at them.
fn mark_class_scope<'t, 'a>(
    body: &'t Node<'a>,
    class: &'t StmtClass<'a>,
    enclosing_classes: &mut HashMap<usize, &'t StmtClass<'a>>,
) {
    nodewalk::inspect(body, &mut |node| match node {
        Node::ExprClosure(_)
        | Node::ExprArrowFunction(_)
        | Node::StmtFunction(_)
        | Node::StmtClass(_)
        | Node::StmtTrait(_)
        | Node::StmtInterface(_)
        | Node::StmtEnum(_) => false,
        Node::ExprMethodCall(_) | Node::ExprStaticCall(_) => {
            enclosing_classes.insert(address(node), class);
            true
        }
        _ => true,
    });
}

/// Resolves `$this->method()` to the enclosing class's method, only when no
/// subclass can override it with renamed parameters.
fn overridable_method<'t, 'a>(
    class: Option<&'t StmtClass<'a>>,
    variable: Option<&Node<'_>>,
    method: Option<&Node<'_>>,
) -> Option<&'t StmtClassMethod<'a>> {
    let class = class?;
    if !samefile::is_this(variable) {
        return None;
    }
    let method = samefile::find_method(Some(class), identifier_name(method)?)?;
    cannot_be_overridden(class, method).then_some(method)
}

/// Resolves a static call: `self::` and a class name call that exact class's
/// method, `static::` reaches an override unless none can exist.
fn static_call_method<'t, 'a>(
    collected: &Declarations<'t, 'a>,
    call: &ExprStaticCall<'_>,
    enclosing: Option<&'t StmtClass<'a>>,
) -> Option<&'t StmtClassMethod<'a>> {
    let method_name = identifier_name(call.call.as_ref())?;
    if let Some(Node::Identifier(identifier)) = &call.class {
        let enclosing = enclosing?;
        if !text(identifier.value).eq_ignore_ascii_case("static") {
            return None;
        }
        let method = samefile::find_method(Some(enclosing), method_name)?;
        return cannot_be_overridden(enclosing, method).then_some(method);
    }
    let lower_name = samefile::unqualified_name(call.class.as_ref())?.to_lowercase();
    match lower_name.as_str() {
        "self" => samefile::find_method(enclosing, method_name),
        "parent" | "static" => None,
        _ => samefile::find_method(collected.classes.get(&lower_name).copied(), method_name),
    }
}

fn cannot_be_overridden(class: &StmtClass<'_>, method: &StmtClassMethod<'_>) -> bool {
    if has_modifier(method, "private") || has_modifier(method, "final") {
        return true;
    }
    class
        .modifiers
        .iter()
        .flatten()
        .any(|modifier| identifier_name(Some(modifier)).is_some_and(|name| name.eq_ignore_ascii_case("final")))
}

/// Plans a stable sort of the named arguments that follow the positional ones
/// into parameter order, names the callee does not declare last.
fn sort_arguments(arguments: &[Node<'_>], params: Option<&[Node<'_>]>) -> Option<Reorder> {
    let (order, has_variadic) = parameter_order(params.unwrap_or_default())?;
    sort_arguments_in_order(arguments, &order, has_variadic)
}

/// Plans the sort by a name -> position map; has_variadic lets names outside it
/// through, to land last.
fn sort_arguments_in_order(
    arguments: &[Node<'_>],
    order: &HashMap<String, usize>,
    has_variadic: bool,
) -> Option<Reorder> {
    let mut first_named = None;
    for (index, argument_node) in arguments.iter().enumerate() {
        let Node::Argument(argument) = argument_node else {
            return None;
        };
        if argument.variadic_tkn.is_some() {
            return None;
        }
        if argument.name.is_none() {
            if first_named.is_some() {
                return None;
            }
            continue;
        }
        first_named.get_or_insert(index);
        let name = identifier_name(argument.name.as_ref()).unwrap_or_default();
        if !order.contains_key(name) && !has_variadic {
            return None;
        }
        if !argument.expr.as_ref().is_some_and(is_pure_argument) || !nodewalk::comment_text(argument_node).is_empty() {
            return None;
        }
    }
    let first_named = first_named?;
    if arguments.len() - first_named < 2 {
        return None;
    }

    let named = &arguments[first_named..];
    let position = |argument: &Node<'_>| {
        let name = match argument {
            Node::Argument(argument) => identifier_name(argument.name.as_ref()).unwrap_or_default(),
            _ => "",
        };
        order.get(name).copied().unwrap_or(order.len())
    };
    let mut sorted: Vec<usize> = (0..named.len()).collect();
    sorted.sort_by_key(|&index| position(&named[index]));
    if sorted.iter().enumerate().all(|(slot, &index)| slot == index) {
        return None;
    }
    Some(Reorder {
        first_named,
        order: sorted,
    })
}

/// Moves the named arguments into their planned slots. Each slot keeps its own
/// leading trivia, so only the arguments move.
fn apply_reorder<'a>(arena: &'a Arena, arguments: &mut ArenaVec<'a, Node<'a>>, reorder: &Reorder) {
    let mut all: Vec<Node<'a>> = std::mem::replace(arguments, ArenaVec::new_in(arena))
        .into_iter()
        .collect();
    let named: Vec<Node<'a>> = all.split_off(reorder.first_named.min(all.len()));
    let trivia: Vec<_> = named
        .iter()
        .map(|argument| nodewalk::leading_token(argument).and_then(|leading| leading.free_floating))
        .collect();
    let mut slots: Vec<Option<Node<'a>>> = named.into_iter().map(Some).collect();
    arguments.extend(all);
    for (slot, &index) in reorder.order.iter().enumerate() {
        if let Some(mut argument) = slots.get_mut(index).and_then(Option::take) {
            nodewalk::set_leading_trivia(arena, &mut argument, trivia.get(slot).copied().flatten());
            arguments.push(argument);
        }
    }
}

/// Whether creating the argument has no effect: sideeffect::pure, or an arrow
/// function or a closure, which runs none of its body; a closure use by
/// reference is left out, since binding it creates the variable.
fn is_pure_argument(expr: &Node<'_>) -> bool {
    match expr {
        Node::ExprArrowFunction(_) => true,
        Node::ExprClosure(function) => function.uses.iter().flatten().all(
            |use_node| matches!(use_node, Node::ExprClosureUse(closure_use) if closure_use.ampersand_tkn.is_none()),
        ),
        _ => sideeffect::pure(Some(expr)),
    }
}

fn native_order(parameter_names: &[&str]) -> HashMap<String, usize> {
    parameter_names
        .iter()
        .enumerate()
        .map(|(index, name)| (name.to_string(), index))
        .collect()
}

/// Maps each non-variadic parameter name, without `$`, to its position, and
/// reports whether a variadic collects unknown names.
fn parameter_order(params: &[Node<'_>]) -> Option<(HashMap<String, usize>, bool)> {
    let mut order = HashMap::new();
    let mut has_variadic = false;
    for (index, param) in params.iter().enumerate() {
        let Node::Parameter(param) = param else {
            return None;
        };
        let Some(Node::ExprVariable(variable)) = &param.var else {
            return None;
        };
        let name = identifier_name(variable.name.as_ref())?;
        if param.variadic_tkn.is_some() {
            has_variadic = true;
            continue;
        }
        order.insert(name.strip_prefix('$').unwrap_or(name).to_string(), index);
    }
    Some((order, has_variadic))
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::SortCallLikeNamedArgs;
    use rustor_base::testing::assert_rule;

    fn assert(source: &str, expected: &str) {
        assert_rule(
            &SortCallLikeNamedArgs::with_version(Some(Version::new(8, 0))),
            source,
            expected,
        );
    }

    #[test]
    fn sorts_named_args_of_a_same_file_function() {
        assert(
            "<?php\nfunction run($foo = null, $bar = null) {}\nrun(bar: $bar, foo: $foo);",
            "<?php\nfunction run($foo = null, $bar = null) {}\nrun(foo: $foo, bar: $bar);",
        );
    }

    #[test]
    fn keeps_positional_args_first() {
        assert(
            "<?php\nfunction run($foo = null, $bar = null, $baz = null) {}\nrun($foo, baz: $baz, bar: $bar);",
            "<?php\nfunction run($foo = null, $bar = null, $baz = null) {}\nrun($foo, bar: $bar, baz: $baz);",
        );
    }

    #[test]
    fn keeps_the_layout_of_a_multi_line_call() {
        assert(
            "<?php\nfunction run($foo, $bar) {}\nrun(\n    bar: 2,\n    foo: 1,\n);",
            "<?php\nfunction run($foo, $bar) {}\nrun(\n    foo: 1,\n    bar: 2,\n);",
        );
    }

    #[test]
    fn moves_unknown_names_after_declared_ones_into_the_variadic_in_order() {
        assert(
            "<?php\nfunction run($title, ...$params) {}\nrun(foo: $foo, title: $title, bar: $bar);",
            "<?php\nfunction run($title, ...$params) {}\nrun(title: $title, foo: $foo, bar: $bar);",
        );
    }

    #[test]
    fn sorts_a_constructor_of_a_same_file_class() {
        assert(
            "<?php\nclass Foo { public function __construct($a, $b) {} }\nnew Foo(b: 2, a: 1);",
            "<?php\nclass Foo { public function __construct($a, $b) {} }\nnew Foo(a: 1, b: 2);",
        );
    }

    #[test]
    fn sorts_a_private_this_call() {
        assert(
            "<?php\nclass Foo { private function go($a, $b) {} public function run() { $this->go(b: 2, a: 1); } }",
            "<?php\nclass Foo { private function go($a, $b) {} public function run() { $this->go(a: 1, b: 2); } }",
        );
    }

    #[test]
    fn sorts_a_self_call() {
        assert(
            "<?php\nclass Foo { public static function go($a, $b) {} public function run() { self::go(b: 2, a: 1); } }",
            "<?php\nclass Foo { public static function go($a, $b) {} public function run() { self::go(a: 1, b: 2); } }",
        );
    }

    #[test]
    fn sorts_a_static_call_on_a_same_file_class() {
        assert(
            "<?php\nclass Foo { public static function go($a, $b) {} }\nFoo::go(b: 2, a: 1);",
            "<?php\nclass Foo { public static function go($a, $b) {} }\nFoo::go(a: 1, b: 2);",
        );
    }

    #[test]
    fn keeps_a_public_this_call_an_override_may_rename() {
        assert(
            "<?php\nclass Foo { public function go($a, $b) {} public function run() { $this->go(b: 2, a: 1); } }",
            "<?php\nclass Foo { public function go($a, $b) {} public function run() { $this->go(b: 2, a: 1); } }",
        );
    }

    #[test]
    fn keeps_a_call_with_a_side_effect() {
        assert(
            "<?php\nfunction run($foo, $bar) {}\nrun(bar: next(), foo: $foo);",
            "<?php\nfunction run($foo, $bar) {}\nrun(bar: next(), foo: $foo);",
        );
    }

    #[test]
    fn keeps_an_unknown_name_without_a_variadic() {
        assert(
            "<?php\nfunction run($foo, $bar) {}\nrun(bar: 1, baz: 2);",
            "<?php\nfunction run($foo, $bar) {}\nrun(bar: 1, baz: 2);",
        );
    }

    #[test]
    fn sorts_a_known_native_function() {
        assert(
            "<?php\narray_map(array: $items, callback: $callback);",
            "<?php\narray_map(callback: $callback, array: $items);",
        );
    }

    #[test]
    fn sorts_an_arrow_function_and_a_closure_as_pure_arguments() {
        assert(
            "<?php\narray_map(array: $items, callback: fn ($item) => $item * 2);\nin_array(haystack: $items, needle: function () use ($item) {});",
            "<?php\narray_map(callback: fn ($item) => $item * 2, array: $items);\nin_array(needle: function () use ($item) {}, haystack: $items);",
        );
    }

    #[test]
    fn keeps_a_closure_using_a_variable_by_reference() {
        assert(
            "<?php\narray_map(array: $items, callback: function () use (&$item) {});",
            "<?php\narray_map(array: $items, callback: function () use (&$item) {});",
        );
    }

    #[test]
    fn keeps_an_unknown_name_of_a_native_function() {
        assert(
            "<?php\narray_map(arrays: $items, callback: $callback);",
            "<?php\narray_map(arrays: $items, callback: $callback);",
        );
    }

    #[test]
    fn keeps_a_native_function_without_known_parameter_names() {
        assert(
            "<?php\nstr_replace(subject: $subject, search: 'a', replace: 'b');",
            "<?php\nstr_replace(subject: $subject, search: 'a', replace: 'b');",
        );
    }

    #[test]
    fn keeps_sorted_args() {
        assert(
            "<?php\nfunction run($foo, $bar) {}\nrun(foo: 1, bar: 2);",
            "<?php\nfunction run($foo, $bar) {}\nrun(foo: 1, bar: 2);",
        );
    }

    #[test]
    fn keeps_a_comment() {
        assert(
            "<?php\nfunction run($foo, $bar) {}\nrun(bar: 2, /* first */ foo: 1);",
            "<?php\nfunction run($foo, $bar) {}\nrun(bar: 2, /* first */ foo: 1);",
        );
    }

    #[test]
    fn keeps_an_unpacked_argument() {
        assert(
            "<?php\nfunction run($foo, $bar) {}\nrun(...$args);",
            "<?php\nfunction run($foo, $bar) {}\nrun(...$args);",
        );
    }

    #[test]
    fn skips_below_php80() {
        let source = "<?php\nfunction run($foo = null, $bar = null) {}\nrun(bar: $bar, foo: $foo);";
        assert_rule(
            &SortCallLikeNamedArgs::with_version(Some(Version::new(7, 4))),
            source,
            source,
        );
    }
}
