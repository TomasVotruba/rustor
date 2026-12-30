//! Drops a parameter a private method never reads, together with the matching
//! argument at every call in the class: each a plain `$this->name()`,
//! `self::name()` or `static::name()` call, or a call on a receiver natively
//! typed as the class. A call on any other receiver keeps its arguments, so
//! only trailing params are dropped then; in a final class, a receiver whose
//! `@param` tag names other classes does not count. A class where the method may be
//! reached any other way, or a method whose body may read its arguments
//! without naming them, is left alone. So is a method a trait of the class names,
//! and every method when a trait is not declared in the same file.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Arena, Node, StmtClass, StmtClassMethod};
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::methodusage;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::doctrine::last_name_part;
use rustor_base::rule::internal::nodeutil::node_id;
use rustor_base::rule::internal::scope;
use rustor_base::rule::internal::types::{self, FileTypes, Types};
use rustor_base::rule::internal::{classscope, nodeutil, nodewalk, paramremove, sideeffect};

use crate::remove_unused_private_method::is_nette_hook;

/// Picks the parameters of a method to drop: their positions and names.
pub(crate) type ParamSelector = fn(&StmtClassMethod<'_>) -> (Vec<usize>, HashSet<String>);

/// Removes unused parameters of private methods and their call arguments.
pub struct RemoveUnusedPrivateMethodParam;

impl Rule for RemoveUnusedPrivateMethodParam {
    fn name(&self) -> &'static str {
        "remove-unused-private-method-param"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["private"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let imports = docclass::collect(root);
        let traits = trait_methods(root);
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = &*node else {
                return true;
            };
            let Some(trait_names) = used_trait_methods(class, &traits) else {
                return true;
            };
            if has_magic_call(class)
                // a computed method name may reach any private method
                || methodusage::collect(Some(&*node), &mut HashSet::new())
                // so may a `[$this, $name]` callable, invoked with positional arguments
                || has_dynamic_callable_array(node)
            {
                return true;
            }
            changed |= remove_private_method_params(arena, node, &imports, &trait_names, unused_params);
            true
        });
        changed
    }
}

/// The unused parameters, none for a nette/di hook.
fn unused_params(method: &StmtClassMethod<'_>) -> (Vec<usize>, HashSet<String>) {
    if is_nette_hook(method) {
        return (Vec::new(), HashSet::new());
    }
    paramremove::unused_params(method)
}

/// The method names each trait of the file declares, calls or holds as a string, in lowercase by the lowercase name of
/// the trait. Not a trait that may reach a method by another name.
fn trait_methods(root: &Node<'_>) -> HashMap<String, HashSet<String>> {
    let mut traits = HashMap::new();
    nodewalk::inspect(root, &mut |node| {
        let Node::StmtTrait(declaration) = node else {
            return true;
        };
        let mut names = HashSet::new();
        let mut is_known = !methodusage::collect(Some(node), &mut names) && !has_dynamic_callable_array(node);
        for statement in declaration.stmts.iter().flatten() {
            match statement {
                Node::StmtTraitUse(_) => is_known = false,
                Node::StmtClassMethod(method) => {
                    names.extend(nodeutil::identifier_name(method.name.as_ref()).map(str::to_string));
                }
                _ => {}
            }
        }
        if is_known && let Some(name) = attributes_resolved_name(&declaration.attributes) {
            let names = names.iter().map(|name| method_part(name)).collect();
            traits.insert(name.trim_start_matches('\\').to_lowercase(), names);
        }
        true
    });
    traits
}

/// The names of [`trait_methods`] for the traits the class uses, None when one is unknown or renames a method.
fn used_trait_methods(class: &StmtClass<'_>, traits: &HashMap<String, HashSet<String>>) -> Option<HashSet<String>> {
    let mut names = HashSet::new();
    for statement in class.stmts.iter().flatten() {
        let Node::StmtTraitUse(used) = statement else {
            continue;
        };
        if used
            .adaptations
            .as_ref()
            .is_some_and(|adaptations| !adaptations.is_empty())
        {
            return None;
        }
        for used_trait in used.traits.iter().flatten() {
            let name = resolved_name(used_trait)?.trim_start_matches('\\').to_lowercase();
            names.extend(traits.get(&name)?.iter().cloned());
        }
    }
    Some(names)
}

/// Runs [`remove_params`] for every private method of the class but the kept
/// ones, one after the other, reporting whether any method lost a parameter.
pub(crate) fn remove_private_method_params<'a>(
    arena: &'a Arena,
    class_node: &mut Node<'a>,
    imports: &Imports,
    kept: &HashSet<String>,
    select: ParamSelector,
) -> bool {
    let count = match &*class_node {
        Node::StmtClass(class) => class.stmts.as_ref().map_or(0, |stmts| stmts.len()),
        _ => 0,
    };
    let mut changed = false;
    for index in 0..count {
        let is_kept = match &*class_node {
            Node::StmtClass(class) => private_method(class, index)
                .and_then(|method| nodeutil::identifier_name(method.name.as_ref()))
                .is_some_and(|name| kept.contains(&name.to_lowercase())),
            _ => false,
        };
        if is_kept {
            continue;
        }
        changed |= remove_params(arena, class_node, imports, index, select);
    }
    changed
}

/// The statement of the class at the index, as a private method.
fn private_method<'t, 'a>(class: &'t StmtClass<'a>, index: usize) -> Option<&'t StmtClassMethod<'a>> {
    match class.stmts.as_deref()?.get(index)? {
        Node::StmtClassMethod(method) if nodeutil::has_modifier(method, "private") => Some(method),
        _ => None,
    }
}

