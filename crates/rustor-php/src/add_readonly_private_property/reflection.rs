//! Collects, across files, what makes a property written out of the class's
//! sight: reflection lookups, bound closures, by-reference functions and
//! classes a serializer hydrates.

use std::collections::HashSet;

use php_parser::ast::Node;

use super::writes::{ClassMethods, ReferenceSites, scan_writes};
use php_parser::visitor::nsresolver::resolved_name;
use rustor_base::rule::internal::doctrine::last_name_part;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::inspect;

/// The properties written through reflection or a bound closure: of the class the call names with `X::class`, else
/// of any class by that name, which errs towards writable.
#[derive(Clone, Debug, Default)]
pub struct ReflectedProperties {
    by_name: HashSet<String>,
    /// `class::name`, the class lowercased without a leading `\`
    by_class: HashSet<String>,
}

impl ReflectedProperties {
    /// Whether the property of the class, or of an unknown class, may be written through reflection.
    pub fn writes(&self, class_fqn: Option<&str>, name: &str) -> bool {
        self.by_name.contains(name)
            || class_fqn.is_some_and(|class_fqn| self.by_class.contains(&class_key(class_fqn, name)))
    }

    fn insert(&mut self, class_fqn: Option<&str>, name: String) {
        match class_fqn {
            Some(class_fqn) => self.by_class.insert(class_key(class_fqn, &name)),
            None => self.by_name.insert(name),
        };
    }

    fn extend(&mut self, other: ReflectedProperties) {
        self.by_name.extend(other.by_name);
        self.by_class.extend(other.by_class);
    }
}

fn class_key(class_fqn: &str, name: &str) -> String {
    format!("{}::{name}", class_fqn.trim_start_matches('\\').to_lowercase())
}

/// Gathers the properties reached by `->getProperty('name')`, `new ReflectionProperty($class, 'name')` or written in
/// a closure bound to another scope, the lower-cased names of functions declaring a by-reference parameter, and the
/// classes passed as `X::class` to `denormalize()` or `deserialize()`.
#[derive(Debug, Default)]
pub struct ReflectionWriteCollector {
    reflected: ReflectedProperties,
    by_reference_functions: HashSet<String>,
    hydrated_classes: HashSet<String>,
}

impl ReflectionWriteCollector {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records every reflected property name, and every
    /// by-reference function, under root.
    pub fn collect(&mut self, root: &Node<'_>) {
        inspect(root, &mut |node| {
            match node {
                Node::StmtFunction(function) => {
                    let by_reference = function
                        .params
                        .iter()
                        .flatten()
                        .any(|parameter| matches!(parameter, Node::Parameter(parameter) if parameter.ampersand_tkn.is_some()));
                    if by_reference && let Some(name) = identifier_name(function.name.as_ref()) {
                        self.by_reference_functions.insert(name.to_lowercase());
                    }
                }
                Node::ExprMethodCall(call) => {
                    let arguments = call.args.as_deref().unwrap_or_default();
                    match identifier_name(call.method.as_ref()).map(str::to_lowercase).as_deref() {
                        Some("getproperty") => {
                            self.record_string_argument(reflected_class(call.var.as_ref()).as_deref(), arguments, 0);
                        }
                        Some("bindto") => {
                            let scope = class_argument(arguments.get(1));
                            self.record_closure_writes(scope.as_deref(), call.var.as_ref());
                        }
                        Some("call") => self.record_closure_writes(None, call.var.as_ref()),
                        Some("denormalize" | "deserialize") => self.record_hydrated_class(arguments.get(1)),
                        _ => {}
                    }
                }
                Node::ExprStaticCall(call)
                    if last_name_part(call.class.as_ref()) == "Closure"
                        && identifier_name(call.call.as_ref())
                            .is_some_and(|name| name.eq_ignore_ascii_case("bind")) =>
                {
                    let arguments = call.args.as_deref().unwrap_or_default();
                    if let Some(Node::Argument(argument)) = arguments.first() {
                        let scope = class_argument(arguments.get(2));
                        self.record_closure_writes(scope.as_deref(), argument.expr.as_ref());
                    }
                }
                Node::ExprNullsafeMethodCall(call) if identifier_name(call.method.as_ref()) == Some("getProperty") => {
                    let class_fqn = reflected_class(call.var.as_ref());
                    self.record_string_argument(class_fqn.as_deref(), call.args.as_deref().unwrap_or_default(), 0);
                }
                Node::ExprNew(new) if last_name_part(new.class.as_ref()) == "ReflectionProperty" => {
                    let arguments = new.args.as_deref().unwrap_or_default();
                    self.record_string_argument(class_argument(arguments.first()).as_deref(), arguments, 1);
                }
                _ => {}
            }
            true
        });
    }

