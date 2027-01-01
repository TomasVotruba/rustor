//! Splits a path at a condition and narrows the variables it checks on either side.

use std::rc::Rc;

use php_parser::ast::{ExprFunctionCall, ExprInstanceOf, Node};
use php_parser::visitor::nsresolver::resolved_name;
use php_parser::visitor::walk::walk;

use super::statements::{bool_literal, is_null};
use super::{Atom, Condition, Env, Flow, Place, Type, join};
use crate::classsignature::literal_of;
use crate::funccall::single_name_part;
use crate::nodeutil::{identifier_name, node_id, text};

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
                    env.untrack(&self.facts);
                }
                (holds, fails)
            }
        }
    }

    fn and(&mut self, left: Option<&Node<'a>>, right: Option<&Node<'a>>) -> Split<'a> {
        let before = self.env.clone();
        let (holds, left_fails) = self.optional_condition(left);
        self.bound_dead_operand(before, holds.is_none(), right);
        self.env = holds;
        let (holds, right_fails) = self.optional_condition(right);
        (holds, join(left_fails, right_fails))
    }

    fn or(&mut self, left: Option<&Node<'a>>, right: Option<&Node<'a>>) -> Split<'a> {
        let before = self.env.clone();
        let (left_holds, fails) = self.optional_condition(left);
        self.bound_dead_operand(before, fails.is_none(), right);
        self.env = fails;
        let (right_holds, fails) = self.optional_condition(right);
        (join(left_holds, right_holds), fails)
    }

    /// Walks the right operand the left one leaves no path to, for its bounds.
    fn bound_dead_operand(&mut self, before: Option<Env<'a>>, is_dead: bool, right: Option<&Node<'a>>) {
        if is_dead && before.is_some() {
            self.last = before;
            self.unreachable(|flow| {
                flow.optional(right);
            });
        }
    }

    fn narrow(&mut self, condition: &Node<'a>, env: Option<Env<'a>>) -> Split<'a> {
        let (mut holds, fails) = self.narrow_checked(condition, env);
        if let (Some(holds), Some(place)) = (&mut holds, non_empty_check(condition)) {
            holds.prove_non_empty(place);
        }
        (holds, fails)
    }

    fn narrow_checked(&mut self, condition: &Node<'a>, env: Option<Env<'a>>) -> Split<'a> {
        let Some(env) = env else {
            return (None, None);
        };
        if let Some(split) = self.narrow_call(condition, &env) {
            return split;
        }
        if let Some(place) = subject(condition) {
            let assigned = match place {
                Place::Variable(name) => env.conditions.get(name).cloned(),
                _ => None,
            };
            // PHPStan reads a value of any type a check proves falsy as any of `0`, `0.0`, `''`, `'0'`, `[]`, `false`
            // or `null`
            let is_any = match place {
                Place::Variable(name) => {
                    name != "$this"
                        && self.facts.tracks(name)
                        && !env.variables.contains_key(name)
                        && env.bound(name).is_none()
                }
                _ => false,
            };
            let (mut holds, mut fails) = self.split(env, place, |known| match known {
                None if is_any => (None, Some(falsy_of_any_type())),
                known => (known.map(Type::truthy), known.map(Type::falsy)),
            });
            if let Some(assigned) = assigned {
                for (env, narrowed) in [(&mut holds, &assigned.holds), (&mut fails, &assigned.fails)] {
                    for (name, known) in narrowed {
                        if let Some(env) = env.as_mut() {
                            env.narrow(Place::Variable(name), Some(known.clone()));
                        }
                    }
                }
            }
            if let Some(holds) = &mut holds {
                holds.prove_non_empty(place);
                holds.prove_not_null(place);
            }
            return (holds, fails);
        }
        if let Some(place) = nullsafe_object(condition) {
            return self.split(env, place, |known| (known.map(Type::without_null), known.cloned()));
        }
        match condition {
            // says nothing about the object
            Node::ExprPropertyFetch(_) => both(env),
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
                Some(place) => {
                    let (holds, mut fails) =
                        self.split(env, place, |known| (known.map(Type::falsy), known.map(Type::truthy)));
                    if let Some(fails) = &mut fails {
                        fails.prove_non_empty(place);
                    }
                    (holds, fails)
                }
                None => both(env),
            },
            Node::ExprIsset(isset) => {
                let variables = isset.vars.as_deref().unwrap_or_default();
                let mut holds = env.clone();
                let mut fails = env;
                for place in variables.iter().filter_map(subject) {
                    let known = self.known(&holds, place);
                    holds.narrow(place, known.map(|known| known.without_null()));
                    if let Place::Variable(name) = place {
                        holds.maybe_undefined.remove(name);
                    }
                    fails.narrow(place, None);
                }
                (Some(holds), Some(fails))
            }
            Node::ExprBinaryGreater(binary) => {
                let positive = |node: &Node<'a>| matches!(node, Node::ScalarLnumber(_));
                let place = binary.left.as_ref().and_then(Place::of);
                let left_over = place
                    .filter(|_| binary.right.as_ref().is_some_and(positive))
                    .and_then(|place| Some((place, self.known(&env, place)?.without_null())))
                    .filter(|(_, known)| known.is_int() || known.is(&Atom::Float));
                let (mut holds, fails) =
                    self.unclear_comparison(condition, binary.left.as_ref(), binary.right.as_ref(), env);
                // null is greater than no number
                if let (Some(holds), Some((place, known))) = (&mut holds, left_over) {
                    holds.narrow(place, Some(known));
                }
                (holds, fails)
            }
            Node::ExprBinaryGreaterOrEqual(binary) => {
                self.unclear_comparison(condition, binary.left.as_ref(), binary.right.as_ref(), env)
            }
            Node::ExprBinarySmaller(binary) => {
                self.unclear_comparison(condition, binary.left.as_ref(), binary.right.as_ref(), env)
            }
            Node::ExprBinarySmallerOrEqual(binary) => {
                self.unclear_comparison(condition, binary.left.as_ref(), binary.right.as_ref(), env)
            }
            Node::ExprFunctionCall(call) => self.narrow_check(condition, call, env),
            _ => self.unclear(condition, env),
        }
    }

    fn narrow_instance(&mut self, check: &ExprInstanceOf<'a>, env: Env<'a>) -> Split<'a> {
        match (&check.expr, &check.class) {
            (Some(checked), Some(class)) => self.instance_of(checked, class, env),
            _ => both(env),
        }
    }

    /// Narrows what is checked to an instance of the class, or to anything else.
    pub(super) fn instance_of(&mut self, checked: &Node<'a>, class: &Node<'a>, env: Env<'a>) -> Split<'a> {
        let Some(place) = subject(checked) else {
            return both(env);
        };
        let Some(target) = self.class_atom(class) else {
            return self.split(env, place, |_| (None, None));
        };
        let intersected = match place {
            Place::Variable(_) => self
                .known(&env, place)
                .map(|known| known.without_null())
                .filter(|objects| objects.is_object() && self.instances(objects, &target).is_none()),
            _ => None,
        };
        let (mut holds, fails) = self.split(env, place, |known| {
            let Some(known) = known else {
                return (Some(target.clone().into()), None);
            };
            (
                self.instances(known, &target),
                Some(known.keep(|atom| !self.is_instance(atom, &target))),
            )
        });
        if let (Some(env), Some(objects), Place::Variable(name)) = (&mut holds, intersected, place) {
            env.intersected.insert(name, objects);
        }
        // an instance of both classes at least is one of the checked
        if let (Some(env), Place::Variable(name)) = (&mut holds, place)
            && self.facts.tracks_bound(name)
        {
            env.set_bound(name, Some(target.into()));
        }
        (holds, fails)
    }

    /// What a check assigned to a variable proves of the other variables, `$isNew = null === $handler`: the types it
    /// leaves them where it holds and where it fails. Read before the variable is written.
    pub(super) fn assigned_condition(
        &mut self,
        target: Option<&Node<'a>>,
        value: Option<&Node<'a>>,
        known: Option<&Type>,
    ) -> Option<(&'a str, Condition<'a>)> {
        let (Some(Node::ExprVariable(variable)), Some(value)) = (target, value) else {
            return None;
        };
        let name = identifier_name(variable.name.as_ref()).filter(|name| self.facts.tracks(name))?;
        if !known.is_some_and(Type::is_bool) || mentions(value, name) {
            return None;
        }
        let env = self.env.clone()?;
        let (holds, fails) = self.narrow(value, Some(env.clone()));
        let narrowed = |side: Option<Env<'a>>| -> Option<Vec<(&'a str, Type)>> {
            let side = side?;
            let mut narrowed: Vec<_> = side
                .variables
                .iter()
                .filter(|(variable, known)| env.variables.get(*variable) != Some(*known) && !known.is_never())
                .map(|(variable, known)| (*variable, known.clone()))
                .collect();
            narrowed.sort_by_key(|(variable, _)| *variable);
            Some(narrowed)
        };
        let condition = Condition {
            holds: narrowed(holds)?,
            fails: narrowed(fails)?,
        };
        (!condition.holds.is_empty() || !condition.fails.is_empty()).then_some((name, condition))
    }

    /// Goes on as if the condition held.
    pub(super) fn assume(&mut self, condition: &Node<'a>) {
        let before = self.env.clone();
        let (holds, _) = self.condition(condition);
        self.env = holds.or(before);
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
            } else if !self.are_unrelated_classes(atom, target) {
                return None;
            }
        }
        // the object an iterable holds is a Traversable
        let traversable = Atom::class("Traversable");
        for atom in known.atoms() {
            match atom {
                Atom::Iterable(_) if self.is_instance(target, &traversable) => left.push(target.clone()),
                Atom::Iterable(_) | Atom::Callable => return None,
                _ => {}
            }
        }
        Some(left.into_iter().collect())
    }

    /// Whether both are classes, no interface, neither below the other, so no object is of both.
    fn are_unrelated_classes(&self, atom: &Atom, target: &Atom) -> bool {
        let is_class = |atom: &Atom| matches!(atom, Atom::Class(name) if self.signatures.is_some_and(|signatures| signatures.is_class(name)));
        is_class(atom) && is_class(target)
    }

    pub(super) fn is_instance(&self, atom: &Atom, target: &Atom) -> bool {
        // an object of every class of an intersection is one of each
        if let Atom::Intersection(names) = target {
            return atom == target
                || names
                    .iter()
                    .all(|name| self.is_instance(atom, &Atom::Class(name.clone())));
        }
        if let Atom::Intersection(names) = atom {
            return names
                .iter()
                .any(|name| self.is_instance(&Atom::Class(name.clone()), target));
        }
        let class_name = |atom: &Atom| match atom {
            Atom::Class(name) => Some(name.to_string()),
            Atom::Static if !self.class.name.is_empty() => Some(self.class.name.clone()),
            _ => None,
        };
        atom.is_subtype_of(target)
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
        let Some(place) = checked else {
            return self.unclear(condition, env);
        };
        let left_over = self.known(&env, place).map(|known| known.truthy());
        let (holds, _) = self.unclear(condition, env.clone());
        let (_, fails) = self.split(env, place, |_| (None, left_over));
        (holds, fails)
    }

    fn narrow_identical(&mut self, left: Option<&Node<'a>>, right: Option<&Node<'a>>, env: Env<'a>) -> Split<'a> {
        let (Some(left), Some(right)) = (left, right) else {
            return both(env);
        };
        // `$value?->name !== null` proves the value too
        for (checked, literal) in [(left, right), (right, left)] {
            if is_null(literal)
                && let Some(place) = nullsafe_object(checked)
            {
                return self.split(env, place, |known| (known.cloned(), known.map(Type::without_null)));
            }
        }
        let (checked, literal) = if subject(left).is_some() {
            (left, right)
        } else {
            (right, left)
        };
        let Some(place) = subject(checked) else {
            return both(env);
        };
        // any other value of the type is left on the other side
        let scalar = match literal {
            Node::ScalarString(_) => Some(Atom::String),
            Node::ScalarLnumber(_) => Some(Atom::Int),
            Node::ScalarDnumber(_) => Some(Atom::Float),
            // PHPStan reads a constant by its literal value
            Node::ExprClassConstFetch(_) | Node::ExprConstFetch(_) => match self.types.get(&node_id(literal)) {
                Some(known) => match known.atoms() {
                    [atom @ (Atom::String | Atom::Int | Atom::Float)] => Some(atom.clone()),
                    _ => None,
                },
                None => None,
            },
            _ => None,
        };
        if let Some(scalar) = scalar {
            // an int that is not the literal is one of the ranges around it
            let int_value = matches!(literal, Node::ScalarLnumber(_))
                .then(|| literal_of(literal).value.parse::<i64>().ok())
                .flatten();
            return self.split(env, place, |known| {
                let is_literal = |member: &Atom| match (member, int_value) {
                    (Atom::IntRange(..), Some(value)) => !Type::from(member.clone()).excludes_int(value),
                    _ => *member == scalar,
                };
                let holds = known.map_or_else(|| scalar.clone().into(), |known| known.keep(is_literal));
                let fails = match int_value {
                    Some(value) => known.map(|known| known.without_int(value)),
                    None => known.cloned(),
                };
                (Some(holds), fails)
            });
        }
        let atom = if is_null(literal) {
            Atom::Null
        } else {
            match bool_literal(literal) {
                Some(true) => Atom::True,
                Some(false) => Atom::False,
                None => return self.unclear(checked, env),
            }
        };
        let (mut holds, mut fails) = self.split(env, place, |known| match known {
            Some(known) => (
                Some(known.keep(|member| *member == atom)),
                Some(known.keep(|member| *member != atom)),
            ),
            None => (Some(atom.clone().into()), None),
        });
        if atom == Atom::Null {
            // null is no object the variable is documented as
            if let (Some(holds), Place::Variable(name)) = (&mut holds, place) {
                holds.documented.remove(name);
            }
            if let Some(fails) = &mut fails {
                fails.prove_not_null(place);
            }
        }
        (holds, fails)
    }

    /// Stops knowing a checked variable PHPStan narrows further than the pass: one that may hold several types.
    pub(super) fn forget_union(&mut self, expr: &Node<'a>) {
        if let Some(place) = subject(expr)
            && let Some(mut env) = self.env.take()
        {
            self.forget(&mut env, place);
            self.env = Some(env);
        }
    }

    pub(super) fn forget_unions_in(&mut self, expr: &Node<'a>) {
        if let Some(mut env) = self.env.take() {
            self.forget_mentioned(expr, &mut env);
            self.env = Some(env);
        }
    }

    /// `is_string($value)` and alike.
    fn narrow_check(&self, condition: &Node<'a>, call: &ExprFunctionCall<'a>, env: Env<'a>) -> Split<'a> {
        // without a match the array is empty, and PHPStan reads no item of it
        if let Some(matches) = super::calls::preg_matches(call) {
            let (holds, mut fails) = self.unclear(condition, env);
            if let Some(fails) = &mut fails {
                fails.narrow(Place::Variable(matches), Some(Atom::ARRAY.into()));
            }
            return (holds, fails);
        }
        // PHPStan reads the array of `array_key_exists()` as an array either way, where nothing told its type
        if single_name_part(call.function.as_ref()).is_some_and(|part| {
            let name = text(part.value);
            name.eq_ignore_ascii_case("array_key_exists") || name.eq_ignore_ascii_case("key_exists")
        }) && let Some([Node::Argument(key), Node::Argument(array)]) = call.args.as_deref()
            && key.name.is_none()
            && key.variadic_tkn.is_none()
            && array.name.is_none()
            && array.variadic_tkn.is_none()
            && let Some(place @ Place::Variable(_)) = array.expr.as_ref().and_then(subject)
            && self.known(&env, place).is_none()
        {
            return self.split(env, place, |_| (Some(Atom::ARRAY.into()), Some(Atom::ARRAY.into())));
        }
        if let Some((place @ Place::Variable(name), class)) = self.subclass_check(call, &env) {
            let narrowed = Type::from(Atom::ClassString(Some(class)));
            let (mut holds, fails) = self.split(env, place, |known| (Some(narrowed.clone()), known.cloned()));
            if let Some(holds) = &mut holds
                && holds.documented.contains_key(name)
            {
                holds.documented.insert(name, narrowed);
            }
            return (holds, fails);
        }
        if let Some(split) = self.countable_check(call, &env) {
            return split;
        }
        if let Some(place) = self.callable_check(call, &env) {
            let is_callable = |atom: &Atom| *atom == Atom::Callable;
            return self.split(env, place, |known| {
                (
                    known.map(|known| known.keep(is_callable)),
                    known.map(|known| known.keep(|atom| !is_callable(atom))),
                )
            });
        }
        let checked = single_name_part(call.function.as_ref()).and_then(|part| {
            Some(match text(part.value).to_ascii_lowercase().as_str() {
                "is_string" => Type::from(Atom::String),
                "is_int" | "is_integer" | "is_long" => Atom::Int.into(),
                "is_float" | "is_double" => Atom::Float.into(),
                "is_bool" => Type::bool(),
                // a list on success, any value still on failure
                "is_array" | "array_is_list" => Atom::ARRAY.into(),
                "is_null" => Atom::Null.into(),
                "is_scalar" => Type::parse("int|float|string|bool")?,
                "is_object" => Atom::Object.into(),
                "is_resource" => Atom::Resource.into(),
                // a class-string on success, any value still on failure
                "class_exists" | "interface_exists" | "trait_exists" | "enum_exists" => Atom::String.into(),
                _ => return None,
            })
        });
        let (Some(checked), Some([Node::Argument(argument)])) = (checked, call.args.as_deref()) else {
            let fails = self.not_numeric(call, &env);
            let number = self.number(call, &env);
            let (mut holds, unclear) = self.unclear(condition, env);
            if let (Some(holds), Some((place, known))) = (&mut holds, number) {
                holds.narrow(place, Some(known));
            }
            return (holds, fails.or(unclear));
        };
        let Some(place) = argument.expr.as_ref().and_then(subject) else {
            return both(env);
        };
        let holds_only = single_name_part(call.function.as_ref()).is_some_and(|part| {
            let name = text(part.value).to_ascii_lowercase();
            name == "array_is_list" || name.ends_with("_exists")
        });
        self.narrow_to(env, place, &checked, &checked, holds_only)
    }

    /// `is_countable($value)` of a variable only its docblock types, as `int|array|\\Countable`: PHPStan reads it as
    /// the arrays and `Countable` where it holds, as the other members where it fails.
    fn countable_check(&self, call: &ExprFunctionCall<'a>, env: &Env<'a>) -> Option<Split<'a>> {
        let part = single_name_part(call.function.as_ref())?;
        if !text(part.value).eq_ignore_ascii_case("is_countable") {
            return None;
        }
        let Some([Node::Argument(argument)]) = call.args.as_deref() else {
            return None;
        };
        if argument.name.is_some() || argument.variadic_tkn.is_some() {
            return None;
        }
        let place @ Place::Variable(name) = argument.expr.as_ref().and_then(subject)? else {
            return None;
        };
        let documented = env.documented.get(name)?;
        if self.known(env, place).is_some() {
            return None;
        }
        let is_countable = |atom: &Atom| {
            atom.is_array() || matches!(atom, Atom::Class(class) if class.eq_ignore_ascii_case("Countable"))
        };
        // another class may be countable or not
        if documented
            .atoms()
            .iter()
            .any(|atom| atom.is_object() && !is_countable(atom))
        {
            return None;
        }
        let side = |kept: Type| {
            let mut env = env.clone();
            if kept.is_never() {
                return None;
            }
            env.documented.insert(name, kept);
            Some(env)
        };
        Some((
            side(documented.keep(is_countable)),
            side(documented.keep(|atom| !is_countable(atom))),
        ))
    }

    /// The variable `is_callable($value)` checks, where it holds a callable or values that never are one: numbers,
    /// bools and null. A string, an array or an object may be callable or not.
    fn callable_check(&self, call: &ExprFunctionCall<'a>, env: &Env<'a>) -> Option<Place<'a>> {
        let part = single_name_part(call.function.as_ref())?;
        if !text(part.value).eq_ignore_ascii_case("is_callable") {
            return None;
        }
        let Some([Node::Argument(argument)]) = call.args.as_deref() else {
            return None;
        };
        if argument.name.is_some() || argument.variadic_tkn.is_some() {
            return None;
        }
        let place @ Place::Variable(_) = argument.expr.as_ref().and_then(subject)? else {
            return None;
        };
        let known = self.known(env, place)?;
        let atoms = known.atoms();
        (atoms.contains(&Atom::Callable)
            && atoms.iter().all(|atom| {
                matches!(
                    atom.base(),
                    Atom::Callable | Atom::Int | Atom::Float | Atom::True | Atom::False | Atom::Null
                )
            }))
        .then_some(place)
    }

    /// The string variable and the class of `is_subclass_of($name, Foo::class)`, which PHPStan narrows to a
    /// `class-string<Foo>` where it holds.
    fn subclass_check(&self, call: &ExprFunctionCall<'a>, env: &Env<'a>) -> Option<(Place<'a>, Rc<str>)> {
        let part = single_name_part(call.function.as_ref())?;
        if !text(part.value).eq_ignore_ascii_case("is_subclass_of") {
            return None;
        }
        let arguments = call.args.as_deref()?;
        fn plain<'t, 'a>(argument: &'t Node<'a>) -> Option<&'t Node<'a>> {
            match argument {
                Node::Argument(argument) if argument.name.is_none() && argument.variadic_tkn.is_none() => {
                    argument.expr.as_ref()
                }
                _ => None,
            }
        }
        let (checked, class) = match arguments {
            [checked, class] => (plain(checked)?, plain(class)?),
            [checked, class, allow_string] if plain(allow_string).and_then(bool_literal) == Some(true) => {
                (plain(checked)?, plain(class)?)
            }
            _ => return None,
        };
        let place = subject(checked).filter(|place| matches!(place, Place::Variable(_)))?;
        // a string, maybe documented as a `class-string`
        if self
            .known(env, place)
            .is_none_or(|known| known.is_never() || !known.atoms().iter().all(|atom| atom.base() == Atom::String))
        {
            return None;
        }
        let Node::ExprClassConstFetch(fetch) = class else {
            return None;
        };
        if !identifier_name(fetch.r#const.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("class")) {
            return None;
        }
        match fetch.class.as_ref().and_then(|class| self.class_atom(class))? {
            Atom::Class(class) => Some((place, class)),
            _ => None,
        }
    }

    /// The path a failed `is_numeric()` of a variable takes: it holds no int and no float, a string may still
    /// be one. None for another check.
    fn not_numeric(&self, call: &ExprFunctionCall<'a>, env: &Env<'a>) -> Option<Env<'a>> {
        let part = single_name_part(call.function.as_ref())?;
        let Some([Node::Argument(argument)]) = call.args.as_deref() else {
            return None;
        };
        let place = argument.expr.as_ref().and_then(Place::of)?;
        if !text(part.value).eq_ignore_ascii_case("is_numeric") || !matches!(place, Place::Variable(_)) {
            return None;
        }
        let numbers: Type = [Atom::Int, Atom::Float].into_iter().collect();
        let (_, fails) = self.narrow_to(env.clone(), place, &numbers, &numbers, false);
        fails
    }

    /// What `is_numeric()` leaves of a variable that holds no string: an int or a float. None for another check.
    fn number(&self, call: &ExprFunctionCall<'a>, env: &Env<'a>) -> Option<(Place<'a>, Type)> {
        let part = single_name_part(call.function.as_ref())?;
        let Some([Node::Argument(argument)]) = call.args.as_deref() else {
            return None;
        };
        let place = argument.expr.as_ref().and_then(Place::of)?;
        let known = self.known(env, place)?;
        let may_be_string = |atom: &Atom| matches!(atom.base(), Atom::String | Atom::Callable);
        if !text(part.value).eq_ignore_ascii_case("is_numeric") || known.atoms().iter().any(may_be_string) {
            return None;
        }
        let number = known.keep(|atom| matches!(atom.base(), Atom::Int | Atom::Float));
        (!number.is_never()).then_some((place, number))
    }

    /// Narrows a place to a type where a check holds, and by the failed type where it does not.
    pub(super) fn narrow_to(
        &self,
        env: Env<'a>,
        place: Place<'a>,
        checked: &Type,
        failed: &Type,
        holds_only: bool,
    ) -> Split<'a> {
        // what earlier checks ruled out of a variable of unknown type
        let unknown = match place {
            Place::Variable(name) if self.known(&env, place).is_none() && !holds_only && !checked.is(&Atom::Object) => {
                Some((name, env.excluded.get(name).cloned().unwrap_or_default()))
            }
            _ => None,
        };
        let excluded = unknown
            .as_ref()
            .map(|(_, excluded)| excluded.as_slice())
            .unwrap_or_default();
        let (holds, mut fails) = self.split(env, place, |known| {
            if checked.is(&Atom::Object) {
                return match known {
                    None => (Some(checked.clone()), None),
                    Some(known)
                        if known
                            .atoms()
                            .iter()
                            .any(|atom| matches!(atom, Atom::Iterable(_) | Atom::Callable)) =>
                    {
                        (None, None)
                    }
                    Some(known) => (
                        Some(known.keep(Atom::is_object)),
                        Some(known.keep(|atom| !atom.is_object())),
                    ),
                };
            }
            if holds_only {
                return (Some(checked.clone()), known.cloned());
            }
            let Some(known) = known else {
                return (Some(checked.keep(|atom| !excluded.contains(&atom.base()))), None);
            };
            // an iterable is an array or a Traversable
            if checked.atoms() == [Atom::ARRAY] && known.atoms() == [Atom::ITERABLE] {
                return (Some(checked.clone()), Some(Atom::class("Traversable").into()));
            }
            // an iterable or a callable may be an array or a string too: the check tells which, a failed one little
            if known
                .atoms()
                .iter()
                .any(|atom| matches!(atom, Atom::Iterable(_) | Atom::Callable))
            {
                let narrowed = checked.is(&Atom::String) || checked.is(&Atom::ARRAY);
                return (narrowed.then(|| checked.clone()), None);
            }
            (
                Some(known.keep(|atom| checked.atoms().contains(&atom.base()))),
                Some(known.keep(|atom| !failed.atoms().contains(&atom.base()))),
            )
        });
        if let (Some((name, mut excluded)), Some(fails)) = (unknown, &mut fails) {
            excluded.extend(failed.atoms().iter().map(Atom::base));
            fails.excluded.insert(name, excluded);
        }
        (holds, fails)
    }

    /// Narrows one place on either side. A side left without a type cannot be taken.
    fn split(
        &self,
        env: Env<'a>,
        place: Place<'a>,
        narrow: impl FnOnce(Option<&Type>) -> (Option<Type>, Option<Type>),
    ) -> Split<'a> {
        let (holds, fails) = narrow(self.known(&env, place).as_ref());
        let side = |value: Option<Type>| {
            if value.as_ref().is_some_and(Type::is_never) {
                return None;
            }
            let mut env = env.clone();
            env.narrow(place, value);
            Some(env)
        };
        (side(holds), side(fails))
    }

    /// Both sides of a check the pass does not follow.
    fn unclear(&self, condition: &Node<'a>, mut env: Env<'a>) -> Split<'a> {
        self.forget_mentioned(condition, &mut env);
        both(env)
    }

    /// `$count < $limit` and alike: PHPStan narrows an int to the bounds of the other side, so a union of int ranges
    /// stays what it is against a plain `int`, which has none.
    fn unclear_comparison(
        &self,
        condition: &Node<'a>,
        left: Option<&Node<'a>>,
        right: Option<&Node<'a>>,
        mut env: Env<'a>,
    ) -> Split<'a> {
        let is_plain_int = |node: &Node<'a>| {
            self.types
                .get(&node_id(node))
                .is_some_and(|known| known.atoms() == [Atom::Int])
        };
        let kept: Vec<usize> = match (left, right) {
            (Some(left), Some(right)) => [(left, right), (right, left)]
                .into_iter()
                .filter(|(checked, other)| {
                    is_plain_int(other)
                        && Place::of(checked)
                            .is_some_and(|place| self.known(&env, place).is_some_and(|known| known.is_int()))
                })
                .map(|(checked, _)| node_id(checked))
                .collect(),
            _ => Vec::new(),
        };
        walk(condition, &mut |node| {
            if let Some(place) = Place::of(node)
                && !kept.contains(&node_id(node))
            {
                self.forget(&mut env, place);
            }
        });
        both(env)
    }

    fn forget_mentioned(&self, expr: &Node<'a>, env: &mut Env<'a>) {
        walk(expr, &mut |node| {
            if let Some(place) = Place::of(node) {
                self.forget(env, place);
            }
        });
    }

    fn forget(&self, env: &mut Env<'a>, place: Place<'a>) {
        if self.known(env, place).is_some_and(|known| known.atoms().len() > 1) {
            env.narrow(place, None);
        }
    }
}