/// Drops the parameters the selector picks from the private method at the
/// statement index, with the matching argument at every call in the class.
fn remove_params<'a>(
    arena: &'a Arena,
    class_node: &mut Node<'a>,
    imports: &Imports,
    index: usize,
    select: ParamSelector,
) -> bool {
    let Some((sites, unused, unused_names)) = plan(class_node, imports, index, select) else {
        return false;
    };
    nodewalk::inspect_mut(class_node, &mut |node| {
        if !sites.contains(&node_id(node)) {
            return true;
        }
        let (arguments, separators, close) = match node {
            Node::ExprMethodCall(call) => (
                &mut call.args,
                &mut call.separator_tkns,
                &mut call.close_parenthesis_tkn,
            ),
            Node::ExprNullsafeMethodCall(call) => (
                &mut call.args,
                &mut call.separator_tkns,
                &mut call.close_parenthesis_tkn,
            ),
            Node::ExprStaticCall(call) => (
                &mut call.args,
                &mut call.separator_tkns,
                &mut call.close_parenthesis_tkn,
            ),
            _ => return true,
        };
        paramremove::remove_items(arena, arguments, separators, close, &unused);
        true
    });
    let Node::StmtClass(class) = class_node else {
        return true;
    };
    if let Some(Node::StmtClassMethod(method)) = class.stmts.as_mut().and_then(|stmts| stmts.get_mut(index)) {
        paramremove::remove_params(arena, method, &unused);
        paramremove::remove_param_tags(arena, method, &unused_names);
    }
    true
}

/// The call sites, the parameter positions and the names to drop for the
/// private method at the statement index.
fn plan(
    class_node: &Node<'_>,
    imports: &Imports,
    index: usize,
    select: ParamSelector,
) -> Option<(HashSet<usize>, Vec<usize>, HashSet<String>)> {
    let Node::StmtClass(class) = class_node else {
        return None;
    };
    let method = private_method(class, index)?;
    let name = nodeutil::identifier_name(method.name.as_ref())?;
    if name.starts_with("__") {
        return None;
    }
    let (unused, unused_names) = select(method);
    if unused.is_empty() {
        return None;
    }
    let (sites, other_receiver) = collect_call_sites(class_node, imports, name)?;
    // a call through another receiver keeps its arguments, which stays valid
    // only when the dropped params are the trailing ones
    let param_count = method.params.as_ref().map_or(0, |params| params.len());
    if other_receiver && !is_trailing(&unused, param_count) {
        return None;
    }
    for site in &sites {
        if !can_drop_arguments(
            class,
            method.params.as_deref().unwrap_or_default(),
            call_arguments(site),
            &unused,
        ) {
            return None;
        }
    }
    if !paramremove::can_remove_param_tags(method, &unused_names) {
        return None;
    }
    Some((sites.iter().map(|site| node_id(site)).collect(), unused, unused_names))
}

fn call_arguments<'t, 'a>(node: &'t Node<'a>) -> &'t [Node<'a>] {
    match node {
        Node::ExprMethodCall(call) => call.args.as_deref(),
        Node::ExprNullsafeMethodCall(call) => call.args.as_deref(),
        Node::ExprStaticCall(call) => call.args.as_deref(),
        _ => None,
    }
    .unwrap_or_default()
}

/// Every `$this->name()`, `self::name()` and `static::name()` call in the
/// class, and whether the name is also called through another receiver. None
/// when the name is reached any other way: a string or inside a nested class.
fn collect_call_sites<'t, 'a>(
    class_node: &'t Node<'a>,
    imports: &Imports,
    name: &str,
) -> Option<(Vec<&'t Node<'a>>, bool)> {
    let Node::StmtClass(root) = class_node else {
        return None;
    };
    let name = name.to_lowercase();
    let (own_receivers, foreign_receivers) = receiver_calls(class_node, imports, &name);
    let root_name = attributes_resolved_name(&root.attributes).unwrap_or_default();
    let matches = |method: Option<&Node<'_>>| {
        nodeutil::identifier_name(method).is_some_and(|called| called.eq_ignore_ascii_case(&name))
    };

    let mut sites = Vec::new();
    let mut nested_classes = Vec::new();
    let mut foreign = false;
    let mut other_receiver = false;
    let mut other_class_methods = HashSet::new();
    nodewalk::inspect(class_node, &mut |node| {
        match node {
            Node::StmtClass(_) if !std::ptr::eq(node, class_node) => nested_classes.push(node),
            Node::ExprMethodCall(call) if matches(call.method.as_ref()) => {
                if call.var.as_ref().is_some_and(is_this) || own_receivers.contains(&node_id(node)) {
                    sites.push(node);
                } else if !foreign_receivers.contains(&node_id(node)) {
                    other_receiver = true;
                }
            }
            Node::ExprNullsafeMethodCall(call) if matches(call.method.as_ref()) => {
                if own_receivers.contains(&node_id(node)) {
                    sites.push(node);
                } else if !foreign_receivers.contains(&node_id(node)) {
                    other_receiver = true;
                }
            }
            Node::ExprStaticCall(call) if matches(call.call.as_ref()) => {
                if is_self_or_static(call.class.as_ref()) {
                    sites.push(node);
                } else {
                    foreign = true;
                }
            }
            Node::ExprArray(array) if classscope::has_final_modifier(root) => {
                if let Some(method) = other_class_method(array.items.as_deref().unwrap_or_default(), root_name) {
                    other_class_methods.insert(node_id(method));
                }
            }
            Node::ScalarString(literal) => {
                if !other_class_methods.contains(&node_id(node))
                    && mentions(
                        &methodusage::string_literal_value(literal.value.unwrap_or_default()),
                        &name,
                    )
                {
                    foreign = true;
                }
            }
            Node::ScalarEncapsedStringPart(part) if mentions(nodeutil::text(part.value), &name) => foreign = true,
            _ => {}
        }
        true
    });
    if foreign || nested_classes.iter().any(|nested| references(nested, &name)) {
        return None;
    }
    Some((sites, other_receiver))
}

