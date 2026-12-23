//! Adds a generalized `@return` array tag to a method or function whose only return is an array literal:
//! `return ['hey' => 'now'];` makes it `@return array<string, string>`.
//!
//! The literal is typed as PHPStan types it and generalized the way Rector prints it. A value is read only
//! from a literal, `true`/`false`/`null`, an unwritten parameter, a `$this->name` read of a property declared
//! or promoted with one scalar or class type, a variable a top-level `$name = <value>;` before the return
//! assigns, or `array_filter()` of such an array. An array whose values each reference a class, a returned
//! `[]` (unless a bare `@return array` turns into `mixed[]`), a precise `@return` tag and a method an ancestor
//! declares - or one whose ancestors cannot be proven - are left alone.

mod array_type;
mod generalizer;
mod php_type;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass, StmtClassMethod, StmtFunction, StmtReturn};
use php_parser::token::Token;
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use self::array_type::{ArrayEntry, ValueType, array_value, constant_type, generalize, literal_value};
use self::php_type::{Constant, PhpType};
use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::arraydoc;
use rustor_base::rule::internal::docblock::{self, doc_comment, parse_tag_line};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::methodreturn::{
    always_returns, collect_returns, contains_yield, file_registry, is_written, scalar_parameter_types, type_text,
};
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::variablescope::{count_variable, has_hidden_access};

/// Adds the `@return` array tag of a returned array literal.
#[derive(Default)]
pub struct AddArrayReturnTagFromDirectArray {
    class_registry: Option<Arc<Registry>>,
}

impl AddArrayReturnTagFromDirectArray {
    pub fn new() -> Self {
        AddArrayReturnTagFromDirectArray::default()
    }

    /// Resolves parent classes and interfaces against project-wide data, so a method declared by an ancestor
    /// in another file is seen.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        AddArrayReturnTagFromDirectArray {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for AddArrayReturnTagFromDirectArray {
    fn name(&self) -> &'static str {
        "add-array-return-tag-from-direct-array"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let tags = {
            let root: &Node<'a> = root;
            let file_wide;
            let class_registry = match self.class_registry.as_deref() {
                Some(class_registry) => class_registry,
                None => {
                    file_wide = file_registry(root);
                    &file_wide
                }
            };
            let guard = AncestorGuard {
                class_registry,
                interface_methods: collect_interface_methods(root),
            };
            collect_tags(root, &guard)
        };
        if tags.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            let (key, carrier) = match node {
                Node::StmtFunction(function) => (
                    std::ptr::from_ref::<StmtFunction<'a>>(function) as usize,
                    docblock::function_leading_token_mut(function),
                ),
                Node::StmtClassMethod(method) => (
                    std::ptr::from_ref::<StmtClassMethod<'a>>(method) as usize,
                    docblock::method_leading_token_mut(method),
                ),
                _ => return true,
            };
            if let Some(type_text) = tags.get(&key) {
                arraydoc::set_tag_type(context.arena, carrier, "@return", "", type_text);
            }
            true
        });
        true
    }
}

/// The `@return` type to write, keyed by the address of the function or method.
fn collect_tags(root: &Node<'_>, guard: &AncestorGuard<'_>) -> HashMap<usize, String> {
    let mut tags = HashMap::new();
    inspect(root, &mut |node| {
        match node {
            Node::StmtFunction(function) => {
                let body = function.stmts.as_deref().unwrap_or_default();
                let params = function.params.as_deref().unwrap_or_default();
                if let Some(type_text) = return_tag(docblock::function_leading_token(function), params, body, None) {
                    tags.insert(std::ptr::from_ref(&**function) as usize, type_text);
                }
            }
            Node::StmtClass(class) => {
                let property_types = declared_property_types(class);
                for method in methods(class.stmts.as_deref()) {
                    if guard.class_allows(class, method) {
                        let this_properties = (!has_modifier(method, "static")).then_some(&property_types);
                        method_tag(method, this_properties, &mut tags);
                    }
                }
            }
            Node::StmtTrait(declaration) => {
                for method in methods(declaration.stmts.as_deref()) {
                    if has_modifier(method, "private") {
                        method_tag(method, None, &mut tags);
                    }
                }
            }
            Node::StmtEnum(declaration) => {
                let implements = declaration.implements.as_deref().unwrap_or_default();
                for method in methods(declaration.stmts.as_deref()) {
                    if has_modifier(method, "private") || implements.is_empty() {
                        method_tag(method, None, &mut tags);
                    }
                }
            }
            _ => {}
        }
        true
    });
    tags
}

