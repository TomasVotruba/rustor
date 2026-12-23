//! Replaces array unpacking, which PHP 7.4 added, with `array_merge()`: each
//! run of plain items becomes an array argument, and a spread value is passed
//! as is when it is an array, through `iterator_to_array()` when it is an
//! object, or through an `is_array()` ternary.
//!
//! In a class constant, where no call may stand, a spread constant of the same
//! class is written out in place - and, with the project-wide signatures, a
//! public one of another class whose items read the same from here: literals,
//! constants no namespace declares and public class constants, their classes
//! fully qualified.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Arena, ExprArray, ExprArrayItem, IntoNode, Node, StmtClass};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{node_id, replace_expression, replace_with_parent, uses_variable};
use rustor_base::rule::internal::nativetype::{Kind, LazyResolver, Resolver};
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{clone, inspect, inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::sideeffect;
use rustor_base::rule::internal::snippet::{parse_expression, print};
use rustor_base::rule::internal::tokens;

/// The non-class property types, lowercased.
const SCALAR_TYPES: &[&str] = &[
    "iterable", "mixed", "string", "int", "float", "bool", "false", "true", "null", "callable",
];

/// Downgrades array unpacking.
#[derive(Default)]
pub struct DowngradeArraySpread {
    signatures: Option<Arc<Collector>>,
}

impl DowngradeArraySpread {
    pub fn new() -> Self {
        Self::default()
    }

    /// Also writes out a spread constant of another class.
    pub fn with_collector(signatures: Arc<Collector>) -> Self {
        DowngradeArraySpread {
            signatures: Some(signatures),
        }
    }
}

/// What a spread value is known to be.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SpreadKind {
    Array,
    Object,
    Unknown,
}

impl Rule for DowngradeArraySpread {
    fn name(&self) -> &'static str {
        "downgrade-array-spread"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["..."]
    }

    /// A spread call of unknown type lands in `$items` inside the ternary, so
    /// it runs once, unless the file already uses that variable. Any other
    /// spread value of unknown type that could do something when evaluated is
    /// left alone, as the ternary reads it twice, and so is a spread in a
    /// constant expression it cannot write out.
    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let constant_expressions = constant_expression_nodes(root);
        let mut changed = false;
        let mut classes = Vec::new();
        inspect(root, &mut |node| {
            if matches!(node, Node::StmtClass(_)) {
                classes.push(node_id(node));
            }
            true
        });
        for class_id in classes {
            inspect_mut(root, &mut |node| {
                if node_id(node) != class_id {
                    return true;
                }
                changed |= self.inline_class_constants(arena, node);
                false
            });
        }

        let items_name_taken = uses_variable(root, "$items");
        let mut decisions: HashMap<usize, Option<String>> = HashMap::new();
        let mut original = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let mut class_types = Vec::new();
            let mut class_of = HashMap::new();
            inspect(tree, &mut |node| {
                if let Node::StmtClass(class) = node {
                    class_types.push(declared_property_types(class));
                    let index = class_types.len() - 1;
                    inspect(node, &mut |child| {
                        class_of.insert(node_id(child), index);
                        true
                    });
                }
                true
            });
            let resolver = LazyResolver::new(tree);
            inspect(tree, &mut |node| {
                let Node::ExprArray(array) = node else {
                    return true;
                };
                let id = node_id(node);
                original.insert(id);
                if constant_expressions.contains(&id) || !has_unpack(array) {
                    return true;
                }
                let property_types = class_of.get(&id).map(|&index| &class_types[index]);
                let code = array_merge(array, items_name_taken, &|expr| {
                    spread_kind(expr, &resolver, property_types)
                });
                decisions.insert(id, code);
                true
            });
        }

        let blank = Resolver::default();
        replace_with_parent(root, &mut |node, parent| {
            let id = node_id(node);
            let Node::ExprArray(array) = node else {
                return None;
            };
            let code = if original.contains(&id) {
                decisions.get(&id).cloned().flatten()?
            } else {
                // a node a replacement brought in, which the resolver never saw
                if !has_unpack(array) {
                    return None;
                }
                array_merge(array, items_name_taken, &|expr| spread_kind(expr, &blank, None))?
            };
            let replacement = replace_expression(arena, &code, node, parent);
            changed |= replacement.is_some();
            replacement
        });
        changed
    }
}