/// The method string of an `[Other::class, 'name']` callable, which cannot
/// reach a private method of a final class.
fn other_class_method<'t, 'a>(items: &'t [Node<'a>], root_name: &str) -> Option<&'t Node<'a>> {
    let [Node::ExprArrayItem(first), Node::ExprArrayItem(second)] = items else {
        return None;
    };
    let Some(Node::ExprClassConstFetch(fetch)) = first.val.as_ref() else {
        return None;
    };
    if !nodeutil::identifier_name(fetch.r#const.as_ref())
        .unwrap_or_default()
        .eq_ignore_ascii_case("class")
    {
        return None;
    }
    let class = fetch.class.as_ref()?;
    if !matches!(
        class,
        Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)
    ) || is_self_or_static(Some(class))
        || last_name_part(Some(class)).eq_ignore_ascii_case("parent")
    {
        return None;
    }
    let class_fqn = resolved_name(class)?;
    if class_fqn.eq_ignore_ascii_case(root_name) {
        return None;
    }
    match second.val.as_ref() {
        Some(method @ Node::ScalarString(_)) => Some(method),
        _ => None,
    }
}

/// Whether the indexes are the last ones of the count.
fn is_trailing(indexes: &[usize], count: usize) -> bool {
    let mut sorted = indexes.to_vec();
    sorted.sort_unstable();
    sorted
        .iter()
        .enumerate()
        .all(|(offset, &index)| count + offset >= sorted.len() && index == count + offset - sorted.len())
}

/// The `$other->name()` calls whose receiver is natively typed as the class itself, so they reach its private
/// method, and those of a final class whose receiver the `@param` tag types as unrelated classes, as Rector reads it.
fn receiver_calls(class_node: &Node<'_>, imports: &Imports, name: &str) -> (HashSet<usize>, HashSet<usize>) {
    let mut own = HashSet::new();
    let mut foreign = HashSet::new();
    let Node::StmtClass(class) = class_node else {
        return (own, foreign);
    };
    let Some(class_name) = attributes_resolved_name(&class.attributes) else {
        return (own, foreign);
    };
    let class_name = class_name.strip_prefix('\\').unwrap_or(class_name);
    let is_final = classscope::has_final_modifier(class);
    let resolver = Types::new(FileTypes::alone(class_node), None);
    scope::walk(class_node, &mut |node, scope| {
        let (receiver, method) = match node {
            Node::ExprMethodCall(call) => (call.var.as_ref(), call.method.as_ref()),
            Node::ExprNullsafeMethodCall(call) => (call.var.as_ref(), call.method.as_ref()),
            _ => return,
        };
        let Some(receiver) = receiver else {
            return;
        };
        if !nodeutil::identifier_name(method).is_some_and(|called| called.eq_ignore_ascii_case(name))
            || is_this(receiver)
            || !scope
                .class_like
                .is_some_and(|class_like| std::ptr::eq(class_like, class_node))
        {
            return;
        }
        if let Some(types) = resolver.object_types(receiver, scope)
            && let [only] = &types[..]
            && only.strip_prefix('\\').unwrap_or(only).eq_ignore_ascii_case(class_name)
        {
            own.insert(node_id(node));
        } else if is_final
            && let Some(classes) = types::doc_param_classes(receiver, scope, imports)
            && classes.iter().all(|doc_class| {
                !doc_class.eq_ignore_ascii_case(class_name)
                    && !resolver.is_subtype(doc_class, class_name)
                    && !resolver.is_subtype(class_name, doc_class)
            })
        {
            foreign.insert(node_id(node));
        }
    });
    (own, foreign)
}

/// Whether a string literal may name the method, as a plain `'name'` callable
/// or a `'self::name'` one.
fn mentions(value: &str, name: &str) -> bool {
    method_part(value) == name
}

/// The method of a `Foo::name` or `name` string, in lowercase.
fn method_part(value: &str) -> String {
    let lowered = value.to_lowercase();
    match lowered.rfind("::") {
        Some(index) => lowered[index + 2..].to_string(),
        None => lowered,
    }
}

/// Whether a nested class calls or names the method.
fn references(nested: &Node<'_>, name: &str) -> bool {
    let mut names = HashSet::new();
    if methodusage::collect(Some(nested), &mut names) {
        return true;
    }
    names.iter().any(|found| mentions(found, name))
}

fn is_this(node: &Node<'_>) -> bool {
    matches!(node, Node::ExprVariable(variable) if nodeutil::identifier_name(variable.name.as_ref()) == Some("$this"))
}

fn is_self_or_static(node: Option<&Node<'_>>) -> bool {
    let name = match node {
        Some(Node::NameFullyQualified(_)) | None => return false,
        Some(name @ (Node::Name(_) | Node::NameRelative(_))) => last_name_part(Some(name)),
        Some(Node::Identifier(identifier)) => nodeutil::text(identifier.value),
        Some(_) => "",
    };
    name.eq_ignore_ascii_case("self") || name.eq_ignore_ascii_case("static")
}

