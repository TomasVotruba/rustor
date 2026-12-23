//! Types returned calls of the native functions that give back what they replace in: a string for a string, and the
//! union the function declares for a subject PHPStan reads as `mixed`.

use crate::rule::internal::scope::{self, Scope};
use std::collections::HashMap;

use php_parser::ast::{ExprFunctionCall, Node, StmtClassMethod};

use super::classscope;
use super::flow::{Atom, TypeMap};
use super::funccall::single_name_part;
use super::methodreturn::{collect_returns, is_written, type_text};
use super::nativetype::{ByValue, Kind, Options, Resolver};
use super::nodeutil::{identifier_name, text};
use super::nodewalk::inspect;
use super::variablescope::has_hidden_access;
use super::{docblock, nativefunction};
use crate::classsignature::Collector;
use crate::rector::FileContext;

/// The type each method return of a replacing call has, when PHPStan reads its subject, docblocks included, as a
/// string or as `mixed`: `string`, or `?string` for the `preg_*()` functions, for a string; the declared union, as
/// `array|string`, for `mixed`. Keyed by the address of the returned expression.
pub fn returned_replacement_types<'a>(
    root: &Node<'a>,
    context: &FileContext<'a>,
    signatures: Option<&Collector>,
    types: Option<&TypeMap>,
) -> HashMap<usize, &'static str> {
    let mut found = HashMap::new();
    let resolver = Resolver::cached_with(root, context, ByValue::None, Options::STRICT_RETURNS);
    scope::walk(root, &mut |node, scope| {
        let Node::StmtClassMethod(method) = node else {
            return;
        };
        let Some(body) = &method.stmt else {
            return;
        };
        let statements = match body {
            Node::StmtStmtList(list) => list.stmts.as_deref().unwrap_or_default(),
            _ => &[],
        };
        let subjects = Subjects {
            method,
            body,
            statements,
            resolver: &resolver,
            signatures,
            types,
            scope,
            hidden_access: has_hidden_access(body),
        };
        for return_node in collect_returns(body) {
            let Some(expr) = &return_node.expr else {
                continue;
            };
            let at = statements
                .iter()
                .position(|statement| matches!(statement, Node::StmtReturn(own) if std::ptr::eq(&**own, return_node)));
            if let Some(type_name) = subjects.replacement_type(expr, at) {
                found.insert(std::ptr::from_ref(expr).addr(), type_name);
            }
        }
    });
    found
}

/// What PHPStan reads a subject as.
#[derive(Clone, Copy, PartialEq)]
enum Subject {
    String,
    Mixed,
}

struct Subjects<'s, 't, 'a> {
    method: &'t StmtClassMethod<'a>,
    body: &'t Node<'a>,
    /// The top-level statements of the body.
    statements: &'t [Node<'a>],
    resolver: &'s Resolver<'t, 'a>,
    signatures: Option<&'s Collector>,
    types: Option<&'s TypeMap>,
    scope: &'s Scope<'t, 'a>,
    hidden_access: bool,
}