fn methods<'t, 'a>(statements: Option<&'t [Node<'a>]>) -> impl Iterator<Item = &'t StmtClassMethod<'a>> {
    statements
        .unwrap_or_default()
        .iter()
        .filter_map(|statement| match statement {
            Node::StmtClassMethod(method) => Some(&**method),
            _ => None,
        })
}

fn method_tag(
    method: &StmtClassMethod<'_>,
    this_properties: Option<&HashMap<String, String>>,
    tags: &mut HashMap<usize, String>,
) {
    let Some(Node::StmtStmtList(body)) = &method.stmt else {
        return;
    };
    let body = body.stmts.as_deref().unwrap_or_default();
    let params = method.params.as_deref().unwrap_or_default();
    if let Some(type_text) = return_tag(docblock::method_leading_token(method), params, body, this_properties) {
        tags.insert(std::ptr::from_ref(method) as usize, type_text);
    }
}

/// Maps each property the class declares with a single class or scalar type, nullable or not, to that type
/// as PHPStan prints it: a class fully qualified, a nullable one joined with null.
fn declared_property_types(class: &StmtClass<'_>) -> HashMap<String, String> {
    let mut types = HashMap::new();
    for statement in class.stmts.as_deref().unwrap_or_default() {
        if let Node::StmtClassMethod(method) = statement {
            add_promoted_property_types(method, &mut types);
            continue;
        }
        let Node::StmtPropertyList(property_list) = statement else {
            continue;
        };
        let Some(type_text) = property_list.r#type.as_ref().and_then(property_type_text) else {
            continue;
        };
        for property in property_list.props.as_deref().unwrap_or_default() {
            let Node::StmtProperty(property) = property else {
                continue;
            };
            if let Some(Node::ExprVariable(variable)) = &property.var
                && let Some(name) = identifier_name(variable.name.as_ref())
            {
                types.insert(name.trim_start_matches('$').to_string(), type_text.clone());
            }
        }
    }
    types
}

/// Adds the typed properties a constructor promotes.
fn add_promoted_property_types(method: &StmtClassMethod<'_>, types: &mut HashMap<String, String>) {
    if !identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("__construct")) {
        return;
    }
    for parameter in method.params.as_deref().unwrap_or_default() {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        if parameter.modifiers.as_deref().unwrap_or_default().is_empty() {
            continue;
        }
        let Some(type_text) = parameter.r#type.as_ref().and_then(property_type_text) else {
            continue;
        };
        if let Some(Node::ExprVariable(variable)) = &parameter.var
            && let Some(name) = identifier_name(variable.name.as_ref())
        {
            types.insert(name.trim_start_matches('$').to_string(), type_text);
        }
    }
}

fn property_type_text(type_node: &Node<'_>) -> Option<String> {
    let (type_node, suffix) = match type_node {
        Node::Nullable(nullable) => (nullable.expr.as_ref()?, "|null"),
        _ => (type_node, ""),
    };
    match type_node {
        Node::Identifier(identifier) => {
            let lowered = text(identifier.value).to_lowercase();
            matches!(lowered.as_str(), "int" | "float" | "string" | "bool").then(|| format!("{lowered}{suffix}"))
        }
        Node::Name(_) | Node::NameFullyQualified(_) => {
            let lowered = type_text(type_node)?.to_lowercase();
            match lowered.as_str() {
                "int" | "float" | "string" | "bool" => return Some(format!("{lowered}{suffix}")),
                "self" | "static" | "parent" | "array" | "iterable" | "object" | "mixed" | "callable" | "null"
                | "false" | "true" => return None,
                _ => {}
            }
            let resolved = resolved_name(type_node)?;
            Some(format!("\\{}{suffix}", resolved.trim_start_matches('\\')))
        }
        _ => None,
    }
}