/// Whether the arguments at the dropped positions can go: every argument is
/// plain, positional or named in its own parameter's position, and each dropped one is free of side effects and
/// comments.
fn can_drop_arguments(class: &StmtClass<'_>, params: &[Node<'_>], arguments: &[Node<'_>], drop: &[usize]) -> bool {
    for (index, argument) in arguments.iter().enumerate() {
        let Node::Argument(argument) = argument else {
            return false;
        };
        if argument.variadic_tkn.is_some() || argument.expr.is_none() {
            return false;
        }
        if let Some(name) = argument.name.as_ref()
            && params.get(index).and_then(param_name) != nodeutil::identifier_name(Some(name))
        {
            return false;
        }
    }
    drop.iter().filter_map(|&index| arguments.get(index)).all(|node| {
        let Node::Argument(argument) = node else {
            return false;
        };
        let droppable = sideeffect::pure(argument.expr.as_ref())
            || argument.expr.as_ref().is_some_and(|expr| {
                is_new_std_class(expr)
                    // a closure body runs only once called, not when passed
                    || matches!(expr, Node::ExprClosure(_) | Node::ExprArrowFunction(_))
                    || is_getter_call(class, expr)
            });
        droppable && nodewalk::comment_text(node).is_empty()
    })
}

/// The name of a parameter, without `$`.
fn param_name<'a>(param: &Node<'a>) -> Option<&'a str> {
    let Node::Parameter(parameter) = param else {
        return None;
    };
    let Some(Node::ExprVariable(variable)) = &parameter.var else {
        return None;
    };
    nodeutil::identifier_name(variable.name.as_ref()).map(|name| name.trim_start_matches('$'))
}

/// Matches `$this->name(...)` with pure arguments, reaching a method of the
/// class no child can override, whose body is a single `return` of a pure expression.
fn is_getter_call(class: &StmtClass<'_>, expr: &Node<'_>) -> bool {
    let Node::ExprMethodCall(call) = expr else {
        return false;
    };
    if !call.var.as_ref().is_some_and(is_this)
        || !call.args.iter().flatten().all(|argument| {
            matches!(argument, Node::Argument(argument)
                if argument.variadic_tkn.is_none() && sideeffect::pure(argument.expr.as_ref()))
        })
    {
        return false;
    }
    let Some(name) = nodeutil::identifier_name(call.method.as_ref()) else {
        return false;
    };
    let getter = class.stmts.iter().flatten().find_map(|statement| match statement {
        Node::StmtClassMethod(method)
            if nodeutil::identifier_name(method.name.as_ref())
                .is_some_and(|found| found.eq_ignore_ascii_case(name)) =>
        {
            Some(method)
        }
        _ => None,
    });
    let Some(getter) = getter else {
        return false;
    };
    if !nodeutil::has_modifier(getter, "private") && !classscope::has_final_modifier(class) {
        return false;
    }
    let Some(Node::StmtStmtList(body)) = &getter.stmt else {
        return false;
    };
    matches!(body.stmts.as_deref(), Some([Node::StmtReturn(only)]) if only.expr.is_some() && sideeffect::pure(only.expr.as_ref()))
}

/// Matches `new \stdClass()`, which runs no constructor.
fn is_new_std_class(expr: &Node<'_>) -> bool {
    let Node::ExprNew(new) = expr else {
        return false;
    };
    if new.args.as_ref().is_some_and(|args| !args.is_empty()) {
        return false;
    }
    let Some(Node::NameFullyQualified(name)) = new.class.as_ref() else {
        return false;
    };
    matches!(name.parts.as_deref(), Some([Node::NamePart(part)]) if nodeutil::text(part.value).eq_ignore_ascii_case("stdClass"))
}

/// Whether the class may call the private method out of sight: from a
/// property hook, a used trait or `__call`/`__callStatic`.
pub(crate) fn uses_trait_or_magic_call(class: &StmtClass<'_>) -> bool {
    let is_trait_use = |statement: &Node<'_>| matches!(statement, Node::StmtTraitUse(_));
    class.stmts.iter().flatten().any(is_trait_use) || has_magic_call(class)
}

/// Whether a property hook or `__call`/`__callStatic` may call the private method out of sight.
fn has_magic_call(class: &StmtClass<'_>) -> bool {
    class.stmts.iter().flatten().any(|statement| match statement {
        Node::StmtPropertyList(list) => list.hooks.is_some(),
        Node::StmtClassMethod(method) => nodeutil::identifier_name(method.name.as_ref())
            .is_some_and(|name| name.eq_ignore_ascii_case("__call") || name.eq_ignore_ascii_case("__callstatic")),
        _ => false,
    })
}

/// Whether the class builds a `[$this, $name]` style callable whose method
/// part is not a string literal.
fn has_dynamic_callable_array(class_node: &Node<'_>) -> bool {
    let mut found = false;
    nodewalk::inspect(class_node, &mut |node| {
        if let Node::ExprArray(array) = node
            && let Some([Node::ExprArrayItem(first), second]) = array.items.as_deref()
            && first.val.as_ref().is_some_and(is_self_reference)
            && let Node::ExprArrayItem(second) = second
            && !matches!(second.val, Some(Node::ScalarString(_)))
        {
            found = true;
        }
        true
    });
    found
}

