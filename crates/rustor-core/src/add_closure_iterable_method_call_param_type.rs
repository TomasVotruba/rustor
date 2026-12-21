//! Types the untyped parameters of a closure passed to a method called on an
//! iterable parameter, when the parameter's `@param Collection<TKey, TValue>`
//! docblock gives the key and value types and the called method's
//! `@param callable(TValue, TKey) $callback` maps the closure's parameters onto
//! them.
//!
//! Like Rector, both docblocks are trusted. The called method is read from the
//! scanned files and the class must be Traversable. Only int, string, float,
//! bool and known class names are written, and the parameter must be read only
//! through method calls. Requires PHP 7.0+.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, Argument, ExprMethodCall, Node, Parameter};
use php_parser::token::Token;
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::{Collector, Method};
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{self, TagLine};
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::methodparam;
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, identifier_name};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::variablescope::{count_variable, has_hidden_access};

const TRAVERSABLE_INTERFACES: &[&str] = &["Traversable", "Iterator", "IteratorAggregate"];

/// Types closure parameters from an iterable parameter's generic docblock.
#[derive(Default)]
pub struct AddClosureIterableMethodCallParamType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
    collector: Option<Arc<Collector>>,
}

impl AddClosureIterableMethodCallParamType {
    /// Reads the called methods from the collector; the registry tells which
    /// classes exist.
    pub fn with_collector(
        php_version: Option<Version>,
        class_registry: Option<Arc<Registry>>,
        collector: Arc<Collector>,
    ) -> Self {
        AddClosureIterableMethodCallParamType {
            php_version,
            class_registry,
            collector: Some(collector),
        }
    }
}

impl Rule for AddClosureIterableMethodCallParamType {
    fn name(&self) -> &'static str {
        "add-closure-iterable-method-call-param-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["@param"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let Some(collector) = &self.collector else {
            return false;
        };
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let typer = ClosureTyper {
            collector,
            class_registry: self.class_registry.as_deref(),
            imports: docclass::collect(root),
        };
        let mut decisions = Decisions::new();
        inspect(root, &mut |node| {
            match node {
                Node::StmtClassMethod(method) => {
                    if let Some(Node::StmtStmtList(list)) = &method.stmt {
                        typer.type_function(
                            docblock::method_leading_token(method),
                            method.params.as_deref().unwrap_or_default(),
                            list.stmts.as_deref().unwrap_or_default(),
                            &mut decisions,
                        );
                    }
                }
                Node::StmtFunction(function) => typer.type_function(
                    docblock::function_leading_token(function),
                    function.params.as_deref().unwrap_or_default(),
                    function.stmts.as_deref().unwrap_or_default(),
                    &mut decisions,
                ),
                _ => {}
            }
            true
        });
        if decisions.is_empty() {
            return false;
        }

        inspect_mut(root, &mut |node| {
            if let Node::Parameter(parameter) = node
                && let Some(type_name) = decisions.get(&(std::ptr::from_ref::<Parameter<'a>>(parameter) as usize))
            {
                add_type(context.arena, parameter, type_name);
            }
            true
        });
        true
    }
}

/// Parameter address -> the type to declare.
type Decisions = HashMap<usize, String>;

/// The key and value types a parameter's docblock gives; the key is empty for a
/// single generic argument.
struct IterableTypes {
    class_name: String,
    key_type: String,
    value_type: String,
}

struct ClosureTyper<'r> {
    collector: &'r Collector,
    class_registry: Option<&'r Registry>,
    imports: Imports,
}