/// Keeps a method whose parent class or interface declares it, so the new tag never contradicts an inherited
/// `@return`.
struct AncestorGuard<'r> {
    class_registry: &'r Registry,
    interface_methods: HashMap<String, HashSet<String>>,
}

/// Maps each interface declared in root to its lowercased method names.
fn collect_interface_methods(root: &Node<'_>) -> HashMap<String, HashSet<String>> {
    let mut interface_methods = HashMap::new();
    inspect(root, &mut |node| {
        let Node::StmtInterface(declaration) = node else {
            return true;
        };
        let Some(interface_fqn) = attributes_resolved_name(&declaration.attributes) else {
            return true;
        };
        let names = methods(declaration.stmts.as_deref())
            .filter_map(|method| identifier_name(method.name.as_ref()))
            .map(str::to_lowercase)
            .collect();
        interface_methods.insert(interface_fqn.to_string(), names);
        true
    });
    interface_methods
}

impl AncestorGuard<'_> {
    fn class_allows(&self, class: &StmtClass<'_>, method: &StmtClassMethod<'_>) -> bool {
        let Some(method_name) = identifier_name(method.name.as_ref()) else {
            return false;
        };
        // an unprovable ancestor cannot hold a same-named method a private one would clash with, so only a
        // proven declaration blocks it
        let private = has_modifier(method, "private");
        let implements = class.implements.as_deref().unwrap_or_default();

        if class.name.is_none() {
            return private || (class.extends.is_none() && implements.is_empty());
        }
        let Some(class_fqn) = attributes_resolved_name(&class.attributes) else {
            return false;
        };

        if let Some(extends) = &class.extends {
            let Some(parent_fqn) = resolved_name(extends) else {
                return private;
            };
            let (found, resolvable) = self.class_registry.inherits_visible_method(parent_fqn, method_name);
            if found || (!resolvable && !private) {
                return false;
            }
        }

        // the registry keeps no interface methods, so only an interface declared in this file can be proven
        // not to declare the method
        for interface_fqn in self.class_registry.interfaces_of(class_fqn) {
            let Some(interface_methods) = self.interface_methods.get(&interface_fqn) else {
                if !private {
                    return false;
                }
                continue;
            };
            if interface_methods.contains(&method_name.to_lowercase()) {
                return false;
            }
        }
        true
    }
}

fn return_tag<'t, 'a>(
    carrier: Option<&'t Token<'a>>,
    params: &'t [Node<'a>],
    body: &'t [Node<'a>],
    this_properties: Option<&'t HashMap<String, String>>,
) -> Option<String> {
    let carrier = carrier?;
    let return_tag = current_return_type(carrier);
    if return_tag.as_deref().is_some_and(is_useful_return_type) {
        return None;
    }

    let returns: Vec<&StmtReturn<'a>> = body.iter().flat_map(collect_returns).collect();
    let [only_return] = returns.as_slice() else {
        return None;
    };
    if !body.last().is_some_and(always_returns) || body.iter().any(contains_yield) {
        return None;
    }
    let Some(Node::ExprArray(array)) = &only_return.expr else {
        return None;
    };

    if is_empty_array(array.items.as_deref().unwrap_or_default()) {
        // a bare `@return array` over `return []` reads better as mixed[]
        return (return_tag.as_deref() == Some("array")).then(|| "mixed[]".to_string());
    }

    let mut resolver = LeafResolver {
        body,
        locals: None,
        carrier,
        params,
        this_properties,
    };
    resolver.collect_locals(only_return);
    let value = array_value(array, &|expr| resolver.resolve(expr))?;
    // Rector leaves an array whose values each reference a class to the shared-interface rule
    let class_count = referenced_class_count(&value);
    if class_count > 0 && class_count == value.entries.len() {
        return None;
    }
    generalize(&value)
}

