//! Splits a path at a condition and narrows the variables it checks on either side.

use php_parser::ast::{ExprFunctionCall, ExprInstanceOf, Node};
use php_parser::visitor::nsresolver::resolved_name;
use php_parser::visitor::walk::walk;

use super::statements::{bool_literal, is_null};
use super::{Atom, Env, Flow, Type, join};
use crate::classsignature::literal_of;
use crate::rule::internal::funccall::single_name_part;
use crate::rule::internal::nodeutil::{identifier_name, text};

/// The path where a condition holds and the path where it does not; None when it cannot be taken.
type Split<'a> = (Option<Env<'a>>, Option<Env<'a>>);

impl<'a> Flow<'a, '_> {
    pub(super) fn optional_condition(&mut self, condition: Option<&Node<'a>>) -> Split<'a> {
        match condition {
            Some(condition) => self.condition(condition),
            None => {
                let env = self.env.take();
                (env.clone(), env)
            }
        }
    }

    /// Evaluates a condition and takes the current path, split by it.
    pub(super) fn condition(&mut self, condition: &Node<'a>) -> Split<'a> {
        match condition {
            Node::ExprBrackets(brackets) if brackets.expr.is_some() => self.optional_condition(brackets.expr.as_ref()),
            Node::ExprBooleanNot(not) if not.expr.is_some() => {
                let (holds, fails) = self.optional_condition(not.expr.as_ref());
                (fails, holds)
            }
            Node::ExprBinaryBooleanAnd(binary) => self.and(binary.left.as_ref(), binary.right.as_ref()),
            Node::ExprBinaryLogicalAnd(binary) => self.and(binary.left.as_ref(), binary.right.as_ref()),
            Node::ExprBinaryBooleanOr(binary) => self.or(binary.left.as_ref(), binary.right.as_ref()),
            Node::ExprBinaryLogicalOr(binary) => self.or(binary.left.as_ref(), binary.right.as_ref()),
            _ => {
                let value = self.expression(condition);
                let env = self.env.take();
                if let Some(literal) = bool_literal(condition) {
                    return if literal { (env, None) } else { (None, env) };
                }
                if value.is_some_and(|value| value.is_never()) {
                    return (None, None);
                }
                let (mut holds, mut fails) = self.narrow(condition, env);
                // a check of a variable bound by reference holds only until something else writes it
                for env in [&mut holds, &mut fails].into_iter().flatten() {
                    env.retain(|name, _| self.facts.tracks(name));
                }
                (holds, fails)
            }
        }
    }

    fn and(&mut self, left: Option<&Node<'a>>, right: Option<&Node<'a>>) -> Split<'a> {
        let (holds, left_fails) = self.optional_condition(left);
        self.env = holds;
        let (holds, right_fails) = self.optional_condition(right);
        (holds, join(left_fails, right_fails))
    }

    fn or(&mut self, left: Option<&Node<'a>>, right: Option<&Node<'a>>) -> Split<'a> {
        let (left_holds, fails) = self.optional_condition(left);
        self.env = fails;
        let (right_holds, fails) = self.optional_condition(right);
        (join(left_holds, right_holds), fails)
    }

    fn narrow(&mut self, condition: &Node<'a>, env: Option<Env<'a>>) -> Split<'a> {
        let Some(env) = env else {
            return (None, None);
        };
        if let Some(name) = subject(condition) {
            return split(env, name, |known| (known.map(Type::truthy), known.map(Type::falsy)));
        }
        match condition {
            Node::ExprInstanceOf(check) => self.narrow_instance(check, env),
            Node::ExprBinaryIdentical(binary) => {
                self.narrow_identical(binary.left.as_ref(), binary.right.as_ref(), env)
            }
            Node::ExprBinaryNotIdentical(binary) => {
                let (same, other) = self.narrow_identical(binary.left.as_ref(), binary.right.as_ref(), env);
                (other, same)
            }
            Node::ExprBinaryEqual(binary) => {
                self.narrow_loose(condition, binary.left.as_ref(), binary.right.as_ref(), env)
            }
            Node::ExprBinaryNotEqual(binary) => {
                let (null, other) = self.narrow_loose(condition, binary.left.as_ref(), binary.right.as_ref(), env);
                (other, null)
            }
            Node::ExprEmpty(empty) => match empty.expr.as_ref().and_then(subject) {
                Some(name) => split(env, name, |known| (known.map(Type::falsy), known.map(Type::truthy))),
                None => both(env),
            },
            Node::ExprIsset(isset) => {
                let variables = isset.vars.as_deref().unwrap_or_default();
                let mut holds = env.clone();
                let mut fails = env;
                for name in variables.iter().filter_map(subject) {
                    if let Some(known) = holds.get_mut(name) {
                        *known = known.without_null();
                    }
                    fails.remove(name);
                }
                (Some(holds), Some(fails))
            }
            Node::ExprFunctionCall(call) => narrow_check(condition, call, env),
            _ => unclear(condition, env),
        }
    }

    fn narrow_instance(&mut self, check: &ExprInstanceOf<'a>, env: Env<'a>) -> Split<'a> {
        let Some(name) = check.expr.as_ref().and_then(subject) else {
            return both(env);
        };
        let Some(target) = check.class.as_ref().and_then(|class| self.class_atom(class)) else {
            return split(env, name, |_| (None, None));
        };
        split(env, name, |known| {
            let Some(known) = known else {
                return (Some(target.clone().into()), None);
            };
            (
                self.instances(known, &target),
                Some(known.keep(|atom| !self.is_instance(atom, &target))),
            )
        })
    }

    /// What is left of a type once `instanceof` holds; None when the classes are not surely related, where PHPStan
    /// makes an intersection.
    fn instances(&self, known: &Type, target: &Atom) -> Option<Type> {
        let mut left = Vec::new();
        for atom in known.atoms().iter().filter(|atom| atom.is_object()) {
            if self.is_instance(atom, target) {
                left.push(atom.clone());
            } else if *atom == Atom::Object || self.is_instance(target, atom) {
                left.push(target.clone());
            } else {
                return None;
            }
        }
        if known
            .atoms()
            .iter()
            .any(|atom| matches!(atom, Atom::Iterable | Atom::Callable))
        {
            return None;
        }
        Some(left.into_iter().collect())
    }

    fn is_instance(&self, atom: &Atom, target: &Atom) -> bool {
        let class_name = |atom: &Atom| match atom {
            Atom::Class(name) => Some(name.to_string()),
            Atom::Static if !self.class.name.is_empty() => Some(self.class.name.clone()),
            _ => None,
        };
        atom == target
            || class_name(atom).zip(class_name(target)).is_some_and(|(name, target)| {
                name.eq_ignore_ascii_case(&target)
                    || self
                        .signatures
                        .is_some_and(|signatures| signatures.is_subtype_of(&name, &target))
            })
    }

    /// `$value == null` and `$value == 0`: what fails them is neither null nor false.
    fn narrow_loose(
        &mut self,
        condition: &Node<'a>,
        left: Option<&Node<'a>>,
        right: Option<&Node<'a>>,
        env: Env<'a>,
    ) -> Split<'a> {
        let equals_null = |node: &Node<'a>| match node {
            Node::ScalarLnumber(_) => literal_of(node).value == "0",
            Node::ExprConstFetch(fetch) => is_null(node) || self.constant(fetch).is_some_and(|known| known.is_zero),
            _ => false,
        };
        let checked = match (left, right) {
            (Some(checked), Some(other)) | (Some(other), Some(checked)) if equals_null(other) => subject(checked),
            _ => None,
        };
        let Some(name) = checked else {
            return unclear(condition, env);
        };
        let left_over = env.get(name).map(Type::truthy);
        let (holds, _) = unclear(condition, env.clone());
        let (_, fails) = split(env, name, |_| (None, left_over));
        (holds, fails)
    }

    fn narrow_identical(&mut self, left: Option<&Node<'a>>, right: Option<&Node<'a>>, env: Env<'a>) -> Split<'a> {
        let (Some(left), Some(right)) = (left, right) else {
            return both(env);
        };
        let (checked, literal) = if subject(left).is_some() {
            (left, right)
        } else {
            (right, left)
        };
        let Some(name) = subject(checked) else {
            return both(env);
        };
        // any other value of the type is left on the other side
        let scalar = match literal {
            Node::ScalarString(_) => Some(Atom::String),
            Node::ScalarLnumber(_) => Some(Atom::Int),
            Node::ScalarDnumber(_) => Some(Atom::Float),
            _ => None,
        };
        if let Some(scalar) = scalar {
            return split(env, name, |known| {
                let holds = known.map_or_else(|| scalar.clone().into(), |known| known.keep(|member| *member == scalar));
                (Some(holds), known.cloned())
            });
        }
        let atom = if is_null(literal) {
            Atom::Null
        } else {
            match bool_literal(literal) {
                Some(true) => Atom::True,
                Some(false) => Atom::False,
                None => return unclear(checked, env),
            }
        };
        split(env, name, |known| match known {
            Some(known) => (
                Some(known.keep(|member| *member == atom)),
                Some(known.keep(|member| *member != atom)),
            ),
            None => (Some(atom.clone().into()), None),
        })
    }

    /// Stops knowing a checked variable PHPStan narrows further than the pass: one that may hold several types.
    pub(super) fn forget_union(&mut self, expr: &Node<'a>) {
        if let Some(name) = subject(expr)
            && let Some(env) = &mut self.env
        {
            forget(env, name);
        }
    }

    pub(super) fn forget_unions_in(&mut self, expr: &Node<'a>) {
        if let Some(env) = &mut self.env {
            forget_mentioned(expr, env);
        }
    }
}

