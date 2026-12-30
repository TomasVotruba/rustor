//! Infers the native type an expression may hold, as PHPStan does without docblocks: the union of what each
//! branch of a ternary, `match` or `??` holds, narrowed by the `is_*()`, `instanceof` and null checks of a
//! ternary, over the scalar kinds and the classes of [`Types`]. Method and static calls
//! take the return type the project's signatures declare. The types of the [`super::flow`] pass answer first, but
//! for a ternary, `match` or `??`, whose branches this joins; this answers what flow leaves open.
//!
//! Members are spelled as Rector writes them: `int`, `?`-free `null`, `true`, `false` and fully qualified class
//! names with a leading backslash, in order of appearance.

use crate::rule::internal::scope::{self, Scope};
use crate::rule::internal::types::Types;
use std::collections::{HashMap, HashSet};

use php_parser::ast::{ExprFunctionCall, ExprTernary, Node};

use super::flow::Kind;
use super::flow::{Atom, Type, TypeMap};
use super::nativefunction;
use super::nodeutil::{identifier_name, text};
use crate::classsignature::Collector;
use crate::rector::FileContext;

/// The members an expression may hold; empty for one that never completes, like `throw`.
pub type Members = Vec<String>;

/// Infers the returned expressions of a file, keyed by expression address. An arrow function's body counts as
/// returned.
pub fn returned_members<'a>(
    root: &Node<'a>,
    context: &FileContext<'a>,
    class_registry: Option<&crate::classresolver::Registry>,
    signatures: Option<&Collector>,
) -> HashMap<usize, Members> {
    infer_returned(root, context, class_registry, signatures, false)
}

/// Like [`returned_members`], a method found on the class the receiver's `@var` names, as Rector's
/// `ReflectionResolver` reads the receiver with `getType()`.
pub fn returned_members_documented<'a>(
    root: &Node<'a>,
    context: &FileContext<'a>,
    class_registry: Option<&crate::classresolver::Registry>,
    signatures: Option<&Collector>,
) -> HashMap<usize, Members> {
    infer_returned(root, context, class_registry, signatures, true)
}

fn infer_returned<'a>(
    root: &Node<'a>,
    context: &FileContext<'a>,
    class_registry: Option<&crate::classresolver::Registry>,
    signatures: Option<&Collector>,
    documented_receivers: bool,
) -> HashMap<usize, Members> {
    let objects = match class_registry {
        Some(registry) => context.object_types(root, Some(registry)),
        None => context.object_types(root, signatures),
    };
    let types = context.types(root, signatures);
    let replacements = super::replacecall::returned_replacement_types(root, context, signatures, Some(&types));
    let inferrer = Inferrer {
        objects,
        signatures,
        types: &types,
        documented_receivers,
    };
    let mut members = HashMap::new();
    scope::walk(root, &mut |node, scope| {
        let expr = match node {
            Node::StmtReturn(statement) => statement.expr.as_ref(),
            Node::ExprArrowFunction(function) => function.expr.as_ref(),
            _ => None,
        };
        if let Some(expr) = expr
            && let Some(inferred) = match expr {
                // a local or a property is what its last write or check on the path left it
                Node::ExprVariable(_) | Node::ExprPropertyFetch(_) => types.get(expr).map(native_members),
                // the union of each branch, in order of appearance, duplicates kept
                Node::ExprBrackets(_) | Node::ExprTernary(_) | Node::ExprMatch(_) | Node::ExprBinaryCoalesce(_) => {
                    inferrer
                        .infer(expr, scope)
                        .or_else(|| types.get(expr).map(native_members))
                }
                // returned on its own, PHPStan reads a call that is not strict as `string` for the rules of one type
                // and by its native `string|false` in a union: left to the rule that knows which it is
                _ if base64_decode_alone(expr, &types) == Some("string") => None,
                // the flow pass first, but for the subject types a replacing call returned on its own
                _ => match nativefunction::replacing_return_type(expr) {
                    Some(_) => replacements
                        .get(&address(expr))
                        .map(|type_name| type_members(type_name)),
                    None => types.get(expr).map(native_members),
                }
                .or_else(|| inferrer.infer(expr, scope)),
            }
        {
            let inferred = inferrer.normalize(inferred, created_classes(expr), scope);
            // an anonymous class has no name to write
            if !inferred.iter().any(|member| scope::is_anonymous_class(member)) {
                members.insert(address(expr), inferred);
            }
        }
    });
    members
}