    /// Folds in a collector of other files.
    pub fn merge(&mut self, other: ReflectionWriteCollector) {
        self.reflected.extend(other.reflected);
        self.by_reference_functions.extend(other.by_reference_functions);
        self.hydrated_classes.extend(other.hydrated_classes);
    }

    /// The properties written through reflection.
    pub fn reflected(&self) -> &ReflectedProperties {
        &self.reflected
    }

    /// The lower-cased short names of the functions declaring a by-reference
    /// parameter.
    pub fn by_reference_function_names(&self) -> &HashSet<String> {
        &self.by_reference_functions
    }

    /// The classes a serializer hydrates, by fully qualified name.
    pub fn hydrated_classes(&self) -> &HashSet<String> {
        &self.hydrated_classes
    }

    /// Records the properties a closure literal writes, as a bound closure may
    /// reach another class's private properties.
    fn record_closure_writes(&mut self, scope: Option<&str>, closure: Option<&Node<'_>>) {
        if let Some(Node::ExprBrackets(brackets)) = closure {
            return self.record_closure_writes(scope, brackets.expr.as_ref());
        }
        if let Some(closure @ (Node::ExprClosure(_) | Node::ExprArrowFunction(_))) = closure {
            let writes = scan_writes(closure, &ClassMethods::new(), &ReferenceSites::default());
            for name in writes.total.into_keys() {
                self.reflected.insert(scope, name);
            }
        }
    }

    /// Records the class of an `X::class` argument.
    fn record_hydrated_class(&mut self, argument: Option<&Node<'_>>) {
        if let Some(class_fqn) = class_argument(argument) {
            self.hydrated_classes.insert(class_fqn);
        }
    }

    /// Records the string literal argument at index, a property of the class.
    fn record_string_argument(&mut self, class_fqn: Option<&str>, arguments: &[Node<'_>], index: usize) {
        if let Some(Node::Argument(argument)) = arguments.get(index)
            && let Some(name) = string_literal_value(argument.expr.as_ref())
        {
            self.reflected.insert(class_fqn, name.to_string());
        }
    }
}

/// The class of an `X::class` argument, `self::class` and `static::class` left out.
fn class_argument(argument: Option<&Node<'_>>) -> Option<String> {
    let Some(Node::Argument(argument)) = argument else {
        return None;
    };
    let Some(Node::ExprClassConstFetch(fetch)) = argument.expr.as_ref() else {
        return None;
    };
    if identifier_name(fetch.r#const.as_ref()) != Some("class") {
        return None;
    }
    let class_fqn = fetch.class.as_ref().and_then(resolved_name)?;
    let short = class_fqn.trim_start_matches('\\');
    (!["self", "static", "parent"]
        .iter()
        .any(|keyword| short.eq_ignore_ascii_case(keyword)))
    .then(|| short.to_string())
}

/// The class a `getProperty()` call reflects: the `X::class` of a `new ReflectionClass(X::class)` it is called on.
fn reflected_class(var: Option<&Node<'_>>) -> Option<String> {
    match var? {
        Node::ExprBrackets(brackets) => reflected_class(brackets.expr.as_ref()),
        Node::ExprNew(new) if last_name_part(new.class.as_ref()) == "ReflectionClass" => {
            class_argument(new.args.as_deref().unwrap_or_default().first())
        }
        _ => None,
    }
}

/// The body of a single- or double-quoted string literal, quotes stripped.
fn string_literal_value<'a>(expr: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ScalarString(string)) = expr else {
        return None;
    };
    if string.minus_tkn.is_some() {
        return None;
    }
    let raw = match string.string_tkn {
        Some(token) => text(token.value),
        None => text(string.value),
    };
    let bytes = raw.as_bytes();
    if bytes.len() < 2 || bytes[0] != bytes[bytes.len() - 1] || (bytes[0] != b'\'' && bytes[0] != b'"') {
        return None;
    }
    Some(&raw[1..raw.len() - 1])
}
