//! Infers the native type an expression may hold, as PHPStan does without docblocks: the union of what each
//! branch of a ternary, `match` or `??` holds, narrowed by the `is_*()`, `instanceof` and null checks of a
//! ternary, over the scalar kinds of [`nativetype`] and the classes of [`objecttype`]. Method and static calls
//! take the return type the project's signatures declare.
//!
//! Members are spelled as Rector writes them: `int`, `?`-free `null`, `true`, `false` and fully qualified class
//! names with a leading backslash, in order of appearance.

use std::collections::HashMap;

use php_parser::ast::{ExprTernary, Node};

use super::nativefunction;
use super::nativetype::{self, Kind};
use super::nodeutil::{identifier_name, text};
use super::objecttype::{self, Scope};
use crate::classsignature::Collector;

/// The members an expression may hold; empty for one that never completes, like `throw`.
pub type Members = Vec<String>;

/// Infers the returned expressions of a file, keyed by expression address. An arrow function's body counts as
/// returned.
pub fn returned_members(
    root: &Node<'_>,
    class_registry: Option<&crate::classresolver::Registry>,
    signatures: Option<&Collector>,
) -> HashMap<usize, Members> {
    let natives =
        nativetype::Resolver::with_options(root, &|_| false, nativetype::Options::STRICT_RETURNS).with_narrowing(root);
    let mut objects = objecttype::Resolver::with_class_registry(root, class_registry);
    if let Some(signatures) = signatures {
        objects = objects.with_signatures(signatures);
    }
    let inferrer = Inferrer {
        natives,
        objects,
        signatures,
    };
    let mut members = HashMap::new();
    objecttype::walk(root, &mut |node, scope| {
        let expr = match node {
            Node::StmtReturn(statement) => statement.expr.as_ref(),
            Node::ExprArrowFunction(function) => function.expr.as_ref(),
            _ => None,
        };
        if let Some(expr) = expr
            && let Some(inferred) = inferrer.infer(expr, scope)
        {
            members.insert(address(expr), inferrer.normalize(inferred, scope));
        }
    });
    members
}

struct Inferrer<'t, 'a, 'r> {
    natives: nativetype::Resolver<'t, 'a>,
    objects: objecttype::Resolver<'t, 'a, 'r>,
    signatures: Option<&'r Collector>,
}