/// `is_string($value)` and alike.
fn narrow_check<'a>(condition: &Node<'a>, call: &ExprFunctionCall<'a>, env: Env<'a>) -> Split<'a> {
    let checked = single_name_part(call.function.as_ref()).and_then(|part| {
        Some(match text(part.value).to_ascii_lowercase().as_str() {
            "is_string" => Type::from(Atom::String),
            "is_int" | "is_integer" | "is_long" => Atom::Int.into(),
            "is_float" | "is_double" => Atom::Float.into(),
            "is_bool" => Type::bool(),
            // a list on success, any value still on failure
            "is_array" | "array_is_list" => Atom::Array.into(),
            "is_null" => Atom::Null.into(),
            _ => return None,
        })
    });
    let (Some(checked), Some([Node::Argument(argument)])) = (checked, call.args.as_deref()) else {
        return unclear(condition, env);
    };
    let Some(name) = argument.expr.as_ref().and_then(subject) else {
        return both(env);
    };
    let is_list_check = single_name_part(call.function.as_ref())
        .is_some_and(|part| text(part.value).eq_ignore_ascii_case("array_is_list"));
    split(env, name, |known| {
        if is_list_check {
            return (Some(checked.clone()), known.cloned());
        }
        let Some(known) = known else {
            return (Some(checked.clone()), None);
        };
        // an iterable or a callable may be an array or a string too
        if known
            .atoms()
            .iter()
            .any(|atom| matches!(atom, Atom::Iterable | Atom::Callable))
        {
            return (None, None);
        }
        (
            Some(known.keep(|atom| checked.atoms().contains(atom))),
            Some(known.keep(|atom| !checked.atoms().contains(atom))),
        )
    })
}