/// Whether the expression reads the variable.
fn mentions(expr: &Node<'_>, name: &str) -> bool {
    let mut found = false;
    walk(expr, &mut |node| {
        if let Node::ExprVariable(variable) = node {
            found |= identifier_name(variable.name.as_ref()) == Some(name);
        }
    });
    found
}

/// The variable, property or item a check is about, `$value` in `($value = find()) !== null`.
fn subject<'a>(expr: &Node<'a>) -> Option<Place<'a>> {
    match expr {
        Node::ExprBrackets(brackets) => subject(brackets.expr.as_ref()?),
        Node::ExprAssign(assign) => subject(assign.var.as_ref()?),
        Node::ExprArrayDimFetch(_) => Place::item(expr),
        _ => Place::of(expr),
    }
}

/// The variable a check proves a non-empty array where it holds: `$items !== []`, `count($items) > 0` and alike.
fn non_empty_check<'a>(condition: &Node<'a>) -> Option<Place<'a>> {
    let is_empty_array = |node: &Node<'a>| match node {
        Node::ExprArray(array) => array.items.as_deref().unwrap_or_default().is_empty(),
        _ => false,
    };
    let is_int =
        |node: &Node<'a>, value: &str| matches!(node, Node::ScalarLnumber(_)) && literal_of(node).value == value;
    let (left, right) = match condition {
        Node::ExprBinaryNotIdentical(binary) => (binary.left.as_ref()?, binary.right.as_ref()?),
        Node::ExprBinaryNotEqual(binary) => (binary.left.as_ref()?, binary.right.as_ref()?),
        Node::ExprBinaryGreater(binary) => {
            let (left, right) = (binary.left.as_ref()?, binary.right.as_ref()?);
            return is_int(right, "0").then(|| counted(left)).flatten();
        }
        Node::ExprBinarySmaller(binary) => {
            let (left, right) = (binary.left.as_ref()?, binary.right.as_ref()?);
            return is_int(left, "0").then(|| counted(right)).flatten();
        }
        Node::ExprBinaryGreaterOrEqual(binary) => {
            let (left, right) = (binary.left.as_ref()?, binary.right.as_ref()?);
            return is_int(right, "1").then(|| counted(left)).flatten();
        }
        Node::ExprBinarySmallerOrEqual(binary) => {
            let (left, right) = (binary.left.as_ref()?, binary.right.as_ref()?);
            return is_int(left, "1").then(|| counted(right)).flatten();
        }
        _ => return None,
    };
    for (checked, other) in [(left, right), (right, left)] {
        if is_empty_array(other) {
            return Place::of(checked).filter(|place| matches!(place, Place::Variable(_)));
        }
        if is_int(other, "0") {
            return counted(checked);
        }
    }
    None
}