impl<'t, 'a> Inferrer<'t, 'a, '_> {
    /// Drops each class a wider class in the union already covers, `static` read as the enclosing class.
    fn normalize(&self, members: Members, scope: &Scope<'t, 'a>) -> Members {
        let class_name = |member: &str| -> Option<String> {
            match member {
                "static" => (!scope.class_name.is_empty()).then(|| scope.class_name.clone()),
                _ => member.strip_prefix('\\').map(str::to_string),
            }
        };
        members
            .iter()
            .filter(|member| {
                let Some(name) = class_name(member) else {
                    return true;
                };
                !members.iter().any(|other| {
                    other != *member
                        && other.starts_with('\\')
                        && self.objects.is_subtype(&name, other.trim_start_matches('\\'))
                })
            })
            .cloned()
            .collect()
    }

    fn infer(&self, expr: &Node<'_>, scope: &Scope<'t, 'a>) -> Option<Members> {
        match expr {
            Node::ExprBrackets(brackets) => self.infer(brackets.expr.as_ref()?, scope),
            Node::ExprThrow(_) => Some(Vec::new()),
            // PHPStan reads `$this` and `new static` as static
            Node::ExprVariable(variable) if identifier_name(variable.name.as_ref()) == Some("$this") => {
                (scope.class_like.is_some()).then(|| vec!["static".to_string()])
            }
            Node::ExprNew(new) if matches!(new.class.as_ref(), Some(Node::Identifier(class)) if text(class.value).eq_ignore_ascii_case("static")) => {
                Some(vec!["static".to_string()])
            }
            Node::ExprConstFetch(fetch) => {
                let name = text(super::funccall::single_name_part(fetch.r#const.as_ref())?.value).to_ascii_lowercase();
                ["true", "false", "null"].contains(&name.as_str()).then(|| vec![name])
            }
            Node::ExprTernary(ternary) => self.ternary(ternary, scope),
            Node::ExprMatch(node) => {
                let mut members = Vec::new();
                for arm in node.arms.iter().flatten() {
                    let Node::MatchArm(arm) = arm else {
                        return None;
                    };
                    members.extend(self.infer(arm.return_expr.as_ref()?, scope)?);
                }
                Some(members)
            }
            Node::ExprBinaryCoalesce(coalesce) => {
                let mut members: Members = self
                    .infer(coalesce.left.as_ref()?, scope)?
                    .into_iter()
                    .filter(|member| member != "null")
                    .collect();
                members.extend(self.infer(coalesce.right.as_ref()?, scope)?);
                Some(members)
            }
            Node::ExprFunctionCall(_) => match nativefunction::call_return_type(expr) {
                Some(type_name) => Some(type_members(type_name)),
                None => self.leaf(expr, scope),
            },
            Node::ExprMethodCall(call) => self
                .leaf(expr, scope)
                .or_else(|| self.declared_return(call.var.as_ref()?, call.method.as_ref(), scope)),
            _ => self.leaf(expr, scope),
        }
    }

    /// A ternary holds either branch, the one a check selects narrowed by it. A short ternary holds its
    /// condition, when truthy, or the else branch.
    fn ternary(&self, ternary: &ExprTernary<'_>, scope: &Scope<'t, 'a>) -> Option<Members> {
        let condition = ternary.cond.as_ref()?;
        let mut members = match ternary.if_true.as_ref() {
            Some(if_true) => match narrowed(condition, if_true) {
                Some(narrowed) => narrowed,
                None => self.infer(if_true, scope)?,
            },
            None => self
                .infer(condition, scope)?
                .into_iter()
                .filter(|member| member != "null" && member != "false")
                .map(|member| if member == "bool" { "true".to_string() } else { member })
                .collect(),
        };
        members.extend(self.infer(ternary.if_false.as_ref()?, scope)?);
        Some(members)
    }

    /// An expression whose type [`nativetype`] or [`objecttype`] proves on its own.
    fn leaf(&self, expr: &Node<'_>, scope: &Scope<'t, 'a>) -> Option<Members> {
        let kind = self.natives.kind(expr);
        let scalar = match kind {
            Kind::Bool => "bool",
            Kind::Int => "int",
            Kind::Float => "float",
            Kind::Array => "array",
            Kind::String => "string",
            Kind::Object | Kind::Unknown => {
                return self
                    .objects
                    .object_types(expr, scope)
                    .filter(|names| names.len() == 1)
                    .map(|names| names.iter().map(|name| class_member(name)).collect());
            }
        };
        Some(vec![scalar.to_string()])
    }

    /// The return type the method called on the object declares, when every class the object may be declares
    /// it the same, `static` and `self` read as the class itself.
    fn declared_return(&self, object: &Node<'_>, method: Option<&Node<'_>>, scope: &Scope<'t, 'a>) -> Option<Members> {
        let signatures = self.signatures?;
        let method_name = identifier_name(method)?;
        let class_names = self.objects.object_types(object, scope)?;
        let [class_name] = class_names.as_slice() else {
            return None;
        };
        let source = match signatures.method(class_name, method_name) {
            Some(method) => method.return_type.source.clone(),
            // a method of a built-in class, from its signature
            None => {
                let owner = signatures.builtin_method_owner(class_name, method_name)?;
                let declared = super::nativefunction::method_return_type(&owner, method_name)?;
                declared
                    .split('|')
                    .map(|member| match member.strip_prefix('\\') {
                        Some(class) if !class.is_empty() => format!("\\{class}"),
                        _ => member.to_string(),
                    })
                    .collect::<Vec<_>>()
                    .join("|")
            }
        };
        let source = &source;
        if source.is_empty() {
            return None;
        }
        let is_this =
            matches!(object, Node::ExprVariable(variable) if identifier_name(variable.name.as_ref()) == Some("$this"));
        let members: Members = type_members(source)
            .into_iter()
            .map(|member| match member.as_str() {
                "static" if is_this => member,
                "static" | "self" => class_member(class_name),
                _ => member,
            })
            .collect();
        (!members
            .iter()
            .any(|member| ["void", "never"].contains(&member.as_str())))
        .then_some(members)
    }
}

/// The members as one declared type: `?T` for one type and null, a union with null last otherwise.
pub fn type_text(members: &[String]) -> Option<String> {
    let mut unique: Vec<&str> = Vec::new();
    for member in members {
        if !unique.contains(&member.as_str()) {
            unique.push(member);
        }
    }
    let nullable = unique.contains(&"null");
    unique.retain(|member| *member != "null");
    match (unique.as_slice(), nullable) {
        ([], _) => None,
        ([single], true) if *single != "mixed" => Some(format!("?{single}")),
        (_, true) => Some(format!("{}|null", unique.join("|"))),
        (_, false) => Some(unique.join("|")),
    }
}

/// The one type the members make besides null, `?T` when null joins it, as Rector writes a type that is no
/// union; None for a union, `mixed` or a type the PHP version lacks. `true` and `false` together make `bool`.
pub fn single_type(members: &[String], php_version: Option<&php_parser::version::Version>) -> Option<String> {
    let below = |major, minor| {
        php_version.is_some_and(|version| version.less(&php_parser::version::Version::new(major, minor)))
    };
    let mut unique: Vec<&str> = Vec::new();
    let mut nullable = false;
    for member in members {
        match member.as_str() {
            "null" => nullable = true,
            "mixed" | "void" | "never" => return None,
            member if !unique.contains(&member) => unique.push(member),
            _ => {}
        }
    }
    if unique.iter().any(|member| ["true", "false", "bool"].contains(member)) && unique.len() > 1 {
        unique.retain(|member| !["true", "false", "bool"].contains(member));
        unique.push("bool");
    }
    let [single] = unique.as_slice() else {
        return None;
    };
    let single = match *single {
        "true" | "false" if below(8, 2) => "bool",
        "static" if below(8, 0) => return None,
        "object" if below(7, 2) => return None,
        single => single,
    };
    if !nullable {
        return Some(single.to_string());
    }
    if below(7, 1) || ["true", "false"].contains(&single) {
        return None;
    }
    Some(format!("?{single}"))
}

/// The members a branch selected by the check holds: `is_array($value) ? $value : ...` holds an array.
fn narrowed(condition: &Node<'_>, branch: &Node<'_>) -> Option<Members> {
    let branch_name = variable_name(branch)?;
    match condition {
        Node::ExprFunctionCall(call) => {
            let function = super::funccall::single_name_part(call.function.as_ref())?;
            let checked = match text(function.value).to_ascii_lowercase().as_str() {
                "is_array" => "array",
                "is_string" => "string",
                "is_int" | "is_integer" | "is_long" => "int",
                "is_float" | "is_double" => "float",
                "is_bool" => "bool",
                "is_object" => "object",
                _ => return None,
            };
            let [Node::Argument(argument)] = call.args.as_deref()? else {
                return None;
            };
            (variable_name(argument.expr.as_ref()?)? == branch_name).then(|| vec![checked.to_string()])
        }
        Node::ExprInstanceOf(check) => {
            if variable_name(check.expr.as_ref()?)? != branch_name {
                return None;
            }
            let class = php_parser::visitor::nsresolver::resolved_name(check.class.as_ref()?)?;
            Some(vec![class_member(class)])
        }
        _ => None,
    }
}

fn variable_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    match node {
        Node::ExprVariable(variable) => identifier_name(variable.name.as_ref()),
        _ => None,
    }
}