/// Counts the class names an array value mentions at any depth, each mention once, as PHPStan's
/// getReferencedClasses() lists them.
fn referenced_class_count(value: &ValueType) -> usize {
    if !value.is_array {
        return value.scalar.split('|').filter(|part| part.starts_with('\\')).count();
    }
    value
        .entries
        .iter()
        .map(|entry| referenced_class_count(&entry.value))
        .sum()
}

fn is_empty_array(items: &[Node<'_>]) -> bool {
    items
        .iter()
        .all(|item| matches!(item, Node::ExprArrayItem(item) if item.val.is_none() && item.key.is_none()))
}

/// The type of the docblock's first `@return` tag.
fn current_return_type(carrier: &Token<'_>) -> Option<String> {
    let (_, comment) = doc_comment(Some(carrier))?;
    comment
        .split('\n')
        .filter_map(parse_tag_line)
        .find(|tag| tag.name == "@return")
        .map(|tag| tag.r#type)
}

fn is_useful_return_type(type_text: &str) -> bool {
    !matches!(type_text, "array" | "mixed" | "iterable" | "mixed[]")
}

/// Types the values array_value does not read itself.
struct LeafResolver<'t, 'a> {
    body: &'t [Node<'a>],
    /// The variables assigned before the return, each with its value or none when it is not known; none
    /// when the return is not a top-level statement.
    locals: Option<HashMap<String, Option<ValueType>>>,
    carrier: &'t Token<'a>,
    params: &'t [Node<'a>],
    this_properties: Option<&'t HashMap<String, String>>,
}

impl<'a> LeafResolver<'_, 'a> {
    fn resolve(&self, expr: &Node<'_>) -> Option<ValueType> {
        match expr {
            Node::ExprConstFetch(fetch) => {
                let name = type_text(fetch.r#const.as_ref()?)?;
                let lowered = name.trim_start_matches('\\').to_lowercase();
                matches!(lowered.as_str(), "true" | "false" | "null").then(|| ValueType::constant(&lowered, &lowered))
            }
            Node::ExprVariable(variable) => {
                if let Some(name) = identifier_name(variable.name.as_ref())
                    && let Some(local) = self.locals.as_ref().and_then(|locals| locals.get(name))
                {
                    return local.clone();
                }
                self.parameter_value(identifier_name(variable.name.as_ref())?)
            }
            Node::ExprPropertyFetch(fetch) => {
                let Some(Node::ExprVariable(object)) = &fetch.var else {
                    return None;
                };
                if identifier_name(object.name.as_ref()) != Some("$this") {
                    return None;
                }
                let name = identifier_name(fetch.prop.as_ref())?;
                Some(ValueType::scalar(self.this_properties?.get(name)?))
            }
            Node::ExprFunctionCall(_) => {
                let call = funccall::named(expr, "array_filter", 1)?;
                let Some([Node::Argument(argument)]) = call.args.as_deref() else {
                    return None;
                };
                let filtered = literal_value(argument.expr.as_ref()?, &|expr| self.resolve(expr))?;
                if !filtered.is_array {
                    return None;
                }
                filter_array(&filtered)
            }
            _ => None,
        }
    }

    /// Reads the variables the statements before a top-level return assign one after another:
    /// `$name = <value>;` holds the value, until a later statement mentions the variable any other way.
    fn collect_locals(&mut self, return_statement: &StmtReturn<'a>) {
        self.locals = Some(HashMap::new());
        for statement in self.body {
            if matches!(statement, Node::StmtReturn(own) if std::ptr::eq(&**own, return_statement)) {
                return;
            }
            if has_hidden_access(statement) {
                break;
            }
            let assignment = plain_assignment(statement);
            if let Some((name, assigned)) = assignment
                && let Some(value) = literal_value(assigned, &|expr| self.resolve(expr))
            {
                if let Some(locals) = self.locals.as_mut() {
                    locals.insert(name.to_string(), Some(value));
                }
                continue;
            }
            let Some(locals) = self.locals.as_mut() else {
                break;
            };
            // a value not read may pass a variable by reference
            for (local_name, local) in locals.iter_mut() {
                if count_variable(statement, local_name) > 0 {
                    *local = None;
                }
            }
            if let Some((name, _)) = assignment {
                locals.insert(name.to_string(), None);
            }
        }
        // the return is not a top-level statement, so no local is known
        self.locals = None;
    }

    /// Types a parameter the body never rebinds: a scalar type keeps it, an untyped parameter without a
    /// `@param` tag is mixed.
    fn parameter_value(&self, name: &str) -> Option<ValueType> {
        if self.body.iter().any(|statement| is_written(statement, name)) || self.is_documented(name) {
            return None;
        }
        for parameter_node in self.params {
            let Node::Parameter(parameter) = parameter_node else {
                continue;
            };
            let Some(Node::ExprVariable(variable)) = &parameter.var else {
                continue;
            };
            if identifier_name(variable.name.as_ref()) != Some(name) {
                continue;
            }
            if parameter.variadic_tkn.is_some() || parameter.ampersand_tkn.is_some() {
                return None;
            }
            if parameter.r#type.is_none() {
                return Some(ValueType::scalar("mixed"));
            }
            let scalar_type = scalar_parameter_types(Some(std::slice::from_ref(parameter_node))).remove(name)?;
            return Some(ValueType::scalar(&scalar_type));
        }
        None
    }

    fn is_documented(&self, name: &str) -> bool {
        let Some((_, comment)) = doc_comment(Some(self.carrier)) else {
            return false;
        };
        comment
            .split('\n')
            .filter_map(parse_tag_line)
            .any(|tag| tag.name == "@param" && tag.variable_name() == name)
    }
}