impl DowngradeArraySpread {
    /// Writes out, in the class constants, each spread of a constant of the
    /// same class whose value is a list of unkeyed items, reporting whether it wrote any.
    fn inline_class_constants<'a>(&self, arena: &'a Arena, class: &mut Node<'a>) -> bool {
        let mut changed = false;
        let arrays = {
            let Node::StmtClass(declaration) = &*class else {
                return false;
            };
            constant_arrays(declaration)
        };
        for array_id in arrays {
            let mut from = 0;
            while let Some((index, inlined)) = self.next_inline(arena, class, array_id, from) {
                let Some(inlined) = inlined else {
                    from = index + 1;
                    continue;
                };
                from = index + inlined.len();
                splice(arena, class, array_id, index, inlined);
                changed = true;
            }
        }
        changed
    }

    /// The position of the next spread item of the array from the given one
    /// on, with the items to write in its place, none when it stays.
    fn next_inline<'a>(
        &self,
        arena: &'a Arena,
        class: &Node<'a>,
        array_id: usize,
        from: usize,
    ) -> Option<(usize, Option<Vec<Node<'a>>>)> {
        let Node::StmtClass(declaration) = class else {
            return None;
        };
        let mut found = None;
        inspect(class, &mut |node| {
            if found.is_none()
                && let Node::ExprArray(array) = node
                && node_id(node) == array_id
            {
                found = Some(&**array);
            }
            found.is_none()
        });
        let array = found?;
        let items = array.items.as_deref().unwrap_or_default();
        let (index, value) = items
            .iter()
            .enumerate()
            .skip(from)
            .find_map(|(index, item)| match item {
                Node::ExprArrayItem(item) if item.ellipsis_tkn.is_some() => Some((index, item.val.as_ref())),
                _ => None,
            })?;
        let Some(value) = value else {
            return Some((index, None));
        };
        let class_name = identifier_name(declaration.name.as_ref()).unwrap_or_default();
        let values = constant_values(declaration);
        let inlined = match own_constant(value, class_name, &values) {
            Some(source) => {
                if node_id(source) == array_id {
                    return Some((index, None));
                }
                let Node::ExprArray(source) = source else {
                    return Some((index, None));
                };
                unkeyed_items(arena, source)
            }
            None => self.foreign_items(arena, value, class),
        };
        Some((index, inlined))
    }

    /// The items of a public constant another class declares, or the class
    /// inherits, when each reads the same from the class at hand.
    fn foreign_items<'a>(&self, arena: &'a Arena, expr: &Node<'a>, class: &Node<'a>) -> Option<Vec<Node<'a>>> {
        let signatures = self.signatures.as_ref()?;
        let Node::ExprClassConstFetch(fetch) = expr else {
            return None;
        };
        let name = identifier_name(fetch.r#const.as_ref())?;
        let fetched_class = fetch.class.as_ref()?;
        let class_fqn = if print(fetched_class).eq_ignore_ascii_case("self") {
            resolved_name(class)
        } else {
            resolved_name(fetched_class)
        };
        if matches!(
            class_fqn.unwrap_or_default().to_lowercase().as_str(),
            "" | "static" | "parent"
        ) {
            return None;
        }
        let class_fqn = class_fqn?;
        let constant = signatures.class_constant(class_fqn, name)?;
        if constant.visibility != "public" || constant.items.is_empty() {
            return None;
        }
        for (reference_class, reference_constant) in &constant.class_references {
            if let Some(referenced) = signatures.class_constant(reference_class, reference_constant)
                && referenced.visibility != "public"
            {
                return None;
            }
        }
        if constant
            .unqualified_constants
            .iter()
            .any(|unqualified| signatures.declares_constant(unqualified))
        {
            return None;
        }
        let mut namespace = "";
        if let Some(own_fqn) = resolved_name(class)
            && let Some(separator) = own_fqn.rfind('\\')
            && separator > 0
        {
            namespace = own_fqn[..separator].strip_prefix('\\').unwrap_or(&own_fqn[..separator]);
        }

        let mut items = Vec::with_capacity(constant.items.len());
        for printed in &constant.items {
            if !namespace.is_empty()
                && !printed.contains(['\\', '\'', '"'])
                && signatures.declares_constant(&format!("{namespace}\\{printed}"))
            {
                return None;
            }
            let mut value = parse_expression(arena, printed)?;
            set_leading_trivia(arena, &mut value, tokens::whitespace(arena, " "));
            items.push(
                ExprArrayItem {
                    val: Some(value),
                    ..Default::default()
                }
                .node(arena),
            );
        }
        Some(items)
    }
}