/// The members of a declared type, `?T` as `T` and null.
fn type_members(type_text: &str) -> Members {
    let (nullable, type_text) = match type_text.strip_prefix('?') {
        Some(rest) => (true, rest),
        None => (false, type_text),
    };
    let mut members: Members = type_text.split('|').map(normalize).collect();
    if nullable {
        members.push("null".to_string());
    }
    members
}

const BUILTINS: &[&str] = &[
    "int", "float", "string", "bool", "true", "false", "null", "array", "object", "iterable", "callable", "mixed",
    "void", "never", "static", "self", "parent",
];

/// A builtin in lowercase, a class name with a leading backslash.
fn normalize(member: &str) -> String {
    let lowered = member.to_ascii_lowercase();
    if BUILTINS.contains(&lowered.as_str()) {
        lowered
    } else {
        class_member(member)
    }
}

fn class_member(name: &str) -> String {
    format!("\\{}", name.trim_start_matches('\\'))
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node).addr()
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::visitor::nsresolver::resolve_names;
    use php_parser::{Config, parse};

    use super::returned_members;
    use crate::rule::internal::nodewalk::inspect;

    /// The members of each returned expression, in source order.
    fn returned(source: &str) -> Vec<Option<String>> {
        let arena = Arena::new();
        let config = Config {
            version: Some(Version::new(8, 4)),
        };
        let result = parse(&arena, source.as_bytes(), config).expect("supported version");
        let mut root = result.root.expect("root node");
        resolve_names(&arena, &mut root);
        let members = returned_members(&root, None, None);
        let mut found = Vec::new();
        inspect(&root, &mut |node| {
            if let php_parser::ast::Node::StmtReturn(statement) = node
                && let Some(expr) = statement.expr.as_ref()
            {
                found.push(members.get(&super::address(expr)).map(|members| members.join("|")));
            }
            true
        });
        found
    }

    #[test]
    fn joins_ternary_branches() {
        assert_eq!(
            returned(
                r#"<?php
namespace App;
class Fluent {}
function run($value) {
    return isset($value) ? new Fluent($value) : null;
}"#
            ),
            vec![Some("\\App\\Fluent|null".to_string())]
        );
    }

    #[test]
    fn narrows_the_checked_branch() {
        assert_eq!(
            returned(
                r#"<?php
function run($value, string $key) {
    return is_array($value) ? $value : [$key => $value];
}"#
            ),
            vec![Some("array|array".to_string())]
        );
    }

    #[test]
    fn joins_match_arms_besides_throw() {
        assert_eq!(
            returned(
                r#"<?php
function run($value) {
    return match ($value) {
        1 => 'one',
        2 => 2.0,
        default => throw new \LogicException(),
    };
}"#
            ),
            vec![Some("string|float".to_string())]
        );
    }

    #[test]
    fn leaves_an_unknown_branch_out() {
        assert_eq!(
            returned(
                r#"<?php
function run($value) {
    return $value ? $value : null;
}"#
            ),
            vec![None]
        );
    }
}