/// The variable a check is about, `$value` in `($value = find()) !== null`.
fn subject<'a>(expr: &Node<'a>) -> Option<&'a str> {
    match expr {
        Node::ExprVariable(variable) => identifier_name(variable.name.as_ref()),
        Node::ExprBrackets(brackets) => subject(brackets.expr.as_ref()?),
        Node::ExprAssign(assign) => subject(assign.var.as_ref()?),
        _ => None,
    }
}

fn both(env: Env<'_>) -> Split<'_> {
    (Some(env.clone()), Some(env))
}

/// Narrows one variable on either side. A side left without a type cannot be taken.
fn split<'a>(
    env: Env<'a>,
    name: &'a str,
    narrow: impl FnOnce(Option<&Type>) -> (Option<Type>, Option<Type>),
) -> Split<'a> {
    let (holds, fails) = narrow(env.get(name));
    let side = |value: Option<Type>| {
        if value.as_ref().is_some_and(Type::is_never) {
            return None;
        }
        let mut env = env.clone();
        super::set(&mut env, name, value);
        Some(env)
    };
    (side(holds), side(fails))
}

/// Both sides of a check the pass does not follow.
fn unclear<'a>(condition: &Node<'a>, mut env: Env<'a>) -> Split<'a> {
    forget_mentioned(condition, &mut env);
    both(env)
}

fn forget_mentioned<'a>(expr: &Node<'a>, env: &mut Env<'a>) {
    walk(expr, &mut |node| {
        if let Node::ExprVariable(variable) = node
            && let Some(name) = identifier_name(variable.name.as_ref())
        {
            forget(env, name);
        }
    });
}

fn forget(env: &mut Env<'_>, name: &str) {
    if env.get(name).is_some_and(|known| known.atoms().len() > 1) {
        env.remove(name);
    }
}

impl Flow<'_, '_> {
    /// The class a name refers to, `self`, `static` and `parent` included.
    pub(super) fn class_atom(&self, name_node: &Node<'_>) -> Option<Atom> {
        if let Node::Identifier(identifier) = name_node {
            return text(identifier.value)
                .eq_ignore_ascii_case("static")
                .then_some(Atom::Static);
        }
        let name = resolved_name(name_node)?;
        let known = |name: &str| (!name.is_empty()).then(|| Atom::class(name));
        match name.to_ascii_lowercase().as_str() {
            "self" => known(&self.class.name),
            "parent" => known(&self.class.parent),
            "static" => Some(Atom::Static),
            _ => known(name),
        }
    }
}