/// The arrays with a spread item in the class constant values, in order.
fn constant_arrays(class: &StmtClass<'_>) -> Vec<usize> {
    let mut arrays = Vec::new();
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassConstList(list) = statement else {
            continue;
        };
        for constant in list.consts.iter().flatten() {
            let Node::StmtConstant(constant) = constant else {
                continue;
            };
            if let Some(expr) = &constant.expr {
                inspect(expr, &mut |node| {
                    if let Node::ExprArray(array) = node
                        && has_unpack(array)
                    {
                        arrays.push(node_id(node));
                    }
                    true
                });
            }
        }
    }
    arrays
}

/// The array value of each class constant, by name.
fn constant_values<'t, 'a>(class: &'t StmtClass<'a>) -> HashMap<&'a str, &'t Node<'a>> {
    let mut values = HashMap::new();
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassConstList(list) = statement else {
            continue;
        };
        for constant in list.consts.iter().flatten() {
            if let Node::StmtConstant(constant) = constant
                && let Some(value @ Node::ExprArray(_)) = &constant.expr
                && let Some(name) = identifier_name(constant.name.as_ref())
            {
                values.insert(name, value);
            }
        }
    }
    values
}

/// Puts the inlined items in place of the spread item at index.
fn splice<'a>(arena: &'a Arena, class: &mut Node<'a>, array_id: usize, index: usize, inlined: Vec<Node<'a>>) {
    let mut inlined = Some(inlined);
    inspect_mut(class, &mut |node| {
        if node_id(node) != array_id {
            return true;
        }
        let (Node::ExprArray(array), Some(inlined)) = (node, inlined.take()) else {
            return false;
        };
        let Some(items) = array.items.as_mut() else {
            return false;
        };
        let count = inlined.len();
        items.remove(index);
        for (offset, item) in inlined.into_iter().enumerate() {
            items.insert(index + offset, item);
        }
        let separators = array
            .separator_tkns
            .get_or_insert_with(|| php_parser::ast::Vec::new_in(arena));
        let at = index.min(separators.len());
        for _ in 1..count {
            separators.insert(at, tokens::char_token(arena, b','));
        }
        false
    });
}