impl ClosureTyper<'_> {
    fn type_function(
        &self,
        carrier: Option<&Token<'_>>,
        parameters: &[Node<'_>],
        body: &[Node<'_>],
        decisions: &mut Decisions,
    ) {
        let Some((_, comment)) = docblock::doc_comment(carrier) else {
            return;
        };
        if body.iter().any(has_hidden_access) {
            return;
        }
        for line in comment.split('\n') {
            let Some(tag) = docblock::parse_tag_line(line) else {
                continue;
            };
            if tag.name != "@param" || tag.variable.is_empty() {
                continue;
            }
            let Some(types) = self.iterable_types(&tag, parameters) else {
                continue;
            };
            let Some(calls) = calls_on(body, &tag.variable) else {
                continue;
            };
            for call in calls {
                self.type_call(call, &types, decisions);
            }
        }
    }

    /// Reads `Class<TKey, TValue>` off the tag, when it documents a by-value
    /// parameter natively typed by that same Traversable class.
    fn iterable_types(&self, tag: &TagLine, parameters: &[Node<'_>]) -> Option<IterableTypes> {
        let (base, arguments) = generic_arguments(&tag.r#type)?;
        if arguments.len() > 2 {
            return None;
        }
        let parameter = parameters.iter().find_map(|parameter| match parameter {
            Node::Parameter(parameter) if variable_name(parameter.var.as_ref()) == tag.variable => Some(parameter),
            _ => None,
        })?;
        if parameter.default_value.is_some() || parameter.ampersand_tkn.is_some() || parameter.variadic_tkn.is_some() {
            return None;
        }
        let type_node = parameter.r#type.as_ref()?;
        if !matches!(type_node, Node::Name(_) | Node::NameFullyQualified(_)) {
            return None;
        }
        let class_name = resolved_name(type_node).unwrap_or_default();
        let documented_name = self.imports.resolve(base)?;
        if class_name.is_empty()
            || !class_name
                .strip_prefix('\\')
                .unwrap_or(class_name)
                .eq_ignore_ascii_case(&documented_name)
            || !self.is_traversable(class_name)
        {
            return None;
        }

        let mut types = IterableTypes {
            class_name: class_name.to_string(),
            key_type: String::new(),
            value_type: String::new(),
        };
        if let Some(value) = arguments.last() {
            types.value_type = self.writable_type(value).unwrap_or_default();
        }
        if arguments.len() == 2 {
            types.key_type = self.writable_type(arguments[0]).unwrap_or_default();
        }
        (!types.value_type.is_empty() || !types.key_type.is_empty()).then_some(types)
    }

    fn is_traversable(&self, class_name: &str) -> bool {
        TRAVERSABLE_INTERFACES
            .iter()
            .any(|interface_name| self.collector.is_subtype_of(class_name, interface_name))
    }

    /// The native spelling of a documented type: a scalar, or a known class as a
    /// fully qualified name.
    fn writable_type(&self, documented: &str) -> Option<String> {
        let lowered = documented.to_lowercase();
        if matches!(lowered.as_str(), "int" | "string" | "float" | "bool") {
            return Some(lowered);
        }
        let class_name = self.imports.resolve(documented)?;
        let known = self.imports.known(&class_name, None)
            || self
                .class_registry
                .is_some_and(|registry| registry.is_unique(&class_name));
        known.then(|| format!("\\{class_name}"))
    }

    /// Types the closures the call passes where the called method's docblock maps
    /// their parameters to the iterable's value or key.
    fn type_call(&self, call: &ExprMethodCall<'_>, types: &IterableTypes, decisions: &mut Decisions) {
        let Some(method_name) = identifier_name(call.method.as_ref()) else {
            return;
        };
        let Some(method) = self.collector.method(&types.class_name, method_name) else {
            return;
        };
        if method.callable_doc.is_empty() {
            return;
        }
        for (index, argument) in call.args.iter().flatten().enumerate() {
            let Node::Argument(argument) = argument else {
                return;
            };
            if argument.variadic_tkn.is_some() {
                return;
            }
            let Some(Node::ExprClosure(closure)) = &argument.expr else {
                continue;
            };
            let Some(parameter_name) = called_parameter_name(method, argument, index) else {
                continue;
            };
            let Some(callable_arguments) = callable_signature(&method.callable_doc, &parameter_name) else {
                continue;
            };
            for (position, parameter) in closure.params.iter().flatten().enumerate() {
                let Some(callable_argument) = callable_arguments.get(position) else {
                    break;
                };
                let Node::Parameter(parameter) = parameter else {
                    continue;
                };
                if !methodparam::is_typeable(parameter) {
                    continue;
                }
                let type_name = match *callable_argument {
                    "TValue" => &types.value_type,
                    "TKey" => &types.key_type,
                    _ => continue,
                };
                if !type_name.is_empty() {
                    decisions.insert(std::ptr::from_ref(&**parameter) as usize, type_name.clone());
                }
            }
        }
    }
}

/// Names the called method's parameter the argument fills, `$` included.
fn called_parameter_name(method: &Method, argument: &Argument<'_>, index: usize) -> Option<String> {
    if argument.name.is_some() {
        return identifier_name(argument.name.as_ref()).map(|name| format!("${name}"));
    }
    method.params.get(index).map(|parameter| format!("${}", parameter.name))
}

fn add_type<'a>(arena: &'a Arena, parameter: &mut Parameter<'a>, type_name: &str) {
    if !type_name.starts_with('\\') {
        methodparam::add_type(arena, parameter, type_name);
        return;
    }
    let Some(Node::ExprVariable(variable)) = &mut parameter.var else {
        return;
    };
    let Some(Node::Identifier(name)) = &mut variable.name else {
        return;
    };
    let Some(name_token) = name.identifier_tkn else {
        return;
    };
    parameter.r#type = Some(fully_qualified_name(arena, type_name, name_token.free_floating));
    name.identifier_tkn = Some(tokens::with_trivia(arena, name_token, tokens::whitespace(arena, " ")));
}

/// The parameter types of the `callable(...)` or `Closure(...)` the method's
/// `@param` tag of the named parameter documents.
fn callable_signature<'c>(comment: &'c str, parameter_name: &str) -> Option<Vec<&'c str>> {
    for line in comment.split('\n') {
        let text = line.trim().trim_start_matches(['/', '*']).trim();
        let Some(rest) = text.strip_prefix("@param") else {
            continue;
        };
        let start = match (rest.find("callable("), rest.find("Closure(")) {
            (Some(callable), Some(closure)) => callable.min(closure),
            (start, None) | (None, start) => match start {
                Some(start) => start,
                None => continue,
            },
        };
        let Some(open) = rest[start..].find('(').map(|offset| start + offset) else {
            continue;
        };
        let Some(end) = matching_parenthesis(rest, open) else {
            continue;
        };
        if variable_after(&rest[end + 1..]) != parameter_name {
            continue;
        }
        let mut arguments = Vec::new();
        for argument in split_top_level(&rest[open + 1..end]) {
            arguments.push(argument.split_whitespace().next()?);
        }
        return Some(arguments);
    }
    None
}