fn plain_assignment<'t, 'a>(statement: &'t Node<'a>) -> Option<(&'a str, &'t Node<'a>)> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = &expression.expr else {
        return None;
    };
    let Some(Node::ExprVariable(variable)) = &assign.var else {
        return None;
    };
    let name = identifier_name(variable.name.as_ref())?;
    if name == "$this" {
        return None;
    }
    Some((name, assign.expr.as_ref()?))
}

/// Types `array_filter($array)`: an entry that is always falsy goes, one that may be falsy turns optional and
/// keeps its truthy part.
fn filter_array(array: &ValueType) -> Option<ValueType> {
    let mut entries = Vec::new();
    for entry in &array.entries {
        let (value, optional) = truthy_value(&entry.value)?;
        if let Some(value) = value {
            entries.push(ArrayEntry {
                key: entry.key.clone(),
                int_key: entry.int_key,
                optional: entry.optional || optional,
                value,
            });
        }
    }
    Some(ValueType::array(entries))
}

/// The truthy part of a value and whether it may be falsy; a value always falsy has no truthy part. None when
/// it cannot be told.
fn truthy_value(value: &ValueType) -> Option<(Option<ValueType>, bool)> {
    if value.is_array {
        if value.entries.iter().any(|entry| !entry.optional) {
            return Some((Some(value.clone()), false));
        }
        if value.entries.is_empty() {
            return Some((None, false));
        }
        return None;
    }
    if value.constant {
        let constant = constant_type(&value.scalar, &value.literal)?;
        return Some(((!is_falsy(&constant)).then(|| value.clone()), false));
    }

    let mut parts = Vec::new();
    let mut optional = false;
    for part in value.scalar.split('|') {
        match part {
            "mixed" => return None,
            "null" | "false" => optional = true,
            "bool" => {
                optional = true;
                parts.push("true");
            }
            "int" | "float" | "string" => {
                optional = true;
                parts.push(part);
            }
            _ => parts.push(part),
        }
    }
    if parts.is_empty() {
        return Some((None, false));
    }
    Some((Some(ValueType::scalar(&parts.join("|"))), optional))
}