/// Whether an expression names the current object or class: `$this`,
/// `self::class`, `static::class` or `__CLASS__`.
fn is_self_reference(node: &Node<'_>) -> bool {
    match node {
        Node::ExprVariable(_) => is_this(node),
        Node::ExprClassConstFetch(fetch) => {
            nodeutil::identifier_name(fetch.r#const.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("class"))
        }
        Node::ScalarMagicConstant(constant) => nodeutil::text(constant.value).eq_ignore_ascii_case("__CLASS__"),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::RemoveUnusedPrivateMethodParam;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveUnusedPrivateMethodParam, source, expected);
    }

    #[test]
    fn keeps_the_parameters_of_a_nette_hook() {
        let source = "<?php\nuse Nette\\DI\\Attributes\\Hook;\nfinal class SomeExtension\n{\n    #[Hook(Phase::Discover)]\n    private function discoverServices(ContainerBuilder $builder, string $phase): void\n    {\n        echo $phase;\n    }\n}";
        check(source, source);
    }

    #[test]
    fn removes_a_parameter_of_a_method_with_another_attribute() {
        check(
            "<?php\nfinal class SomeClass\n{\n    #[\\Deprecated]\n    private function run(int $unused, string $phase): void\n    {\n        echo $phase;\n    }\n}",
            "<?php\nfinal class SomeClass\n{\n    #[\\Deprecated]\n    private function run(string $phase): void\n    {\n        echo $phase;\n    }\n}",
        );
    }

    #[test]
    fn keeps_the_blank_lines_of_a_method_left_without_parameters() {
        check(
            r#"<?php
final class SomeClass
{
    public function go()
    {
        $this->run(1);
    }

    private function run(int $notUsed)
    {
        echo 1;

        echo 2;
    }
}"#,
            r#"<?php
final class SomeClass
{
    public function go()
    {
        $this->run();
    }

    private function run()
    {
        echo 1;

        echo 2;
    }
}"#,
        );
    }

    #[test]
    fn drops_the_last_unused_parameter() {
        check(
            r#"<?php
final class SomeClass
{
    private function run(string $used, int $notUsed)
    {
        echo $used;
    }
}"#,
            r#"<?php
final class SomeClass
{
    private function run(string $used)
    {
        echo $used;
    }
}"#,
        );
    }

    #[test]
    fn ignores_another_class_s_callable_naming_the_method_in_a_final_class() {
        check(
            r#"<?php
final class SomeClass
{
    public function run()
    {
        $this->format('unused', 'value');

        return [\DateTime::class, 'format'];
    }

    private function format(string $unused, string $value): string
    {
        return $value;
    }
}"#,
            r#"<?php
final class SomeClass
{
    public function run()
    {
        $this->format('value');

        return [\DateTime::class, 'format'];
    }

    private function format(string $value): string
    {
        return $value;
    }
}"#,
        );
    }

    #[test]
    fn keeps_the_parameter_when_another_class_s_callable_may_be_a_subclass() {
        check(
            r#"<?php
abstract class SomeClass
{
    public function run()
    {
        $this->format('unused', 'value');

        return [\DateTime::class, 'format'];
    }

    private function format(string $unused, string $value): string
    {
        return $value;
    }
}"#,
            r#"<?php
abstract class SomeClass
{
    public function run()
    {
        $this->format('unused', 'value');

        return [\DateTime::class, 'format'];
    }

    private function format(string $unused, string $value): string
    {
        return $value;
    }
}"#,
        );
    }

    #[test]
    fn drops_an_in_between_parameter_and_its_argument() {
        check(
            r#"<?php
final class SomeClass
{
    private function run($value, $value2, $value3)
    {
        return [$value, $value3];
    }

    public function execute()
    {
        $this->run('a', 'b', 'c');
    }
}"#,
            r#"<?php
final class SomeClass
{
    private function run($value, $value3)
    {
        return [$value, $value3];
    }

    public function execute()
    {
        $this->run('a', 'c');
    }
}"#,
        );
    }

    #[test]
    fn drops_the_first_parameter_of_a_multi_line_signature_called_via_self() {
        check(
            r#"<?php
class SomeClass
{
    private static function run(
        array $unused,
        string $used
    ): void {
        echo $used;
    }

    public static function trigger(): void
    {
        self::run([], 'test');
        static::run([], 'other');
    }
}"#,
            r#"<?php
class SomeClass
{
    private static function run(
        string $used
    ): void {
        echo $used;
    }

    public static function trigger(): void
    {
        self::run('test');
        static::run('other');
    }
}"#,
        );
    }

    #[test]
    fn drops_the_only_parameter_and_its_docblock_tag() {
        check(
            r#"<?php
final class SomeClass
{
    /**
     * @param int $notUsed interesting comment
     */
    private function run(int $notUsed)
    {
    }

    public function execute()
    {
        $this->run(5);
        $this->run(
            6
        );
    }
}"#,
            r#"<?php
final class SomeClass
{
    private function run()
    {
    }

    public function execute()
    {
        $this->run();
        $this->run();
    }
}"#,
        );
    }

    #[test]
    fn keeps_other_docblock_tags() {
        check(
            r#"<?php
final class SomeClass
{
    /**
     * @param int $used
     * @param int $notUsed
     */
    private function run($used, $notUsed)
    {
        return $used;
    }
}"#,
            r#"<?php
final class SomeClass
{
    /**
     * @param int $used
     */
    private function run($used)
    {
        return $used;
    }
}"#,
        );
    }

    #[test]
    fn skips_a_public_method() {
        check(
            "<?php\nfinal class SomeClass\n{\n    public function run(int $notUsed)\n    {\n    }\n}",
            "<?php\nfinal class SomeClass\n{\n    public function run(int $notUsed)\n    {\n    }\n}",
        );
    }

    #[test]
    fn skips_a_body_reading_func_get_args() {
        check(
            "<?php\nclass SomeClass\n{\n    private function run(array $data, $merge)\n    {\n        return [$data, func_get_args()];\n    }\n}",
            "<?php\nclass SomeClass\n{\n    private function run(array $data, $merge)\n    {\n        return [$data, func_get_args()];\n    }\n}",
        );
    }

    #[test]
    fn skips_a_body_reading_get_defined_vars() {
        check(
            "<?php\nclass SomeClass\n{\n    private function run($value)\n    {\n        return get_defined_vars();\n    }\n}",
            "<?php\nclass SomeClass\n{\n    private function run($value)\n    {\n        return get_defined_vars();\n    }\n}",
        );
    }

    #[test]
    fn skips_a_body_with_a_variable_variable() {
        check(
            "<?php\nclass SomeClass\n{\n    private function run($value, $name)\n    {\n        return $$name;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    private function run($value, $name)\n    {\n        return $$name;\n    }\n}",
        );
    }

    #[test]
    fn skips_a_parameter_passed_to_an_anonymous_class() {
        check(
            "<?php\nclass SomeClass\n{\n    private function run($value = 100)\n    {\n        return new class($value) {\n            public function __construct($value)\n            {\n            }\n        };\n    }\n}",
            "<?php\nclass SomeClass\n{\n    private function run($value = 100)\n    {\n        return new class($value) {\n            public function __construct($value)\n            {\n            }\n        };\n    }\n}",
        );
    }

    #[test]
    fn skips_a_call_with_named_arguments() {
        check(
            "<?php\nclass SomeClass\n{\n    public function run(bool $param)\n    {\n        $this->isTrue(value: $param, text: 'test');\n    }\n\n    private function isTrue(string $text, bool $value)\n    {\n        return $value;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run(bool $param)\n    {\n        $this->isTrue(value: $param, text: 'test');\n    }\n\n    private function isTrue(string $text, bool $value)\n    {\n        return $value;\n    }\n}",
        );
    }

    #[test]
    fn skips_a_call_with_an_unpacked_argument() {
        check(
            "<?php\nclass SomeClass\n{\n    public function run(bool $param)\n    {\n        $this->isTrue(...['test', $param]);\n    }\n\n    private function isTrue(string $text, bool $value)\n    {\n        return $value;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run(bool $param)\n    {\n        $this->isTrue(...['test', $param]);\n    }\n\n    private function isTrue(string $text, bool $value)\n    {\n        return $value;\n    }\n}",
        );
    }

    #[test]
    fn skips_a_first_class_callable() {
        check(
            "<?php\nclass SomeClass\n{\n    public function run()\n    {\n        return $this->validate(...);\n    }\n\n    private function validate(string $attribute, $value)\n    {\n        return $value;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run()\n    {\n        return $this->validate(...);\n    }\n\n    private function validate(string $attribute, $value)\n    {\n        return $value;\n    }\n}",
        );
    }

    #[test]
    fn skips_a_method_used_as_a_callable_string() {
        check(
            "<?php\nclass SomeClass\n{\n    public function run()\n    {\n        return array_map([$this, 'map'], [1]);\n    }\n\n    private function map($value, $unused = null)\n    {\n        return $value;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run()\n    {\n        return array_map([$this, 'map'], [1]);\n    }\n\n    private function map($value, $unused = null)\n    {\n        return $value;\n    }\n}",
        );
    }

    #[test]
    fn updates_a_call_on_a_receiver_natively_typed_as_the_class() {
        check(
            "<?php\nclass SomeClass\n{\n    public function run(self $other)\n    {\n        return $other->map(1, 2);\n    }\n\n    private function map($value, $unused)\n    {\n        return $value;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run(self $other)\n    {\n        return $other->map(1);\n    }\n\n    private function map($value)\n    {\n        return $value;\n    }\n}",
        );
    }

    #[test]
    fn keeps_the_arguments_of_a_call_on_a_docblock_only_receiver() {
        check(
            "<?php\nclass SomeClass\n{\n    /** @param SomeClass $other */\n    public function run($other)\n    {\n        $this->map(1, 2);\n        return $other->map(1, 2);\n    }\n\n    private function map($value, $unused)\n    {\n        return $value;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    /** @param SomeClass $other */\n    public function run($other)\n    {\n        $this->map(1);\n        return $other->map(1, 2);\n    }\n\n    private function map($value)\n    {\n        return $value;\n    }\n}",
        );
    }

    #[test]
    fn skips_a_leading_param_when_another_receiver_calls_the_method() {
        check(
            "<?php\nclass SomeClass\n{\n    public function run($other)\n    {\n        $this->map(1, 2);\n        return $other->map(1, 2);\n    }\n\n    private function map($unused, $value)\n    {\n        return $value;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run($other)\n    {\n        $this->map(1, 2);\n        return $other->map(1, 2);\n    }\n\n    private function map($unused, $value)\n    {\n        return $value;\n    }\n}",
        );
    }

    #[test]
    fn drops_a_leading_param_when_a_docblock_types_the_other_receiver_as_another_class() {
        check(
            "<?php\nfinal class SomeClass\n{\n    /** @param \\DateTime $doc */\n    public function run($doc)\n    {\n        $this->map(1, 2);\n        return $doc->map(1, 2);\n    }\n\n    private function map($unused, $value)\n    {\n        return $value;\n    }\n}",
            "<?php\nfinal class SomeClass\n{\n    /** @param \\DateTime $doc */\n    public function run($doc)\n    {\n        $this->map(2);\n        return $doc->map(1, 2);\n    }\n\n    private function map($value)\n    {\n        return $value;\n    }\n}",
        );
    }

    #[test]
    fn skips_a_leading_param_when_the_docblock_typed_receiver_may_be_rewritten() {
        let source = "<?php\nfinal class SomeClass\n{\n    /** @param \\DateTime $doc */\n    public function run($doc)\n    {\n        $doc = make();\n        $this->map(1, 2);\n        return $doc->map(1, 2);\n    }\n\n    private function map($unused, $value)\n    {\n        return $value;\n    }\n}";
        check(source, source);
    }

    #[test]
    fn skips_a_leading_param_of_a_non_final_class_with_a_docblock_typed_receiver() {
        let source = "<?php\nclass SomeClass\n{\n    /** @param \\DateTime $doc */\n    public function run($doc)\n    {\n        $this->map(1, 2);\n        return $doc->map(1, 2);\n    }\n\n    private function map($unused, $value)\n    {\n        return $value;\n    }\n}";
        check(source, source);
    }

    #[test]
    fn skips_a_leading_param_when_the_docblock_names_an_interface_of_the_class() {
        let source = "<?php\nfinal class SomeClass implements Mapper\n{\n    /** @param Mapper $doc */\n    public function run($doc)\n    {\n        $this->map(1, 2);\n        return $doc->map(1, 2);\n    }\n\n    private function map($unused, $value)\n    {\n        return $value;\n    }\n}";
        check(source, source);
    }

    #[test]
    fn skips_a_class_making_a_computed_name_call() {
        check(
            "<?php\nclass SomeClass\n{\n    public function run($name)\n    {\n        return $this->$name(1, 2);\n    }\n\n    private function map($value, $unused)\n    {\n        return $value;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run($name)\n    {\n        return $this->$name(1, 2);\n    }\n\n    private function map($value, $unused)\n    {\n        return $value;\n    }\n}",
        );
    }

    #[test]
    fn skips_a_class_building_a_this_name_callable() {
        check(
            "<?php\nclass SomeClass\n{\n    public function run($method)\n    {\n        return [$this, $method];\n    }\n\n    private function map($value, $unused)\n    {\n        return $value;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run($method)\n    {\n        return [$this, $method];\n    }\n\n    private function map($value, $unused)\n    {\n        return $value;\n    }\n}",
        );
    }

    #[test]
    fn skips_a_class_building_a_self_class_name_callable() {
        check(
            "<?php\nclass SomeClass\n{\n    public function run($method)\n    {\n        return [self::class, $method];\n    }\n\n    private function map($value, $unused)\n    {\n        return $value;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run($method)\n    {\n        return [self::class, $method];\n    }\n\n    private function map($value, $unused)\n    {\n        return $value;\n    }\n}",
        );
    }

    #[test]
    fn drops_a_parameter_beside_an_array_that_is_no_callable() {
        check(
            "<?php\nclass SomeClass\n{\n    public function run($method)\n    {\n        return [$method, $this->map(1, 2)];\n    }\n\n    private function map($value, $unused)\n    {\n        return $value;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run($method)\n    {\n        return [$method, $this->map(1)];\n    }\n\n    private function map($value)\n    {\n        return $value;\n    }\n}",
        );
    }

    #[test]
    fn skips_a_class_using_a_trait() {
        check(
            "<?php\nclass SomeClass\n{\n    use SomeTrait;\n\n    private function map($value, $unused)\n    {\n        return $value;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    use SomeTrait;\n\n    private function map($value, $unused)\n    {\n        return $value;\n    }\n}",
        );
    }

    #[test]
    fn drops_a_parameter_a_trait_of_the_file_does_not_need() {
        let source = |parameters: &str| {
            format!(
                "<?php\nnamespace App;\ntrait Formats\n{{\n    abstract private function format($value);\n    public function show()\n    {{\n        return $this->format(1);\n    }}\n}}\nfinal class SomeClass\n{{\n    use Formats;\n\n    private function map({parameters})\n    {{\n        return $value;\n    }}\n}}"
            )
        };
        check(&source("$value, $unused"), &source("$value"));
    }

    #[test]
    fn skips_a_method_a_trait_of_the_file_reaches() {
        let reaching = [
            "abstract private function map($value, $unused);",
            "public function run() { return $this->Map(1, 2); }",
            "public function run() { return array_map([$this, 'map'], [1], [2]); }",
            "public function run($name) { return $this->$name(1, 2); }",
            "use Other;",
        ];
        for member in reaching {
            let source = format!(
                "<?php\ntrait Formats\n{{\n    {member}\n}}\nfinal class SomeClass\n{{\n    use Formats;\n\n    private function map($value, $unused)\n    {{\n        return $value;\n    }}\n}}"
            );
            check(&source, &source);
        }
    }

    #[test]
    fn skips_an_argument_with_side_effects() {
        check(
            "<?php\nclass SomeClass\n{\n    public function run()\n    {\n        return $this->map(1, $this->load());\n    }\n\n    private function map($value, $unused)\n    {\n        return $value;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run()\n    {\n        return $this->map(1, $this->load());\n    }\n\n    private function map($value, $unused)\n    {\n        return $value;\n    }\n}",
        );
    }

    #[test]
    fn skips_a_promoted_parameter_of_a_private_constructor() {
        check(
            "<?php\nclass SomeClass\n{\n    private function __construct(private $value)\n    {\n    }\n}",
            "<?php\nclass SomeClass\n{\n    private function __construct(private $value)\n    {\n    }\n}",
        );
    }

    #[test]
    fn skips_a_parameter_an_included_file_may_read() {
        let source = r#"<?php
final class SkipInclude
{
    public function run(array $config): void
    {
        $this->load($config);
    }

    private function load(&$config): void
    {
        include __DIR__ . '/config.php';
    }
}"#;
        check(source, source);
    }

    #[test]
    fn skips_a_parameter_a_required_file_may_read() {
        let source = r#"<?php
final class SkipRequire
{
    public function run(): bool
    {
        return $this->authorize('location', ['id' => 5]);
    }

    private function authorize(string $type, array $vars): bool
    {
        $auth = false;
        require __DIR__ . '/' . $type . '/auth.php';

        return $auth;
    }
}"#;
        check(source, source);
    }

    #[test]
    fn skips_arguments_with_a_side_effect() {
        let source = r#"<?php
final class SkipArgWithSideEffect
{
    private int $position = 0;

    public function shift(array $queue)
    {
        while ($queue !== []) {
            $this->printLine('line', array_shift($queue));
        }
    }

    public function increment()
    {
        $this->printPosition('line', ++$this->position);

        return $this->position;
    }

    public function methodCall()
    {
        $this->printResult('line', $this->save());
    }

    private function printLine(string $name, $value)
    {
        echo $name;
    }

    private function printPosition(string $name, int $position)
    {
        echo $name;
    }

    private function printResult(string $name, bool $result)
    {
        echo $name;
    }

    private function save(): bool
    {
        return file_put_contents('data.txt', 'content') !== false;
    }
}"#;
        check(source, source);
    }

    #[test]
    fn skips_getters_with_a_side_effect_or_an_override() {
        let source = r#"<?php
class SkipGetterWithSideEffect
{
    private int $position = 0;

    public function run()
    {
        $this->printLine('line', $this->nextPosition());
        $this->printValue('line', $this->getPosition());
        $this->printObject('line', new SkipGetterWithSideEffectObject());
    }

    private function nextPosition(): int
    {
        return ++$this->position;
    }

    protected function getPosition(): int
    {
        return $this->position;
    }

    private function printLine(string $name, int $value)
    {
        echo $name;
    }

    private function printValue(string $name, int $value)
    {
        echo $name;
    }

    private function printObject(string $name, object $object)
    {
        echo $name;
    }
}

final class SkipGetterWithSideEffectObject
{
    public function __construct()
    {
        echo 'created';
    }
}"#;
        check(source, source);
    }

    #[test]
    fn drops_arguments_without_a_side_effect() {
        check(
            r#"<?php
final class ArgWithoutSideEffect
{
    private int $position = 0;

    public function getter()
    {
        $this->printLine('line', $this->getPosition());
    }

    public function closure()
    {
        $this->printCallback('line', fn () => $this->position = 5);
    }

    public function newWithoutConstructor()
    {
        $this->printObject('line', new \stdClass());
    }

    private function getPosition(): int
    {
        return $this->position;
    }

    private function printLine(string $name, int $value)
    {
        echo $name;
    }

    private function printCallback(string $name, callable $callback)
    {
        echo $name;
    }

    private function printObject(string $name, object $object)
    {
        echo $name;
    }
}"#,
            r#"<?php
final class ArgWithoutSideEffect
{
    private int $position = 0;

    public function getter()
    {
        $this->printLine('line');
    }

    public function closure()
    {
        $this->printCallback('line');
    }

    public function newWithoutConstructor()
    {
        $this->printObject('line');
    }

    private function getPosition(): int
    {
        return $this->position;
    }

    private function printLine(string $name)
    {
        echo $name;
    }

    private function printCallback(string $name)
    {
        echo $name;
    }

    private function printObject(string $name)
    {
        echo $name;
    }
}"#,
        );
    }

    #[test]
    fn drops_a_leading_parameter_beside_a_kept_argument_with_a_side_effect() {
        check(
            r#"<?php
final class LeadingParamWithSideEffectInKeptArg
{
    public function run(array $queue)
    {
        while ($queue !== []) {
            $this->printLine('line', array_shift($queue));
        }
    }

    private function printLine(string $name, $value)
    {
        echo $value;
    }
}"#,
            r#"<?php
final class LeadingParamWithSideEffectInKeptArg
{
    public function run(array $queue)
    {
        while ($queue !== []) {
            $this->printLine(array_shift($queue));
        }
    }

    private function printLine($value)
    {
        echo $value;
    }
}"#,
        );
    }

    #[test]
    fn drops_a_named_argument_in_the_position_of_its_parameter() {
        assert_rule(
            &RemoveUnusedPrivateMethodParam,
            "<?php\nclass Foo\n{\n    public function run(bool $param)\n    {\n        $this->isTrue(text: 'test', value: $param);\n    }\n\n    private function isTrue(string $text, $value = true)\n    {\n        return $text === 'test';\n    }\n}",
            "<?php\nclass Foo\n{\n    public function run(bool $param)\n    {\n        $this->isTrue(text: 'test');\n    }\n\n    private function isTrue(string $text)\n    {\n        return $text === 'test';\n    }\n}",
        );
    }

    #[test]
    fn keeps_named_arguments_in_another_order() {
        let source = "<?php\nclass Foo\n{\n    public function run(bool $param)\n    {\n        $this->isTrue(value: $param, text: 'test');\n    }\n\n    private function isTrue(string $text, $value = true)\n    {\n        return $text === 'test';\n    }\n}";
        assert_rule(&RemoveUnusedPrivateMethodParam, source, source);
    }
}
