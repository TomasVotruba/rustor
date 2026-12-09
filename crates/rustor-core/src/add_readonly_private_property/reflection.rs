//! Collects, across files, what makes a property written out of the class's
//! sight: reflection lookups, trait writes and by-reference functions.

use std::collections::HashSet;

use php_parser::ast::Node;

use super::writes::{ClassMethods, ReferenceSites, scan_writes};
use rustor_base::rule::internal::doctrine::last_name_part;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::inspect;

/// Gathers the property names reached by `->getProperty('name')` or
/// `new ReflectionProperty($class, 'name')`, the properties a trait body writes,
/// and the lower-cased names of functions declaring a by-reference parameter.
/// Names match by property name alone, which errs towards writable.
#[derive(Debug, Default)]
pub struct ReflectionWriteCollector {
    names: HashSet<String>,
    trait_written: HashSet<String>,
    by_reference_functions: HashSet<String>,
}

impl ReflectionWriteCollector {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records every reflected and trait-written property name, and every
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
                Node::StmtTrait(_) => {
                    let writes = scan_writes(node, &ClassMethods::new(), &ReferenceSites::default());
                    self.trait_written.extend(writes.total.into_keys());
                }
                Node::ExprMethodCall(call) if identifier_name(call.method.as_ref()) == Some("getProperty") => {
                    self.record_string_argument(call.args.as_deref().unwrap_or_default(), 0);
                }
                Node::ExprNullsafeMethodCall(call) if identifier_name(call.method.as_ref()) == Some("getProperty") => {
                    self.record_string_argument(call.args.as_deref().unwrap_or_default(), 0);
                }
                Node::ExprNew(new) if last_name_part(new.class.as_ref()) == "ReflectionProperty" => {
                    self.record_string_argument(new.args.as_deref().unwrap_or_default(), 1);
                }
                _ => {}
            }
            true
        });
    }

    /// Folds in a collector of other files.
    pub fn merge(&mut self, other: ReflectionWriteCollector) {
        self.names.extend(other.names);
        self.trait_written.extend(other.trait_written);
        self.by_reference_functions.extend(other.by_reference_functions);
    }

    /// The names written through reflection.
    pub fn names(&self) -> &HashSet<String> {
        &self.names
    }

    /// The properties some trait body writes.
    pub fn trait_written_names(&self) -> &HashSet<String> {
        &self.trait_written
    }

    /// The lower-cased short names of the functions declaring a by-reference
    /// parameter.
    pub fn by_reference_function_names(&self) -> &HashSet<String> {
        &self.by_reference_functions
    }

    /// Records the string literal argument at index.
    fn record_string_argument(&mut self, arguments: &[Node<'_>], index: usize) {
        if let Some(Node::Argument(argument)) = arguments.get(index)
            && let Some(name) = string_literal_value(argument.expr.as_ref())
        {
            self.names.insert(name.to_string());
        }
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