/// The array value of a `self::NAME` or `ClassName::NAME` fetch of a constant
/// the class declares.
fn own_constant<'t, 'a>(
    expr: &Node<'a>,
    class_name: &str,
    values: &HashMap<&'a str, &'t Node<'a>>,
) -> Option<&'t Node<'a>> {
    let Node::ExprClassConstFetch(fetch) = expr else {
        return None;
    };
    let name = identifier_name(fetch.r#const.as_ref())?;
    let class = print(fetch.class.as_ref()?).to_lowercase();
    if class != "self" && (class_name.is_empty() || !class.eq_ignore_ascii_case(class_name)) {
        return None;
    }
    values.get(name).copied()
}

/// Clones the items of an array of plain unkeyed values, each led by a single
/// space.
fn unkeyed_items<'a>(arena: &'a Arena, array: &ExprArray<'a>) -> Option<Vec<Node<'a>>> {
    let mut items = Vec::new();
    for item in array.items.iter().flatten() {
        let Node::ExprArrayItem(array_item) = item else {
            continue;
        };
        if array_item.val.is_none() {
            continue;
        }
        if array_item.key.is_some() || array_item.ellipsis_tkn.is_some() || array_item.ampersand_tkn.is_some() {
            return None;
        }
        let mut copy = clone(arena, item);
        if leading_token(&copy).is_some() {
            set_leading_trivia(arena, &mut copy, tokens::whitespace(arena, " "));
        }
        items.push(copy);
    }
    (!items.is_empty()).then_some(items)
}

fn has_unpack(array: &ExprArray<'_>) -> bool {
    array
        .items
        .iter()
        .flatten()
        .any(|item| matches!(item, Node::ExprArrayItem(item) if item.ellipsis_tkn.is_some()))
}

/// Prints the `array_merge()` call standing for the array.
fn array_merge(
    array: &ExprArray<'_>,
    items_name_taken: bool,
    kind_of: &dyn Fn(&Node<'_>) -> SpreadKind,
) -> Option<String> {
    let mut arguments: Vec<String> = Vec::new();
    let mut plain: Vec<String> = Vec::new();
    let flush = |arguments: &mut Vec<String>, plain: &mut Vec<String>| {
        if !plain.is_empty() {
            arguments.push(format!("[{}]", plain.join(", ")));
            plain.clear();
        }
    };
    for item in array.items.iter().flatten() {
        let Node::ExprArrayItem(array_item) = item else {
            return None;
        };
        if array_item.ampersand_tkn.is_some() {
            return None;
        }
        let Some(value) = &array_item.val else {
            continue;
        };
        if array_item.ellipsis_tkn.is_none() {
            plain.push(print(item));
            continue;
        }
        flush(&mut arguments, &mut plain);
        let printed = print(value);
        match kind_of(value) {
            SpreadKind::Array => arguments.push(printed),
            SpreadKind::Object => arguments.push(format!("iterator_to_array({printed})")),
            SpreadKind::Unknown => {
                if is_call(value) && !items_name_taken {
                    arguments.push(format!(
                        "is_array($items = {printed}) ? $items : iterator_to_array($items)"
                    ));
                    continue;
                }
                if !sideeffect::free(value) {
                    return None;
                }
                arguments.push(format!(
                    "is_array({printed}) ? {printed} : iterator_to_array({printed})"
                ));
            }
        }
    }
    flush(&mut arguments, &mut plain);
    Some(format!("array_merge({})", arguments.join(", ")))
}

fn is_call(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::ExprFunctionCall(_) | Node::ExprMethodCall(_) | Node::ExprNullsafeMethodCall(_) | Node::ExprStaticCall(_)
    )
}

/// Tells whether a spread value is an array, an object or unknown, from its
/// native type or the declared type of a `$this` property.
fn spread_kind(
    expr: &Node<'_>,
    resolver: &Resolver<'_, '_>,
    property_types: Option<&HashMap<String, String>>,
) -> SpreadKind {
    match resolver.kind(expr) {
        Kind::Array => return SpreadKind::Array,
        Kind::Object => return SpreadKind::Object,
        _ => {}
    }
    let Node::ExprPropertyFetch(fetch) = expr else {
        return SpreadKind::Unknown;
    };
    if fetch.var.as_ref().map(variable_name) != Some("this") {
        return SpreadKind::Unknown;
    }
    let Some(Node::Identifier(identifier)) = &fetch.prop else {
        return SpreadKind::Unknown;
    };
    let type_text = property_types
        .and_then(|types| types.get(text(identifier.value)))
        .map_or("", String::as_str);
    if type_text == "array" {
        SpreadKind::Array
    } else if type_text.is_empty() || type_text.contains(['?', '|', '&']) || SCALAR_TYPES.contains(&type_text) {
        SpreadKind::Unknown
    } else {
        SpreadKind::Object
    }
}

/// Maps each property of a class to its declared type, lowercased for the
/// built-in ones.
fn declared_property_types(class: &StmtClass<'_>) -> HashMap<String, String> {
    let mut types = HashMap::new();
    for statement in class.stmts.iter().flatten() {
        let Node::StmtPropertyList(list) = statement else {
            continue;
        };
        let Some(declared_type) = &list.r#type else {
            continue;
        };
        let mut type_text: String = print(declared_type).split_whitespace().collect();
        let lowered = type_text.to_lowercase();
        if SCALAR_TYPES.contains(&lowered.as_str()) || lowered == "array" {
            type_text = lowered;
        }
        for property in list.props.iter().flatten() {
            if let Node::StmtProperty(property) = property {
                let name = property.var.as_ref().map(variable_name).unwrap_or_default();
                types.insert(name.to_string(), type_text.clone());
            }
        }
    }
    types
}

/// The nodes of constant expressions, where a function call cannot stand, by
/// node id.
fn constant_expression_nodes(root: &Node<'_>) -> HashSet<usize> {
    let mut marked = HashSet::new();
    let mark = |node: Option<&Node<'_>>, marked: &mut HashSet<usize>| {
        if let Some(node) = node {
            inspect(node, &mut |child| {
                marked.insert(node_id(child));
                true
            });
        }
    };
    inspect(root, &mut |node| {
        match node {
            Node::StmtClassConstList(_) | Node::StmtConstList(_) | Node::AttributeGroup(_) => {
                mark(Some(node), &mut marked);
                return false;
            }
            Node::StmtProperty(property) => mark(property.expr.as_ref(), &mut marked),
            Node::Parameter(parameter) => mark(parameter.default_value.as_ref(), &mut marked),
            Node::StmtStaticVar(variable) => mark(variable.expr.as_ref(), &mut marked),
            Node::StmtEnumCase(case) => mark(case.expr.as_ref(), &mut marked),
            _ => {}
        }
        true
    });
    marked
}