struct Inferrer<'r> {
    objects: Types<'r>,
    signatures: Option<&'r Collector>,
    types: &'r TypeMap,
    /// Whether a method call's receiver reads the `@var` of the properties.
    documented_receivers: bool,
}

impl<'t, 'a> Inferrer<'_> {
    /// Drops each class a wider class in the union already covers, `static` read as the enclosing class. A class a
    /// `new` of the expression creates covers none, as PHPStan keeps `\Child|\Base` of two `new`s apart.
    fn normalize(&self, members: Members, created: HashSet<String>, scope: &Scope<'t, 'a>) -> Members {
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
                        && !created.contains(&other.trim_start_matches('\\').to_lowercase())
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
                    members = join(members, self.infer(arm.return_expr.as_ref()?, scope)?);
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
            Node::ExprFunctionCall(call) => match nativefunction::call_return_type(expr) {
                Some(type_name) => Some(type_members(type_name)),
                None => self.min_max(call, scope).or_else(|| self.leaf(expr, scope)),
            },
            // PHPStan reads the type a method declares, not its body
            Node::ExprMethodCall(call) => self.declared_return(call.var.as_ref()?, call.method.as_ref(), scope),
            Node::ExprBinaryPlus(node) => {
                self.arithmetic(Operator::Plus, node.left.as_ref()?, node.right.as_ref()?, scope)
            }
            Node::ExprBinaryMinus(node) => {
                self.arithmetic(Operator::Minus, node.left.as_ref()?, node.right.as_ref()?, scope)
            }
            Node::ExprBinaryMul(node) => {
                self.arithmetic(Operator::Mul, node.left.as_ref()?, node.right.as_ref()?, scope)
            }
            Node::ExprBinaryDiv(node) => {
                self.arithmetic(Operator::Div, node.left.as_ref()?, node.right.as_ref()?, scope)
            }
            Node::ExprUnaryMinus(node) => Some(match self.operand(node.expr.as_ref()?, scope)? {
                Operand::Int => vec!["int".to_string()],
                Operand::Float => vec!["float".to_string()],
                Operand::Array => return None,
                _ => vec!["int".to_string(), "float".to_string()],
            }),
            _ => self.leaf(expr, scope),
        }
    }

    /// The numbers `max()` or `min()` of two or more numbers returns, as PHPStan joins its arguments, when their
    /// docblocks tell no other numbers.
    fn min_max(&self, call: &ExprFunctionCall<'_>, scope: &Scope<'t, 'a>) -> Option<Members> {
        let name = text(super::funccall::single_name_part(call.function.as_ref())?.value).to_ascii_lowercase();
        let arguments = crate::rule::internal::callarg::positional_arguments(call.args.as_deref()?)?;
        if !["max", "min"].contains(&name.as_str()) || arguments.len() < 2 {
            return None;
        }
        let (mut int, mut float) = (false, false);
        for argument in arguments {
            let argument = argument.expr.as_ref()?;
            let native = self.infer(argument, scope)?;
            // a rule reading docblocks may see another type: left to neither
            if self.documented_numbers(argument, scope)? != native {
                return None;
            }
            for member in native {
                match member.as_str() {
                    "int" => int = true,
                    "float" => float = true,
                    _ => return None,
                }
            }
        }
        // PHPStan writes the int first
        let members = [("int", int), ("float", float)]
            .into_iter()
            .filter(|(_, held)| *held)
            .map(|(member, _)| member.to_string())
            .collect::<Members>();
        (!members.is_empty()).then_some(members)
    }

    /// What an argument of `max()` or `min()` holds, as PHPStan reads it with docblocks: a `$this` method declaring
    /// no type returns the number its `@return` names, in arithmetic too.
    fn documented_numbers(&self, expr: &Node<'_>, scope: &Scope<'t, 'a>) -> Option<Members> {
        let (operator, left, right) = match expr {
            Node::ExprBrackets(brackets) => return self.documented_numbers(brackets.expr.as_ref()?, scope),
            Node::ExprMethodCall(_) => {
                return self
                    .documented_this_return(expr, scope)
                    .map(|number| vec![number.to_string()])
                    .or_else(|| self.infer(expr, scope));
            }
            Node::ExprBinaryPlus(node) => (Operator::Plus, node.left.as_ref()?, node.right.as_ref()?),
            Node::ExprBinaryMinus(node) => (Operator::Minus, node.left.as_ref()?, node.right.as_ref()?),
            Node::ExprBinaryMul(node) => (Operator::Mul, node.left.as_ref()?, node.right.as_ref()?),
            Node::ExprBinaryDiv(node) => (Operator::Div, node.left.as_ref()?, node.right.as_ref()?),
            _ => return self.infer(expr, scope),
        };
        let operand = |side: &Node<'_>| match self.documented_this_return(side, scope) {
            Some("int") => Some(Operand::Int),
            Some(_) => Some(Operand::Float),
            None if matches!(side, Node::ExprBinaryPlus(_) | Node::ExprBinaryMinus(_)) => {
                match self.documented_numbers(side, scope)?.as_slice() {
                    [only] if only == "int" => Some(Operand::Int),
                    [only] if only == "float" => Some(Operand::Float),
                    _ => Some(Operand::Number),
                }
            }
            None => self.operand(side, scope),
        };
        arithmetic_members(operator, operand(left)?, operand(right)?)
    }

    /// The `int` or `float` the `@return` of a `$this` method declaring no type names.
    fn documented_this_return(&self, expr: &Node<'_>, scope: &Scope<'t, 'a>) -> Option<&'static str> {
        let Node::ExprMethodCall(call) = expr else {
            return None;
        };
        if variable_name(call.var.as_ref()?) != Some("$this") {
            return None;
        }
        let name = identifier_name(call.method.as_ref())?;
        let statements = match scope.class_like? {
            Node::StmtClass(class) => class.stmts.as_deref(),
            Node::StmtTrait(declaration) => declaration.stmts.as_deref(),
            _ => None,
        };
        let own = statements
            .unwrap_or_default()
            .iter()
            .find_map(|statement| match statement {
                Node::StmtClassMethod(method) if identifier_name(method.name.as_ref())?.eq_ignore_ascii_case(name) => {
                    Some(method)
                }
                _ => None,
            });
        let documented = match own {
            Some(method) => {
                if method.return_type.is_some() {
                    return None;
                }
                super::arraydoc::tag_type(super::docblock::leading_token(method), "@return", "")?
            }
            None => {
                let declared = self.signatures?.trait_method(&scope.class_name, name)?;
                if !declared.return_type.source.is_empty() {
                    return None;
                }
                declared.doc_return_type.clone()
            }
        };
        match documented.to_ascii_lowercase().as_str() {
            "int" | "integer" => Some("int"),
            "float" | "double" => Some("float"),
            _ => None,
        }
    }

    /// What an arithmetic operand holds as PHPStan reads its native type; an expression this inference cannot
    /// read is taken as `mixed`.
    fn operand(&self, expr: &Node<'_>, scope: &Scope<'t, 'a>) -> Option<Operand> {
        let Some(members) = self.infer(expr, scope) else {
            // a read this inference cannot type is mixed to PHPStan too, a composite may not be
            let plain = matches!(
                expr,
                Node::ExprVariable(_)
                    | Node::ExprPropertyFetch(_)
                    | Node::ExprStaticPropertyFetch(_)
                    | Node::ExprArrayDimFetch(_)
                    | Node::ExprMethodCall(_)
                    | Node::ExprStaticCall(_)
                    | Node::ExprFunctionCall(_)
                    | Node::ExprBinaryCoalesce(_)
            ) || matches!(expr, Node::ExprBrackets(brackets) if matches!(brackets.expr, Some(Node::ExprBinaryCoalesce(_))));
            return plain.then_some(Operand::Mixed);
        };
        let all_in =
            |allowed: &[&str]| !members.is_empty() && members.iter().all(|member| allowed.contains(&member.as_str()));
        if all_in(&["int"]) {
            Some(Operand::Int)
        } else if all_in(&["float"]) {
            Some(Operand::Float)
        } else if all_in(&["int", "float"]) {
            Some(Operand::Number)
        } else if all_in(&["array"]) {
            Some(Operand::Array)
        } else if all_in(&["int", "float", "array"]) {
            Some(Operand::Mixed)
        } else if all_in(&["string", "bool", "true", "false", "null"]) {
            Some(Operand::Scalar)
        } else {
            None
        }
    }

    /// The type of `+`, `-`, `*` or `/`, spelled as Rector writes it.
    fn arithmetic(
        &self,
        operator: Operator,
        left: &Node<'_>,
        right: &Node<'_>,
        scope: &Scope<'t, 'a>,
    ) -> Option<Members> {
        arithmetic_members(operator, self.operand(left, scope)?, self.operand(right, scope)?)
    }

    /// A ternary holds either branch, the one a check selects narrowed by it. A short ternary holds its
    /// condition, when truthy, or the else branch.
    fn ternary(&self, ternary: &ExprTernary<'_>, scope: &Scope<'t, 'a>) -> Option<Members> {
        let condition = ternary.cond.as_ref()?;
        let members = match ternary.if_true.as_ref() {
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
        let otherwise = self.infer(ternary.if_false.as_ref()?, scope)?;
        // PHPStan answers with the branch type that holds the other one, as it is
        if members.iter().all(|member| otherwise.contains(member)) {
            return Some(otherwise);
        }
        Some(join(members, otherwise))
    }

    /// An expression whose type [`Types`] proves on its own.
    fn leaf(&self, expr: &Node<'_>, scope: &Scope<'t, 'a>) -> Option<Members> {
        let kind = self.types.get(expr).map_or(Kind::Unknown, Type::kind);
        let scalar = match kind {
            Kind::Bool => "bool",
            Kind::Int => "int",
            Kind::Float => "float",
            Kind::Array => "array",
            Kind::String => "string",
            Kind::Object | Kind::Unknown => {
                let known = self.types.get(expr).map(native_members);
                // narrowed by `instanceof static`, it stays static
                if known
                    .as_ref()
                    .is_some_and(|known| known.len() == 1 && known[0] == "static")
                {
                    return known;
                }
                let Some([name]) = self
                    .objects
                    .object_types(expr, scope)
                    .and_then(|names| <[String; 1]>::try_from(names).ok())
                else {
                    return known.filter(|_| nativefunction::replacing_return_type(expr).is_none());
                };
                let mut members = vec![class_member(&name)];
                // the object types leave null out
                if known.is_some_and(|known| known.iter().any(|member| member == "null")) {
                    members.push("null".to_string());
                }
                return Some(members);
            }
        };
        Some(vec![scalar.to_string()])
    }

    /// The return type the method called on the object declares, when every class the object may be declares
    /// it the same, `static` and `self` read as the class itself.
    fn declared_return(&self, object: &Node<'_>, method: Option<&Node<'_>>, scope: &Scope<'t, 'a>) -> Option<Members> {
        let signatures = self.signatures?;
        let method_name = identifier_name(method)?;
        let class_names = if self.documented_receivers {
            // Rector reflects no method on the result of a call whose `@return` lets it be null
            let is_call = matches!(object, Node::ExprMethodCall(_) | Node::ExprStaticCall(_));
            if is_call
                && self
                    .objects
                    .documented(object)
                    .is_some_and(|known| known.atoms().contains(&super::flow::Atom::Null))
            {
                return None;
            }
            self.objects.documented_object_types(object, scope)?
        } else {
            self.objects.object_types(object, scope)?
        };
        let [class_name] = class_names.as_slice() else {
            return None;
        };
        let declared = signatures
            .method(class_name, method_name)
            .or_else(|| signatures.object_interface_method(class_name, method_name));
        let source = match declared {
            Some(method) => method.return_type.source.clone(),
            // a method of a built-in class, from its signature, or of the built-in class a `@mixin` names
            None => {
                let owner = signatures.builtin_method_owner(class_name, method_name).or_else(|| {
                    let mixin = signatures.mixin_for(class_name, method_name)?;
                    signatures.builtin_method_owner(mixin, method_name)
                })?;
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

#[derive(Clone, Copy, PartialEq)]
enum Operator {
    Plus,
    Minus,
    Mul,
    Div,
}

/// The type of `+`, `-`, `*` or `/` of the operands, spelled as Rector writes it.
fn arithmetic_members(operator: Operator, left: Operand, right: Operand) -> Option<Members> {
    let members: &[&str] = match (left, right) {
        (Operand::Array, Operand::Array) if operator == Operator::Plus => &["array"],
        (Operand::Array, _) | (_, Operand::Array) => return None,
        (Operand::Float, _) | (_, Operand::Float) => &["float"],
        (Operand::Int, Operand::Int) if operator != Operator::Div => &["int"],
        (Operand::Mixed, Operand::Mixed) if operator == Operator::Plus => &["float", "int", "array"],
        _ => &["int", "float"],
    };
    Some(members.iter().map(|member| (*member).to_string()).collect())
}

/// What an arithmetic operand holds.
#[derive(Clone, Copy, PartialEq)]
enum Operand {
    Int,
    Float,
    Number,
    /// A string, a bool or null, never an array.
    Scalar,
    Array,
    Mixed,
}

/// The type PHPStan gives a `base64_decode()` call returned on its own: `string` when it is not strict,
/// `string|false` when the flag may be true. A local, a ternary or a union holds its native `string|false`.
pub fn base64_decode_alone(expr: &Node<'_>, types: &TypeMap) -> Option<&'static str> {
    if super::funccall::named(expr, "base64_decode", 1).is_some() {
        return Some("string");
    }
    let call = super::funccall::named(expr, "base64_decode", 2)?;
    let [_, Node::Argument(strict)] = call.args.as_deref()? else {
        return None;
    };
    let strict = strict.expr.as_ref()?;
    match types.get_defined(strict).map(Type::atoms) {
        // a literal `true` is left to the string PHPStan may decode
        _ if super::funccall::is_constant(strict, "true") => nativefunction::union_return_type(expr),
        Some([super::flow::Atom::False]) => Some("string"),
        Some(atoms) if !atoms.contains(&super::flow::Atom::True) => None,
        _ => Some("string|false"),
    }
}

/// The members of both branches in the order PHPStan keeps: an array both hold comes last, unless they hold the same.
fn join(mut members: Members, other: Members) -> Members {
    let is_array = |member: &String| member == "array";
    let differ =
        members.iter().any(|member| !other.contains(member)) || other.iter().any(|member| !members.contains(member));
    let both = differ && members.iter().any(is_array) && other.iter().any(is_array);
    members.extend(other);
    if both {
        members.retain(|member| !is_array(member));
        members.push("array".to_string());
    }
    members
}

/// The members of a type the flow pass proves, an array or iterable of known items written plain, as a native type.
fn native_members(known: &Type) -> Members {
    let plain = |atom: &Atom| match atom {
        Atom::Array(_) => Atom::ARRAY,
        Atom::Iterable(_) => Atom::ITERABLE,
        atom => atom.clone(),
    };
    known.atoms().iter().map(plain).collect::<Type>().members()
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
            same_read(argument.expr.as_ref()?, branch).then(|| vec![checked.to_string()])
        }
        Node::ExprInstanceOf(check) => {
            if !same_read(check.expr.as_ref()?, branch) {
                return None;
            }
            let class = php_parser::visitor::nsresolver::resolved_name(check.class.as_ref()?)?;
            Some(vec![class_member(class)])
        }
        _ => None,
    }
}

/// Whether both read the same variable, or the same property of it: `$event->timezone`.
fn same_read(checked: &Node<'_>, branch: &Node<'_>) -> bool {
    match (checked, branch) {
        (Node::ExprVariable(_), Node::ExprVariable(_)) => {
            variable_name(checked).is_some_and(|name| variable_name(branch) == Some(name))
        }
        (Node::ExprPropertyFetch(checked), Node::ExprPropertyFetch(branch)) => {
            identifier_name(checked.prop.as_ref())
                .is_some_and(|name| identifier_name(branch.prop.as_ref()) == Some(name))
                && checked
                    .var
                    .as_ref()
                    .zip(branch.var.as_ref())
                    .is_some_and(|(checked, branch)| same_read(checked, branch))
        }
        _ => false,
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
/// The lowercased classes the `new`s of a returned expression create, through its brackets, ternaries, `match` arms
/// and `??`.
fn created_classes(expr: &Node<'_>) -> HashSet<String> {
    let mut created = HashSet::new();
    let mut pending = vec![expr];
    while let Some(expr) = pending.pop() {
        match expr {
            Node::ExprBrackets(brackets) => pending.extend(brackets.expr.as_ref()),
            Node::ExprTernary(ternary) => pending.extend(ternary.if_true.iter().chain(&ternary.if_false)),
            Node::ExprBinaryCoalesce(coalesce) => pending.extend(coalesce.left.iter().chain(&coalesce.right)),
            Node::ExprMatch(node) => pending.extend(node.arms.iter().flatten().filter_map(|arm| match arm {
                Node::MatchArm(arm) => arm.return_expr.as_ref(),
                _ => None,
            })),
            Node::ExprNew(new) => {
                if let Some(name) = new
                    .class
                    .as_ref()
                    .and_then(php_parser::visitor::nsresolver::resolved_name)
                {
                    created.insert(name.trim_start_matches('\\').to_lowercase());
                }
            }
            _ => {}
        }
    }
    created
}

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
    use php_parser::{Config, parse};

    use super::returned_members;
    use crate::rector::FileContext;
    use crate::rule::internal::nodewalk::inspect;

    /// The members of each returned expression, in source order.
    fn returned(source: &str) -> Vec<Option<String>> {
        let arena = Arena::new();
        let config = Config {
            version: Some(Version::new(8, 4)),
        };
        let result = parse(&arena, source.as_bytes(), config).expect("supported version");
        let mut root = result.root.expect("root node");
        let context = FileContext::new(&arena, &mut root);
        let members = returned_members(&root, &context, None, None);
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
    fn keeps_the_null_of_a_nullable_parameter() {
        assert_eq!(
            returned(
                r#"<?php
namespace App;
class Fluent {}
function run($value, ?Fluent $fluent) {
    return $value ? $fluent : new Fluent($value);
}"#
            ),
            vec![Some("\\App\\Fluent|null|\\App\\Fluent".to_string())]
        );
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
            vec![Some("array".to_string())]
        );
    }

    #[test]
    fn narrows_a_checked_property() {
        assert_eq!(
            returned(
                r#"<?php
function run($event) {
    return $event->zone instanceof \DateTimeZone ? $event->zone : new \DateTimeZone('UTC');
}"#
            ),
            vec![Some("\\DateTimeZone".to_string())]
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

    #[test]
    fn leaves_an_anonymous_class_out() {
        assert_eq!(
            returned(
                r#"<?php
function run($value) {
    if ($value) {
        return new class extends Base {};
    }
    return $value ? new class extends Base {} : 1;
}"#
            ),
            vec![None, None]
        );
    }
}