/// The variable a `count()` or `sizeof()` call counts.
fn counted<'a>(expr: &Node<'a>) -> Option<Place<'a>> {
    let Node::ExprFunctionCall(call) = expr else {
        return None;
    };
    let name = text(single_name_part(call.function.as_ref())?.value);
    if !name.eq_ignore_ascii_case("count") && !name.eq_ignore_ascii_case("sizeof") {
        return None;
    }
    let [Node::Argument(argument)] = call.args.as_deref()? else {
        return None;
    };
    if argument.name.is_some() || argument.variadic_tkn.is_some() {
        return None;
    }
    Place::of(argument.expr.as_ref()?).filter(|place| matches!(place, Place::Variable(_)))
}

/// The variable or property a nullsafe fetch or call reads from.
fn nullsafe_object<'a>(expr: &Node<'a>) -> Option<Place<'a>> {
    match expr {
        Node::ExprNullsafePropertyFetch(fetch) => subject(fetch.var.as_ref()?),
        Node::ExprNullsafeMethodCall(call) => subject(call.var.as_ref()?),
        _ => None,
    }
}

fn both(env: Env<'_>) -> Split<'_> {
    (Some(env.clone()), Some(env))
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

/// What PHPStan reads a value of any type a check proves falsy as, in the order it writes the native types.
fn falsy_of_any_type() -> Type {
    [
        Atom::False,
        Atom::Int,
        Atom::Float,
        Atom::String,
        Atom::ARRAY,
        Atom::Null,
    ]
    .into_iter()
    .collect()
}