impl Subjects<'_, '_, '_> {
    /// The type of a replacing call; `at` is the index of the top-level statement holding it, if any.
    fn replacement_type(&self, expr: &Node<'_>, at: Option<usize>) -> Option<&'static str> {
        let Node::ExprFunctionCall(call) = expr else {
            return None;
        };
        let (subject_index, string_type, mixed_type) = replacing_function(call)?;
        let arguments = call.args.as_deref().unwrap_or_default();
        let positional = arguments.iter().all(|argument| {
            matches!(argument, Node::Argument(argument)
                if argument.name.is_none() && argument.variadic_tkn.is_none() && argument.placeholder_tkn.is_none())
        });
        let Some(Node::Argument(subject)) = arguments.get(subject_index) else {
            return None;
        };
        if !positional {
            return None;
        }
        Some(match self.subject(subject.expr.as_ref()?, at)? {
            Subject::String => string_type,
            Subject::Mixed => mixed_type,
        })
    }

    fn subject(&self, expr: &Node<'_>, at: Option<usize>) -> Option<Subject> {
        if matches!(expr, Node::ExprBinaryConcat(_))
            || self.resolver.kind(expr) == Kind::String
            || self.resolver.nullable_kind(expr) == Kind::String
            || nativefunction::call_return_type(expr) == Some("string")
        {
            return Some(Subject::String);
        }
        match expr {
            Node::ExprBrackets(brackets) => self.subject(brackets.expr.as_ref()?, at),
            // a replacing call on a `mixed` subject gives a union PHPStan reads differently
            Node::ExprFunctionCall(_) => {
                matches!(self.replacement_type(expr, at)?, "string" | "?string").then_some(Subject::String)
            }
            Node::ExprMethodCall(call) => {
                let is_this = matches!(&call.var, Some(Node::ExprVariable(variable))
                    if identifier_name(variable.name.as_ref()) == Some("$this"));
                let name = identifier_name(call.method.as_ref())?;
                is_this.then(|| self.method_return(&self.scope.class_name, name))?
            }
            Node::ExprStaticCall(call) => {
                let Some(Node::Name(_)) = &call.class else {
                    return None;
                };
                let class = text(single_name_part(call.class.as_ref())?.value).to_ascii_lowercase();
                let class_name = match class.as_str() {
                    "self" | "static" => &self.scope.class_name,
                    "parent" => &self.scope.parent_name,
                    _ => return None,
                };
                self.method_return(class_name, identifier_name(call.call.as_ref())?)
            }
            Node::ExprVariable(variable) => self.variable(expr, identifier_name(variable.name.as_ref())?, at),
            _ => None,
        }
    }

    /// A local holds what the flow pass proves, or else what its last write before the top-level statement
    /// left it, when no statement in between writes it or passes it to a call, which may take it by reference.
    fn variable(&self, expr: &Node<'_>, name: &str, at: Option<usize>) -> Option<Subject> {
        if self.types.and_then(|types| types.get(expr)).is_some_and(|known| {
            known.atoms().contains(&Atom::String)
                && known
                    .atoms()
                    .iter()
                    .all(|atom| matches!(atom, Atom::String | Atom::Null))
        }) {
            return Some(Subject::String);
        }
        if self.hidden_access {
            return None;
        }
        if !is_written(self.body, name) {
            return self.parameter(name);
        }
        let at = at?;
        for (index, statement) in self.statements[..at].iter().enumerate().rev() {
            if let Node::StmtExpression(statement) = statement
                && let Some(Node::ExprAssign(assign)) = &statement.expr
                && matches!(&assign.var, Some(Node::ExprVariable(variable))
                    if identifier_name(variable.name.as_ref()) == Some(name))
            {
                let value = assign.expr.as_ref()?;
                return if is_written(value, name) {
                    None
                } else {
                    self.subject(value, Some(index))
                };
            }
            if is_written(statement, name) || is_passed(statement, name) {
                return None;
            }
        }
        self.parameter(name)
    }

    /// What a parameter holds before any write: its native type, its own or an overridden method's `@param` type,
    /// or `mixed` for an untyped one nothing up the hierarchy types.
    fn parameter(&self, name: &str) -> Option<Subject> {
        let (position, parameter) =
            self.method
                .params
                .iter()
                .flatten()
                .enumerate()
                .find_map(|(position, parameter)| match parameter {
                    Node::Parameter(parameter)
                        if matches!(&parameter.var, Some(Node::ExprVariable(variable))
                    if identifier_name(variable.name.as_ref()) == Some(name)) =>
                    {
                        Some((position, parameter))
                    }
                    _ => None,
                })?;
        if parameter.variadic_tkn.is_some() {
            return None;
        }
        if let Some(declared) = &parameter.r#type {
            return type_subject(&type_text(declared)?);
        }
        if let Some((_, comment)) = docblock::doc_comment(docblock::method_leading_token(self.method))
            && let Some(tag) = docblock::parse(comment)
                .params
                .iter()
                .find(|tag| tag.name.trim_start_matches('$') == name.trim_start_matches('$'))
        {
            return type_subject(&tag.r#type);
        }
        // an overridden method types the parameter at the same position
        let method_name = identifier_name(self.method.name.as_ref())?;
        let (ancestors, complete) = self.class()?.ancestor_methods(&self.scope.class_name, method_name);
        for ancestor in &ancestors {
            let Some(inherited) = ancestor.method.params.get(position) else {
                continue;
            };
            if !inherited.r#type.source.is_empty() {
                return type_subject(&inherited.r#type.source);
            }
            if !inherited.doc_type.is_empty() {
                return type_subject(&inherited.doc_type);
            }
        }
        complete.then_some(Subject::Mixed)
    }

    /// What a method of the class returns, by its own or else an inherited `@return` or native type; `mixed`
    /// when nothing up its hierarchy declares one.
    fn method_return(&self, class_name: &str, method_name: &str) -> Option<Subject> {
        let signatures = self.class()?;
        if class_name.is_empty() {
            return None;
        }
        let own = signatures.declared_method(class_name, method_name)?;
        let (ancestors, complete) = signatures.ancestor_methods(class_name, method_name);
        let inherited = ancestors.iter().map(|ancestor| ancestor.method);
        let chain = std::iter::once(own).chain(inherited.filter(|method| !std::ptr::eq(*method, own)));
        for method in chain {
            if !method.doc_return_type.is_empty() {
                return type_subject(&method.doc_return_type);
            }
            if !method.return_type.source.is_empty() {
                return type_subject(&method.return_type.source);
            }
        }
        complete.then_some(Subject::Mixed)
    }

    /// The signatures, inside a class only.
    fn class(&self) -> Option<&Collector> {
        (self.scope.kind == classscope::Kind::Class).then_some(self.signatures?)
    }
}