/// The name of a variable, without its `$`; empty for anything else.
fn variable_name<'a>(node: &Node<'a>) -> &'a str {
    let Node::ExprVariable(variable) = node else {
        return "";
    };
    let name = identifier_name(variable.name.as_ref()).unwrap_or_default();
    name.strip_prefix('$').unwrap_or(name)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::version::Version;

    use super::DowngradeArraySpread;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::{apply_and_print_as, assert_rule_as, with_root};

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeArraySpread::new(), Version::new(8, 4), source, expected);
    }

    #[test]
    fn merges_a_known_array() {
        check(
            "<?php
function run()
{
    $parts = ['apple', 'pear'];
    $fruits = ['banana', 'orange', ...$parts, 'watermelon'];
}",
            "<?php
function run()
{
    $parts = ['apple', 'pear'];
    $fruits = array_merge(['banana', 'orange'], $parts, ['watermelon']);
}",
        );
    }

    #[test]
    fn converts_an_object_with_iterator_to_array() {
        check(
            "<?php
function run(Traversable $parts)
{
    return [...$parts, ...new ArrayIterator([1])];
}",
            "<?php
function run(Traversable $parts)
{
    return array_merge(iterator_to_array($parts), iterator_to_array(new ArrayIterator([1])));
}",
        );
    }

    #[test]
    fn checks_a_value_of_unknown_type() {
        check(
            "<?php
function run($parts)
{
    return [null, ...$parts];
}",
            "<?php
function run($parts)
{
    return array_merge([null], is_array($parts) ? $parts : iterator_to_array($parts));
}",
        );
    }

    #[test]
    fn writes_out_a_constant_of_the_same_class() {
        check(
            "<?php
class Tokens
{
    private const END = [')', [T_STRING]];
    private const ALL = ['(', ...self::END, '|'];
}",
            "<?php
class Tokens
{
    private const END = [')', [T_STRING]];
    private const ALL = ['(', ')', [T_STRING], '|'];
}",
        );
    }

    #[test]
    fn checks_a_call_of_unknown_type_through_a_variable_so_it_runs_once() {
        check(
            "<?php
$fruits = ['banana', ...$this->getFruits()];",
            "<?php
$fruits = array_merge(['banana'], is_array($items = $this->getFruits()) ? $items : iterator_to_array($items));",
        );
    }

    #[test]
    fn leaves_a_call_of_unknown_type_alone_when_the_file_uses_items() {
        let source = "<?php
$items = [];
$fruits = ['banana', ...$this->getFruits()];";
        check(source, source);
    }

    #[test]
    fn leaves_a_constant_of_another_class_alone() {
        let source = "<?php
class Tokens
{
    private const ALL = ['(', ...Other::END];
}";
        check(source, source);
    }

    #[test]
    fn writes_out_a_constant_of_another_class_with_signatures() {
        let source = r"<?php
namespace Other {
    const LOCAL = 'local';
    class Tokens
    {
        public const TOKEN = 'token';
        private const HIDDEN = 'hidden';
    }
    class Lists
    {
        public const ITEMS = ['a', Tokens::TOKEN, PHP_EOL];
        public const PRIVATE_REFERENCE = [Tokens::HIDDEN];
        public const NAMESPACED = [LOCAL];
        public const RELATIVE = [self::ITEMS];
        private const OWN = ['b'];
    }
}

namespace App {
    use Other\Lists;

    final class Consumer extends Lists
    {
        private const FROM_OTHER = ['x', ...Lists::ITEMS];
        private const INHERITED = ['y', ...Consumer::ITEMS];
        private const PRIVATE_REFERENCE = [...Lists::PRIVATE_REFERENCE];
        private const NAMESPACED = [...Lists::NAMESPACED];
        private const RELATIVE = [...Lists::RELATIVE];
        private const OWN = [...Lists::OWN];
    }
}";
        let mut signatures = Collector::new();
        with_root(source, |_, root| signatures.collect(root));
        let rule = DowngradeArraySpread::with_collector(Arc::new(signatures));
        let actual = apply_and_print_as(&rule, source, Version::new(8, 4));
        for expected in [
            r"FROM_OTHER = ['x', 'a', \Other\Tokens::TOKEN, PHP_EOL];",
            r"INHERITED = ['y', 'a', \Other\Tokens::TOKEN, PHP_EOL];",
            "PRIVATE_REFERENCE = [...Lists::PRIVATE_REFERENCE];",
            "NAMESPACED = [...Lists::NAMESPACED];",
            "RELATIVE = [...Lists::RELATIVE];",
            "OWN = [...Lists::OWN];",
        ] {
            assert!(actual.contains(expected), "expected {expected:?} in:\n{actual}");
        }
    }
}