/// The first `$variable` in the text.
fn variable_after(text: &str) -> &str {
    text.split_whitespace()
        .find(|field| field.starts_with('$'))
        .unwrap_or_default()
}

fn matching_parenthesis(text: &str, open: usize) -> Option<usize> {
    let mut depth = 0;
    for (index, byte) in text.bytes().enumerate().skip(open) {
        match byte {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

/// Splits `Class<A, B>` into the class and its arguments.
fn generic_arguments(type_text: &str) -> Option<(&str, Vec<&str>)> {
    let open = type_text.find('<')?;
    if open == 0 || !type_text.ends_with('>') {
        return None;
    }
    let arguments: Vec<&str> = split_top_level(&type_text[open + 1..type_text.len() - 1])
        .into_iter()
        .map(str::trim)
        .collect();
    if arguments.iter().any(|argument| argument.is_empty()) {
        return None;
    }
    Some((&type_text[..open], arguments))
}

/// Splits on the commas outside brackets.
fn split_top_level(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0;
    let mut start = 0;
    for (index, character) in text.char_indices() {
        match character {
            '<' | '{' | '(' | '[' => depth += 1,
            '>' | '}' | ')' | ']' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(&text[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    if !text[start..].trim().is_empty() || !parts.is_empty() {
        parts.push(&text[start..]);
    }
    parts
}

/// The method calls made on the variable in the body's own scope, arrow
/// functions included, when every mention of the variable anywhere in the body
/// is the receiver of one.
fn calls_on<'t, 'a>(body: &'t [Node<'a>], name: &str) -> Option<Vec<&'t ExprMethodCall<'a>>> {
    let mut calls = Vec::new();
    let mut receivers = 0;
    for statement in body {
        inspect(statement, &mut |node| {
            match node {
                Node::ExprClosure(_) | Node::StmtFunction(_) | Node::StmtClass(_) => return false,
                Node::ExprMethodCall(call) if variable_name(call.var.as_ref()) == name => {
                    receivers += 1;
                    calls.push(&**call);
                }
                Node::ExprNullsafeMethodCall(call) if variable_name(call.var.as_ref()) == name => receivers += 1,
                _ => {}
            }
            true
        });
    }
    let mentions: usize = body.iter().map(|statement| count_variable(statement, name)).sum();
    (!calls.is_empty() && receivers == mentions).then_some(calls)
}

fn variable_name<'t>(node: Option<&Node<'t>>) -> &'t str {
    match node {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()).unwrap_or_default(),
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::{Config, parse};

    use super::AddClosureIterableMethodCallParamType;
    use rustor_base::classresolver::Registry;
    use rustor_base::classsignature::Collector;
    use rustor_base::rector::FileContext;
    use rustor_base::testing::{apply_and_print, assert_rule};

    const COLLECTION: &str = r"<?php
namespace Source;

final class Collection implements \Iterator
{
    /**
     * @param  callable(TValue, TKey): TMapValue|string  $callback
     */
    public function map(callable|string $callback)
    {
        return $this;
    }

    /**
     * @param  Closure(TKey): bool  $callback
     */
    public function filterKeys($first, $callback)
    {
        return $this;
    }

    public function each(callable $callback)
    {
        return $this;
    }
}

final class Item
{
}

final class Plain
{
    /**
     * @param  callable(TValue, TKey): mixed  $callback
     */
    public function map(callable $callback)
    {
        return $this;
    }
}
";

    fn rule(php_version: Version) -> AddClosureIterableMethodCallParamType {
        let arena = Arena::new();
        let config = Config {
            version: Some(Version::new(8, 4)),
        };
        let mut root = parse(&arena, COLLECTION.as_bytes(), config)
            .expect("supported version")
            .root
            .expect("root node");
        FileContext::new(&arena, &mut root);
        let mut collector = Collector::new();
        collector.collect(&root);
        let mut class_registry = Registry::new();
        class_registry.collect(&root);
        AddClosureIterableMethodCallParamType::with_collector(
            Some(php_version),
            Some(Arc::new(class_registry)),
            Arc::new(collector),
        )
    }

    fn method(doc_type: &str, native_type: &str, body: &str) -> String {
        format!(
            "<?php\nnamespace App;\n\nuse Source\\Collection;\nuse Source\\Plain;\nuse Source\\Item;\n\nclass Runner\n{{\n    /**\n     * @param {doc_type} $collection\n     */\n    public function run({native_type} $collection)\n    {{\n        {body}\n    }}\n}}"
        )
    }

    #[test]
    fn types_closure_parameters() {
        let cases = [
            (
                "types value and key from the generic docblock",
                method(
                    "Collection<int, string>",
                    "Collection",
                    "return $collection->map(function ($item, $key) {\n            return $item . $key;\n        });",
                ),
                method(
                    "Collection<int, string>",
                    "Collection",
                    "return $collection->map(function (string $item, int $key) {\n            return $item . $key;\n        });",
                ),
            ),
            (
                "types a closure passed as a named argument",
                method(
                    "Collection<int, string>",
                    "Collection",
                    "return $collection->map(callback: function ($item, $key) {\n            return $item;\n        });",
                ),
                method(
                    "Collection<int, string>",
                    "Collection",
                    "return $collection->map(callback: function (string $item, int $key) {\n            return $item;\n        });",
                ),
            ),
            (
                "types a class value as fully qualified name",
                method(
                    "Collection<string, Item>",
                    "Collection",
                    "return $collection->map(function ($item) {\n            return $item;\n        });",
                ),
                method(
                    "Collection<string, Item>",
                    "Collection",
                    "return $collection->map(function (\\Source\\Item $item) {\n            return $item;\n        });",
                ),
            ),
            (
                "types the key of a Closure signature in a later position",
                method(
                    "Collection<int, string>",
                    "Collection",
                    "return $collection->filterKeys(1, function ($key) {\n            return true;\n        });",
                ),
                method(
                    "Collection<int, string>",
                    "Collection",
                    "return $collection->filterKeys(1, function (int $key) {\n            return true;\n        });",
                ),
            ),
            (
                "reads a single generic argument as the value",
                method(
                    "Collection<string>",
                    "Collection",
                    "return $collection->map(function ($item, $key) {\n            return $item;\n        });",
                ),
                method(
                    "Collection<string>",
                    "Collection",
                    "return $collection->map(function (string $item, $key) {\n            return $item;\n        });",
                ),
            ),
            (
                "keeps a closure parameter already typed",
                method(
                    "Collection<int, string>",
                    "Collection",
                    "return $collection->map(function (mixed $item, $key) {\n            return $item;\n        });",
                ),
                method(
                    "Collection<int, string>",
                    "Collection",
                    "return $collection->map(function (mixed $item, int $key) {\n            return $item;\n        });",
                ),
            ),
            (
                "skips a docblock without generic arguments",
                method(
                    "Collection",
                    "Collection",
                    "return $collection->map(function ($item, $key) {\n            return $item;\n        });",
                ),
                method(
                    "Collection",
                    "Collection",
                    "return $collection->map(function ($item, $key) {\n            return $item;\n        });",
                ),
            ),
            (
                "skips a method without a callable signature",
                method(
                    "Collection<int, string>",
                    "Collection",
                    "return $collection->each(function ($item) {\n            return $item;\n        });",
                ),
                method(
                    "Collection<int, string>",
                    "Collection",
                    "return $collection->each(function ($item) {\n            return $item;\n        });",
                ),
            ),
            (
                "skips a type that cannot be written natively",
                method(
                    "Collection<int, array<string>>",
                    "Collection",
                    "return $collection->map(function ($item, $key) {\n            return $item;\n        });",
                ),
                method(
                    "Collection<int, array<string>>",
                    "Collection",
                    "return $collection->map(function ($item, int $key) {\n            return $item;\n        });",
                ),
            ),
            (
                "skips a class that is not traversable",
                method(
                    "Plain<int, string>",
                    "Plain",
                    "return $collection->map(function ($item, $key) {\n            return $item;\n        });",
                ),
                method(
                    "Plain<int, string>",
                    "Plain",
                    "return $collection->map(function ($item, $key) {\n            return $item;\n        });",
                ),
            ),
            (
                "skips a docblock class differing from the native type",
                method(
                    "Plain<int, string>",
                    "Collection",
                    "return $collection->map(function ($item, $key) {\n            return $item;\n        });",
                ),
                method(
                    "Plain<int, string>",
                    "Collection",
                    "return $collection->map(function ($item, $key) {\n            return $item;\n        });",
                ),
            ),
            (
                "skips a reassigned variable",
                method(
                    "Collection<int, string>",
                    "Collection",
                    "$collection = $collection->map(function ($item, $key) {\n            return $item;\n        });",
                ),
                method(
                    "Collection<int, string>",
                    "Collection",
                    "$collection = $collection->map(function ($item, $key) {\n            return $item;\n        });",
                ),
            ),
        ];
        let rule = rule(Version::new(8, 0));
        for (name, source, expected) in cases {
            assert_eq!(apply_and_print(&rule, &source), expected, "{name}");
        }
    }

    #[test]
    fn skips_below_php_70() {
        let source = method(
            "Collection<int, string>",
            "Collection",
            "return $collection->map(function ($item, $key) {\n            return $item;\n        });",
        );
        assert_rule(&rule(Version::new(5, 6)), &source, &source);
    }
}