fn is_falsy(constant: &PhpType) -> bool {
    match constant {
        PhpType::Null => true,
        PhpType::Constant(Constant::Int(value)) => *value == 0,
        PhpType::Constant(Constant::Float(value)) => *value == 0.0,
        PhpType::Constant(Constant::String(value)) => value.is_empty() || value == "0",
        PhpType::Constant(Constant::Bool(value)) => !value,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn method(docblock: &str, returned: &str) -> String {
        format!(
            "<?php\nfinal class SomeClass\n{{\n    {docblock}public function getItems($value): array\n    {{\n        return {returned};\n    }}\n}}"
        )
    }

    #[test]
    fn apply() {
        let cases = [
            (
                "string keys and values",
                "",
                "['key' => 'value']",
                "array<string, string>",
            ),
            (
                "implicit keys of keyed arrays",
                "",
                "[['key1' => 100, 'key2' => '-25.5%'], ['key3' => 'Yes', 'key4' => 200]]",
                "array<int, array<string, int|string>>",
            ),
            (
                "true and false merge to bool",
                "",
                "['first' => [true], 'second' => [false]]",
                "array<string, array<int, bool>>",
            ),
            (
                "scalar union",
                "",
                "['a' => 123, 'b' => '456.7', 'c' => 89.0, 'd' => -42]",
                "array<string, float|int|string>",
            ),
            (
                "sole nested array",
                "",
                "['key' => ['id' => 1, 'name' => '111'], 'other' => ['id' => 1, 'name' => '111']]",
                "array<string, array<string, int|string>>",
            ),
            (
                "nesting stops at three levels",
                "",
                "['a' => ['b' => ['c' => ['d' => ['e' => 'John']]]]]",
                "array<string, array<string, array<string, array<string, mixed>>>>",
            ),
            (
                "union with nested array and null",
                "",
                "['a' => 'x', 'b' => ['c' => null, 'd' => ['e' => 'ABC']], 'f' => null]",
                "array<string, array<string, array<string, string>|null>|string|null>",
            ),
            (
                "keyed arrays with partly scalar items merge",
                "",
                "['other' => false, 'context' => ['id' => 1, 'data' => ['foo' => 'bar']], 'values' => ['name' => '111', 'age' => 1]]",
                "array<string, array<string, array<string, string>|int|string>|bool>",
            ),
            (
                "lists print as item arrays",
                "",
                "['a' => 1, 'b' => [1, 2], 'c' => ['x', 'y']]",
                "array<string, int[]|string[]|int>",
            ),
            (
                "untyped parameter is mixed",
                "",
                "['key' => ['subkey' => $value]]",
                "array<string, array<string, mixed>>",
            ),
            (
                "bare array tag over empty array becomes mixed[]",
                "/**\n     * @return array\n     */\n    ",
                "[]",
                "mixed[]",
            ),
            (
                "overrides a bare array tag",
                "/**\n     * @return array\n     */\n    ",
                "['a' => 1]",
                "array<string, int>",
            ),
            (
                "lists of item arrays print each item as an array",
                "",
                "['a' => [false, 1, ['x', 'y']], 'b' => [['z'], 3, ['x', 'y']]]",
                "array<string, string[][]|bool[]|int[]>",
            ),
            (
                "long union with a scalar collapses to mixed",
                "",
                "['a' => 'b', 'c' => [['d' => ['e' => 1.5, 'f' => 'g'], 'h' => [['i' => true]], 'j' => [], 'k' => ['l' => null]]]]",
                "array<string, mixed>",
            ),
            (
                "long union of arrays keeps the shared structure",
                "",
                "['a' => ['b' => ['c' => 1, 'd' => 'x']], 'e' => ['f' => ['g' => 1.5, 'h' => true]], 'i' => ['j' => ['k' => [1, 2], 'l' => null]], 'm' => ['n' => ['o' => 'p']], 'q' => ['r' => ['s' => [['t' => 1]]]]]",
                "array<string, array<string, array<string, mixed>>>",
            ),
            (
                "empty nested array is never[]",
                "",
                "['a' => [], 'b' => 'x']",
                "array<string, never[]|string>",
            ),
            ("skips an empty array", "", "[]", ""),
            (
                "skips a precise return tag",
                "/**\n     * @return array<string, int|string>\n     */\n    ",
                "['key' => 'value']",
                "",
            ),
            ("skips a property fetch value", "", "['key' => $this->value]", ""),
            (
                "arrays whose keys nest merge",
                "",
                "['a' => [1], 'b' => [1, 2]]",
                "array<string, array<int, int>>",
            ),
        ];
        for (name, docblock, returned, return_type) in cases {
            let source = method(docblock, returned);
            let expected = if return_type.is_empty() {
                source.clone()
            } else {
                method(&format!("/**\n     * @return {return_type}\n     */\n    "), returned)
            };
            let actual = rustor_base::testing::apply_and_print(&AddArrayReturnTagFromDirectArray::new(), &source);
            assert_eq!(actual, expected, "{name}");
        }
    }

    #[test]
    fn skips_overridden_method() {
        let source = "<?php
interface SomeInterface
{
    public function getCodes(): iterable;
}

abstract class SomeBase
{
    abstract public function getMethods(): iterable;
}

final class SomeChild extends SomeBase implements SomeInterface
{
    public function getCodes(): iterable
    {
        return [200, 201];
    }

    public function getMethods(): iterable
    {
        return ['GET', 'POST'];
    }
}";
        assert_rule(&AddArrayReturnTagFromDirectArray::new(), source, source);
    }

    #[test]
    fn reads_local_variables() {
        let source = "<?php
final class SomeClass
{
    public function __construct(
        private ?string $name = null,
        private ?int $count = null,
    ) {
    }

    public function toPayload(): array
    {
        $urls = ['first', 'second'];
        $params = ['name' => $this->name, 'count' => $this->count];
        $params = array_filter($params);

        return ['urls' => $urls, 'params' => $params];
    }

    public function sorted(): array
    {
        $urls = ['first', 'second'];
        sort($urls);

        return ['urls' => $urls];
    }
}";
        let expected = "<?php
final class SomeClass
{
    public function __construct(
        private ?string $name = null,
        private ?int $count = null,
    ) {
    }

    /**
     * @return array<string, int[]|string[]>
     */
    public function toPayload(): array
    {
        $urls = ['first', 'second'];
        $params = ['name' => $this->name, 'count' => $this->count];
        $params = array_filter($params);

        return ['urls' => $urls, 'params' => $params];
    }

    public function sorted(): array
    {
        $urls = ['first', 'second'];
        sort($urls);

        return ['urls' => $urls];
    }
}";
        assert_rule(&AddArrayReturnTagFromDirectArray::new(), source, expected);
    }

    #[test]
    fn applies_to_function() {
        assert_rule(
            &AddArrayReturnTagFromDirectArray::new(),
            "<?php\nfunction run()\n{\n    return ['key' => 'value'];\n}",
            "<?php\n/**\n * @return array<string, string>\n */\nfunction run()\n{\n    return ['key' => 'value'];\n}",
        );
    }

    #[test]
    fn types_typed_property_value() {
        let source = "<?php
namespace App;

final class SomeClass
{
    private ?Item $item = null;

    public function toArray(): array
    {
        return ['count' => 100, 'item' => $this->item];
    }
}";
        let expected = "<?php
namespace App;

final class SomeClass
{
    private ?Item $item = null;

    /**
     * @return array<string, \\App\\Item|int|null>
     */
    public function toArray(): array
    {
        return ['count' => 100, 'item' => $this->item];
    }
}";
        assert_rule(&AddArrayReturnTagFromDirectArray::new(), source, expected);
    }
}