/// Whether the variable is passed to a call.
fn is_passed(node: &Node<'_>, name: &str) -> bool {
    let mut found = false;
    inspect(node, &mut |node| {
        if let Node::Argument(argument) = node
            && let Some(Node::ExprVariable(variable)) = &argument.expr
            && identifier_name(variable.name.as_ref()) == Some(name)
        {
            found = true;
        }
        !found
    });
    found
}

/// The position of the subject, the type a string subject gives and the one a `mixed` subject gives.
fn replacing_function(call: &ExprFunctionCall<'_>) -> Option<(usize, &'static str, &'static str)> {
    let name = text(single_name_part(call.function.as_ref())?.value).to_ascii_lowercase();
    Some(match name.as_str() {
        "str_replace" | "str_ireplace" => (2, "string", "array|string"),
        "strtr" => (0, "string", "string"),
        "substr_replace" => (0, "string", "string|array"),
        "preg_replace" | "preg_replace_callback" => (2, "?string", "array|string|null"),
        _ => return None,
    })
}

/// A string, alone or with null, or `mixed`.
fn type_subject(type_text: &str) -> Option<Subject> {
    let lowered = type_text.trim().to_ascii_lowercase();
    if lowered == "mixed" {
        return Some(Subject::Mixed);
    }
    let members: Vec<&str> = lowered.trim_start_matches('?').split('|').map(str::trim).collect();
    (members.contains(&"string") && members.iter().all(|member| matches!(*member, "string" | "null")))
        .then_some(Subject::String)
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Node;

    use super::returned_replacement_types;
    use crate::classsignature::Collector;
    use crate::rector::FileContext;
    use crate::rule::internal::nodewalk::inspect;
    use crate::testing::with_root;

    fn returned_type(parameter: &str, docblock: &str, body: &str) -> Option<&'static str> {
        let source = format!(
            "<?php\nclass A\n{{\n    {docblock}\n    public function run({parameter})\n    {{\n        {body}\n    }}\n}}"
        );
        let mut found = None;
        with_root(&source, |arena, root| {
            let context = FileContext::new(arena, root);
            found = returned_replacement_types(root, &context, None, None)
                .into_values()
                .next()
        });
        found
    }

    #[test]
    fn types_a_string_subject() {
        for (parameter, docblock, body, expected) in [
            ("string $a", "", "return str_replace('a', 'b', $a);", "string"),
            ("?string $a", "", "return str_replace('a', 'b', $a);", "string"),
            ("string $a", "", "return preg_replace('/a/', 'b', $a);", "?string"),
            ("$a", "", "return strtr('x' . $a, []);", "string"),
            ("$a", "", "return str_replace('a', 'b', basename($a));", "string"),
            (
                "$a",
                "/** @param string $a */",
                "return substr_replace($a, 'b', 0);",
                "string",
            ),
        ] {
            assert_eq!(
                returned_type(parameter, docblock, body),
                Some(expected),
                "{parameter} {body}"
            );
        }
    }

    #[test]
    fn leaves_any_other_subject() {
        for (parameter, docblock, body) in [
            ("$a", "", "return str_replace('a', 'b', $a);"),
            ("array $a", "", "return str_replace('a', 'b', $a);"),
            (
                "$a",
                "/** @param string|array $a */",
                "return str_replace('a', 'b', $a);",
            ),
            (
                "$a",
                "/** @param string $a */",
                "$a = $this->b; return str_replace('a', 'b', $a);",
            ),
            ("string $a", "", "return str_replace(...);"),
        ] {
            assert_eq!(returned_type(parameter, docblock, body), None, "{parameter} {body}");
        }
    }

    /// The type of each returned call of a class extending the given base, in source order, `-` for none.
    fn returned_types(methods: &str) -> Vec<&'static str> {
        let source = format!(
            "<?php\nclass Base\n{{\n    /** @return string */\n    protected function docString() {{ return $this->x; }}\n    protected function undoc() {{ return $this->x; }}\n    /** @return array */\n    protected function docArray() {{ return $this->x; }}\n    /** @param string $value */\n    public function inherited($value) {{ return $value; }}\n}}\nfinal class A extends Base\n{{\n{methods}\n}}"
        );
        with_root(&source, |arena, root| {
            let context = FileContext::new(arena, root);
            let mut signatures = Collector::new();
            signatures.collect(root);
            let types = returned_replacement_types(root, &context, Some(&signatures), None);
            let mut found = Vec::new();
            inspect(root, &mut |node| {
                if let Node::StmtReturn(statement) = node
                    && let Some(expr @ Node::ExprFunctionCall(_)) = &statement.expr
                {
                    found.push(types.get(&std::ptr::from_ref(expr).addr()).copied().unwrap_or("-"));
                }
                true
            });
            found
        })
    }

    #[test]
    fn reads_the_subject_by_docblocks_up_the_hierarchy() {
        for (method, expected) in [
            (
                "public function run() { return str_replace('a', 'b', parent::docString()); }",
                "string",
            ),
            (
                "public function run() { return str_replace('a', 'b', $this->undoc()); }",
                "array|string",
            ),
            (
                "public function run() { $s = parent::docString(); $s = str_replace('c', 'd', $s); return str_replace('a', 'b', $s); }",
                "string",
            ),
            (
                "public function run($x) { return str_replace('a', 'b', $x); }",
                "array|string",
            ),
            (
                "public function inherited($value) { return str_replace('a', 'b', $value); }",
                "string",
            ),
            (
                "public function run($x) { return preg_replace('/a/', 'b', $x); }",
                "array|string|null",
            ),
            (
                "public function run($x) { return substr_replace($x, 'b', 0); }",
                "string|array",
            ),
        ] {
            assert_eq!(returned_types(method), [expected], "{method}");
        }
    }

    #[test]
    fn leaves_a_subject_of_another_or_an_unproven_type() {
        for method in [
            "public function run() { return str_replace('a', 'b', parent::docArray()); }",
            "public function run($c) { $s = parent::docString(); if ($c) { $s = $this->undoc(); } return str_replace('a', 'b', $s); }",
            "public function run() { return str_replace('a', 'b', str_replace('c', 'd', $this->undoc())); }",
            "public function run() { $s = parent::docString(); preg_match('/a/', 'b', $s); return str_replace('a', 'b', $s); }",
        ] {
            assert_eq!(returned_types(method), ["-"], "{method}");
        }
    }
}
