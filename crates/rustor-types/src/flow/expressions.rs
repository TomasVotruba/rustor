//! Types the expressions and applies what they write.

use std::collections::HashMap;
use std::rc::Rc;

use php_parser::ast::{ExprArray, ExprClosure, ExprConstFetch, ExprInstanceOf, Node};
use php_parser::visitor::nsresolver::resolved_name;
use php_parser::visitor::walk::for_each_child;

use super::facts::Facts;
use super::statements::declared_type;
use super::{Atom, ClosureReturn, Env, Flow, Items, Place, Type, join};
use crate::callarg::is_first_class_callable;
use crate::classsignature::{ConstantScalar, literal_of};
use crate::funccall::single_name_part;
use crate::nativeclass;
use crate::nativefunction;
use crate::nodeutil::{identifier_name, node_id, text};

/// A binary operator on numbers.
#[derive(Clone, Copy, PartialEq)]
enum Math {
    /// `+`, `-` and `*`
    Keep,
    /// `/`, that may turn two ints into a float
    Widen,
    /// `**`, like `/`, but PHPStan puts the float first
    Pow,
    /// `%`, `<<` and `>>`
    Int,
}

impl<'a> Flow<'a, '_> {
    pub(super) fn optional(&mut self, expr: Option<&Node<'a>>) -> Option<Type> {
        self.expression(expr?)
    }

    /// Walks an expression, records its type and returns it.
    pub(super) fn expression(&mut self, expr: &Node<'a>) -> Option<Type> {
        self.env.as_ref()?;
        let found = self.infer(expr);
        if writes_or_calls(expr)
            && let Some(env) = &mut self.env
        {
            env.items.clear();
        }
        self.record(expr, found)
    }

    /// Records the type of a walked expression and returns it.
    fn record(&mut self, expr: &Node<'a>, found: Option<Type>) -> Option<Type> {
        if self.aside {
            let bound = found.clone().or_else(|| self.bound(expr));
            self.record_bound(expr, bound);
            return found;
        }
        match &found {
            Some(found) => {
                self.bounds.remove(&node_id(expr));
                self.types.insert(node_id(expr), found.clone());
            }
            // an earlier round of a loop may have known more
            None => {
                self.types.remove(&node_id(expr));
                let bound = self.bound(expr);
                self.record_bound(expr, bound);
            }
        }
        if let Node::ExprVariable(variable) = expr
            && let Some(name) = identifier_name(variable.name.as_ref())
        {
            // an earlier round of a loop may have known one
            match self.env.as_ref().and_then(|env| env.values.get(name)) {
                Some(value) => self.values.insert(node_id(expr), *value),
                None => self.values.remove(&node_id(expr)),
            };
        }
        if let Node::ExprVariable(variable) = expr
            && let Some(name) = identifier_name(variable.name.as_ref())
            && self.env.as_ref().is_some_and(|env| env.maybe_undefined.contains(name))
        {
            self.maybe_undefined.insert(node_id(expr));
        }
        found
    }

    /// Records the type PHPStan reads a property fetch as by the `@var` of the property; None for none.
    pub(super) fn document(&mut self, expr: &Node<'a>, documented: Option<Type>) {
        if self.aside {
            return;
        }
        match documented {
            Some(documented) => self.documented.insert(node_id(expr), documented),
            None => self.documented.remove(&node_id(expr)),
        };
    }

    /// Notes whether a method call is typed by the native return type of the method it reaches, no template.
    fn note_declared_call(&mut self, expr: &Node<'a>, object: Option<&Type>, method: Option<&Node<'_>>) {
        if self.aside {
            return;
        }
        if self.declares_return(object, method) {
            self.natively_declared_calls.insert(node_id(expr));
        } else {
            self.natively_declared_calls.remove(&node_id(expr));
        }
    }

    /// The class of a walked expression PHPStan reads as one `class-string<Foo>`, as the `$type` of `$type::cases()`.
    pub(super) fn class_string_class(&self, expr: &Node<'_>) -> Option<Atom> {
        let known = self
            .documented
            .get(&node_id(expr))
            .or_else(|| self.types.get(&node_id(expr)))?;
        match known.atoms() {
            [Atom::ClassString(Some(class))] => Some(Atom::Class(Rc::clone(class))),
            _ => None,
        }
    }

    /// Records the bound of an expression, or of a target as it is once written.
    pub(super) fn record_bound(&mut self, expr: &Node<'a>, bound: Option<Type>) {
        match bound.filter(|bound| !bound.is_never()) {
            Some(bound) => self.bounds.insert(node_id(expr), bound),
            None => self.bounds.remove(&node_id(expr)),
        };
    }

    fn infer(&mut self, expr: &Node<'a>) -> Option<Type> {
        match expr {
            Node::ExprBrackets(brackets) => self.optional(brackets.expr.as_ref()),
            Node::ExprErrorSuppress(suppress) => self.optional(suppress.expr.as_ref()),
            Node::ExprVariable(variable) => match identifier_name(variable.name.as_ref())? {
                "$this" => {
                    // a check of `$this` narrows it to the checked class, as PHPStan's intersection prints
                    let is_own = self.this.is_none() && self.class.has_this;
                    let narrowed = if is_own { self.read("$this") } else { None };
                    narrowed.or_else(|| self.this())
                }
                // an array of known items tells its item reads only: PHPStan may know more of the array itself
                name => {
                    let known = self.read(name);
                    let documented = self
                        .env
                        .as_ref()
                        .and_then(|env| env.documented.get(name))
                        .cloned()
                        .or_else(|| known.clone().filter(Type::has_items));
                    self.document(expr, documented);
                    known.filter(|known| !known.has_items())
                }
            },
            Node::ScalarLnumber(_) => Some(Atom::Int.into()),
            Node::ScalarDnumber(_) => Some(Atom::Float.into()),
            Node::ScalarString(_) => Some(Atom::String.into()),
            Node::ScalarMagicConstant(constant) => {
                let is_line = text(constant.value).eq_ignore_ascii_case("__LINE__");
                Some(if is_line { Atom::Int } else { Atom::String }.into())
            }
            Node::ScalarEncapsed(_) | Node::ScalarHeredoc(_) => self.children(expr, Atom::String.into()),
            Node::ExprArray(array) => {
                let known = self.children(expr, Atom::ARRAY.into());
                let documented = self.literal_items(array);
                self.document(expr, documented);
                known
            }
            Node::ExprCastArray(_) => self.children(expr, Atom::ARRAY.into()),
            Node::ExprCastInt(_) => self.children(expr, Atom::Int.into()),
            Node::ExprCastDouble(_) => self.children(expr, Atom::Float.into()),
            Node::ExprCastString(_) => self.children(expr, Atom::String.into()),
            Node::ExprCastObject(cast) => {
                let operand = cast.expr.as_ref()?;
                let known = self.expression(operand);
                object_cast(known, matches!(operand, Node::ExprVariable(_)))
            }
            Node::ExprBinaryConcat(_) => self.concat_chain(expr),
            Node::ExprInstanceOf(check) => {
                let value = self.children(expr, Type::bool());
                if self.always_instance(check) {
                    Some(Atom::True.into())
                } else {
                    value
                }
            }
            Node::ExprBinaryIdentical(binary) => {
                self.children(expr, Type::bool());
                let differs = self.differs_from_int_literal(binary.left.as_ref(), binary.right.as_ref());
                Some(if differs { Atom::False.into() } else { Type::bool() })
            }
            Node::ExprBinaryNotIdentical(binary) => {
                self.children(expr, Type::bool());
                let differs = self.differs_from_int_literal(binary.left.as_ref(), binary.right.as_ref());
                Some(if differs { Atom::True.into() } else { Type::bool() })
            }
            Node::ExprCastBool(_)
            | Node::ExprBinaryEqual(_)
            | Node::ExprBinaryNotEqual(_)
            | Node::ExprBinaryGreater(_)
            | Node::ExprBinaryGreaterOrEqual(_)
            | Node::ExprBinarySmaller(_)
            | Node::ExprBinarySmallerOrEqual(_)
            | Node::ExprBinaryLogicalXor(_)
            | Node::ExprIsset(_)
            | Node::ExprEmpty(_) => self.children(expr, Type::bool()),
            Node::ExprBinarySpaceship(_) => self.children(expr, Atom::Int.into()),
            Node::ExprBooleanNot(_)
            | Node::ExprBinaryBooleanAnd(_)
            | Node::ExprBinaryBooleanOr(_)
            | Node::ExprBinaryLogicalAnd(_)
            | Node::ExprBinaryLogicalOr(_) => {
                let (holds, fails) = self.condition(expr);
                self.env = join(holds, fails);
                Some(Type::bool())
            }
            Node::ExprConstFetch(fetch) => {
                let name = text(single_name_part(fetch.r#const.as_ref())?.value);
                let atom = match name.to_ascii_lowercase().as_str() {
                    "true" => Atom::True,
                    "false" => Atom::False,
                    "null" => Atom::Null,
                    _ => {
                        let Some(known) = self.constant(fetch) else {
                            return Type::parse(nativefunction::constant_type(name)?);
                        };
                        if known.is_non_numeric_string {
                            self.non_numeric.insert(node_id(expr));
                        }
                        return Type::parse(known.type_name);
                    }
                };
                Some(atom.into())
            }
            Node::ExprClassConstFetch(fetch) => {
                let named = matches!(
                    fetch.class,
                    Some(Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_) | Node::Identifier(_))
                );
                let object = if named {
                    None
                } else {
                    self.optional(fetch.class.as_ref())
                };
                let name = identifier_name(fetch.r#const.as_ref())?;
                if name.eq_ignore_ascii_case("class") {
                    return if named {
                        Some(Atom::String.into())
                    } else {
                        class_name_of(&object?)
                    };
                }
                let class = resolved_name(fetch.class.as_ref()?)?;
                let own = !self.class.name.is_empty()
                    && class.trim_start_matches('\\').eq_ignore_ascii_case(&self.class.name);
                let class = if class.eq_ignore_ascii_case("self") || own {
                    if let Some(known) = self.class.constants.get(name).cloned() {
                        if self.class.non_numeric_constants.contains(name) {
                            self.non_numeric.insert(node_id(expr));
                        }
                        return Some(known);
                    }
                    self.class.name.clone()
                } else if class.eq_ignore_ascii_case("parent") {
                    self.class.parent.clone()
                } else {
                    class.to_string()
                };
                if class.is_empty() || class.eq_ignore_ascii_case("static") {
                    return None;
                }
                nativeclass::constant_type(&class, name)
                    .and_then(Type::parse)
                    .or_else(|| self.project_constant(expr, &class, name))
            }
            Node::ExprAssign(assign) => {
                let value = self.optional(assign.expr.as_ref());
                let bound = assign.expr.as_ref().and_then(|expr| self.bound_at(expr));
                let target = assign.var.as_ref()?;
                let items = self.held_items(target);
                let condition = self.assigned_condition(Some(target), assign.expr.as_ref(), value.as_ref());
                self.assign(target, value.clone(), bound);
                self.hold(assign.var.as_ref(), assign.expr.as_ref());
                if let (Some((name, condition)), Some(env)) = (condition, &mut self.env) {
                    env.conditions.insert(name, Rc::new(condition));
                }
                if let Some((name, items)) = items {
                    self.write_item(name, items, target, assign.expr.as_ref());
                }
                value
            }
            Node::ExprAssignReference(assign) => {
                self.optional(assign.expr.as_ref());
                None
            }
            Node::ExprAssignCoalesce(assign) => {
                let target = assign.var.as_ref()?;
                let (value, _) = self.coalesce(target, assign.expr.as_ref()?, true);
                let bound = self.bound(expr);
                self.assign(target, value.clone(), bound);
                value
            }
            Node::ExprAssignConcat(assign) => self.compound(assign.var.as_ref()?, assign.expr.as_ref()?, concat),
            Node::ExprAssignPlus(assign) => {
                let mixed = is_untyped_read(assign.expr.as_ref()?);
                self.compound(assign.var.as_ref()?, assign.expr.as_ref()?, |left, right| match right {
                    None if mixed => with_mixed(left?),
                    _ => plus(left?, right?),
                })
            }
            Node::ExprAssignMinus(assign) => {
                let mixed = is_untyped_read(assign.expr.as_ref()?);
                self.compound(assign.var.as_ref()?, assign.expr.as_ref()?, |l, r| match r {
                    None if mixed => with_mixed(l?),
                    _ => math(Math::Keep, l?, r?),
                })
            }
            Node::ExprAssignMul(assign) => {
                let mixed = is_untyped_read(assign.expr.as_ref()?);
                self.compound(assign.var.as_ref()?, assign.expr.as_ref()?, |l, r| match r {
                    None if mixed => with_mixed(l?),
                    _ => math(Math::Keep, l?, r?),
                })
            }
            Node::ExprAssignDiv(assign) => {
                let mixed = is_untyped_read(assign.expr.as_ref()?);
                self.compound(assign.var.as_ref()?, assign.expr.as_ref()?, |l, r| match r {
                    None if mixed => with_mixed(l?),
                    _ => math(Math::Widen, l?, r?),
                })
            }
            Node::ExprAssignPow(assign) => self.compound(assign.var.as_ref()?, assign.expr.as_ref()?, |l, r| {
                math(Math::Pow, l?, r?)
            }),
            Node::ExprAssignMod(assign) => self.compound(assign.var.as_ref()?, assign.expr.as_ref()?, |l, r| {
                math(Math::Int, l?, r?)
            }),
            Node::ExprAssignShiftLeft(assign) => self.compound(assign.var.as_ref()?, assign.expr.as_ref()?, |l, r| {
                math(Math::Int, l?, r?)
            }),
            Node::ExprAssignShiftRight(assign) => self.compound(assign.var.as_ref()?, assign.expr.as_ref()?, |l, r| {
                math(Math::Int, l?, r?)
            }),
            Node::ExprAssignBitwiseAnd(assign) => {
                self.compound(assign.var.as_ref()?, assign.expr.as_ref()?, |l, r| bitwise(l?, r?))
            }
            Node::ExprAssignBitwiseOr(assign) => {
                self.compound(assign.var.as_ref()?, assign.expr.as_ref()?, |l, r| bitwise(l?, r?))
            }
            Node::ExprAssignBitwiseXor(assign) => {
                self.compound(assign.var.as_ref()?, assign.expr.as_ref()?, |l, r| bitwise(l?, r?))
            }
            Node::ExprBinaryPlus(binary) => {
                let (left, right) = self.operands(binary.left.as_ref(), binary.right.as_ref());
                plus(&left?, &right?)
            }
            Node::ExprBinaryMinus(binary) => self.math(Math::Keep, binary.left.as_ref(), binary.right.as_ref()),
            Node::ExprBinaryMul(binary) => self.math(Math::Keep, binary.left.as_ref(), binary.right.as_ref()),
            Node::ExprBinaryDiv(binary) => self.math(Math::Widen, binary.left.as_ref(), binary.right.as_ref()),
            Node::ExprBinaryPow(binary) => self.math(Math::Pow, binary.left.as_ref(), binary.right.as_ref()),
            Node::ExprBinaryMod(binary) => {
                let (left, right) = self.operands(binary.left.as_ref(), binary.right.as_ref());
                match right {
                    None if binary.right.as_ref().is_some_and(is_untyped_read) => {
                        left.filter(is_number).map(|_| Atom::Int.into())
                    }
                    _ => math(Math::Int, &left?, &right?),
                }
            }
            Node::ExprBinaryShiftLeft(binary) => self.math(Math::Int, binary.left.as_ref(), binary.right.as_ref()),
            Node::ExprBinaryShiftRight(binary) => self.math(Math::Int, binary.left.as_ref(), binary.right.as_ref()),
            Node::ExprBinaryBitwiseAnd(binary) => {
                let (left, right) = self.operands(binary.left.as_ref(), binary.right.as_ref());
                bitwise(&left?, &right?)
            }
            Node::ExprBinaryBitwiseOr(binary) => {
                let (left, right) = self.operands(binary.left.as_ref(), binary.right.as_ref());
                bitwise(&left?, &right?)
            }
            Node::ExprBinaryBitwiseXor(binary) => {
                let (left, right) = self.operands(binary.left.as_ref(), binary.right.as_ref());
                bitwise(&left?, &right?)
            }
            Node::ExprUnaryMinus(minus) => self.signed_operand(minus.expr.as_ref()).map(negated),
            Node::ExprUnaryPlus(plus) => self.signed_operand(plus.expr.as_ref()),
            Node::ExprPreInc(step) => self.step(step.var.as_ref()).1,
            Node::ExprPreDec(step) => self.step(step.var.as_ref()).1,
            Node::ExprPostInc(step) => self.step(step.var.as_ref()).0,
            Node::ExprPostDec(step) => self.step(step.var.as_ref()).0,
            Node::ExprTernary(ternary) => {
                let condition = ternary.cond.as_ref()?;
                let before = self.env.clone();
                let (holds, fails) = self.condition(condition);
                for (branch, dead) in [
                    (&ternary.if_true, holds.is_none()),
                    (&ternary.if_false, fails.is_none()),
                ] {
                    if dead && before.is_some() {
                        self.last.clone_from(&before);
                        self.unreachable(|flow| {
                            flow.optional(branch.as_ref());
                        });
                    }
                }
                self.env = holds;
                let chosen = match &ternary.if_true {
                    Some(if_true) => self.value(Some(if_true)),
                    None => {
                        let declared = self.declared_calls.get(&node_id(condition)).map(Type::truthy);
                        let known = self.types.get(&node_id(condition)).map(Type::truthy);
                        known.or_else(|| declared.filter(|declared| declared.atoms().len() == 1))
                    }
                };
                let after = self.env.take();
                self.env = fails;
                let other = self.value(ternary.if_false.as_ref());
                self.env = join(after, self.env.take());
                let documented = ternary
                    .if_true
                    .as_ref()
                    .zip(ternary.if_false.as_ref())
                    .and_then(|(if_true, if_false)| self.documented_or_empty(if_true, if_false));
                self.document(expr, documented);
                Some(chosen?.union(&other?))
            }
            Node::ExprBinaryPipe(pipe) => {
                self.children(expr, Type::never());
                self.piped(pipe.right.as_ref()?)
            }
            Node::ExprBinaryCoalesce(coalesce) => {
                let left = coalesce.left.as_ref()?;
                let right = coalesce.right.as_ref()?;
                let (value, throws) = self.coalesce(left, right, false);
                // `$items ?? []` holds the items PHPStan reads the array as
                let is_empty =
                    matches!(right, Node::ExprArray(array) if array.items.as_deref().unwrap_or_default().is_empty());
                let documented = self
                    .documented_value(left)
                    .filter(|_| is_empty)
                    .map(|documented| documented.without_null())
                    .filter(|documented| matches!(documented.atoms(), [Atom::Array(Some(_))]))
                    .or_else(|| self.documented_object_or(left, right));
                self.document(expr, documented);
                if throws
                    && let Some(place) = Place::of(left)
                    && let Some(mut env) = self.env.take()
                {
                    if let Some(known) = self.known(&env, place) {
                        env.narrow(place, Some(known.without_null()));
                    }
                    self.env = Some(env);
                }
                value
            }
            Node::ExprMatch(node) => {
                let is_true = node
                    .expr
                    .as_ref()
                    .is_some_and(|subject| super::statements::bool_literal(subject) == Some(true));
                self.optional(node.expr.as_ref());
                if let Some(subject) = &node.expr {
                    self.forget_union(subject);
                }
                let mut unmatched = self.env.take();
                let mut after = None;
                let mut value = Some(Type::never());
                // the default arm is taken last wherever it stands
                let arms = node.arms.as_deref().unwrap_or_default();
                let is_default = |arm: &&Node<'a>| matches!(arm, Node::MatchArm(arm) if arm.exprs.is_none());
                for arm in arms
                    .iter()
                    .filter(|arm| !is_default(arm))
                    .chain(arms.iter().filter(is_default))
                {
                    let Node::MatchArm(arm) = arm else {
                        continue;
                    };
                    let mut taken = None;
                    for condition in arm.exprs.iter().flatten() {
                        self.env = unmatched.take();
                        if is_true {
                            let (holds, fails) = self.condition(condition);
                            taken = join(taken, holds);
                            unmatched = fails;
                        } else {
                            self.expression(condition);
                            taken = join(taken, self.env.clone());
                            unmatched = self.env.take();
                        }
                    }
                    self.env = if arm.exprs.is_none() { unmatched.take() } else { taken };
                    let result = self.value(arm.return_expr.as_ref());
                    value = value.zip(result).map(|(value, result)| value.union(&result));
                    after = join(self.env.take(), after);
                }
                self.env = after;
                value
            }
            Node::ExprThrow(throw) => {
                self.optional(throw.expr.as_ref());
                self.die();
                Some(Type::never())
            }
            Node::ExprExit(exit) => {
                self.optional(exit.expr.as_ref());
                self.die();
                Some(Type::never())
            }
            Node::ExprClone(clone) => self
                .optional(clone.expr.as_ref())
                .filter(|known| known.atoms().iter().all(Atom::is_object)),
            Node::ExprClosure(closure) => {
                self.note_parameters(expr, closure.params.as_deref());
                let bound = self.enter_bound(expr);
                let returned = self.closure(closure);
                self.note_closure_return(expr, returned, closure.return_type.as_ref());
                if let Some(outer) = bound {
                    self.this = outer;
                }
                Some(Atom::class("Closure").into())
            }
            Node::ExprArrowFunction(function) => {
                self.note_parameters(expr, function.params.as_deref());
                let bound = self.enter_bound(expr);
                let mut env = self.env.clone().unwrap_or_default();
                let parameters = function.params.as_deref().unwrap_or_default();
                self.declare_parameters(parameters, &mut env);
                let facts = Facts::collect(parameters.iter().chain(&function.expr));
                let mut returned = None;
                self.function(facts, env, |flow| {
                    returned = flow.optional(function.expr.as_ref());
                    // a `yield` makes a generator
                    if flow.returns.iter().any(Option::is_none) {
                        returned = None;
                    }
                });
                self.note_closure_return(expr, returned, function.return_type.as_ref());
                if let Some(outer) = bound {
                    self.this = outer;
                }
                Some(Atom::class("Closure").into())
            }
            Node::ExprNew(new) => {
                let class = new.class.as_ref()?;
                if let Node::StmtClass(declaration) = class {
                    self.unknown_arguments(declaration.args.as_deref(), |_, _| true);
                    self.class_like(class);
                    return Some(Atom::class(&crate::scope::class_like_name(class)).into());
                }
                let named = matches!(
                    class,
                    Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_) | Node::Identifier(_)
                );
                let mut atom = self.class_atom(class);
                if atom.is_none() {
                    let known = self.expression(class);
                    // `new $value` makes an object of the class the value holds, else of a class unknown
                    if !named {
                        atom = Some(match known.as_ref().map(Type::atoms) {
                            Some([atom @ (Atom::Class(_) | Atom::Static)]) => atom.clone(),
                            // a `class-string<Foo>` makes a Foo
                            Some([Atom::ClassString(Some(class))]) => Atom::Class(Rc::clone(class)),
                            // PHPStan makes an object of each class name a literal gives
                            _ => match self.named_classes(class) {
                                Some(classes) => {
                                    self.constructor_arguments(None, new.args.as_deref());
                                    return Some(classes);
                                }
                                None => Atom::Object,
                            },
                        });
                    }
                }
                self.constructor_arguments(atom.as_ref(), new.args.as_deref());
                atom.map(Type::from)
            }
            Node::ExprPropertyFetch(fetch) => {
                let object = self.optional(fetch.var.as_ref());
                let Some(property) = identifier_name(fetch.prop.as_ref()) else {
                    self.optional(fetch.prop.as_ref());
                    return None;
                };
                if let Some(place @ Place::Property(variable, _)) = Place::of(expr)
                    && self.facts.tracks_property(variable, property)
                {
                    let env = self.env.as_ref()?;
                    let documented = self
                        .documented_property(env, variable, property)
                        .or_else(|| self.xml_child(fetch.var.as_ref().filter(|var| self.is_xml(var))));
                    let known = self.known(env, place).filter(|known| !known.is_never());
                    self.document(expr, documented);
                    return known;
                }
                let (declared, documented) = match &object {
                    Some(object) => self.property(object, property),
                    None => (None, None),
                };
                let documented =
                    documented.or_else(|| self.xml_child(fetch.var.as_ref().filter(|var| self.is_xml(var))));
                self.document(expr, documented);
                declared
            }
            Node::ExprFunctionCall(call) => self.function_call(expr, call),
            Node::ExprMethodCall(call) => {
                if identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("call")) {
                    self.bind(
                        call.var.as_ref(),
                        call.args.as_deref().and_then(|arguments| arguments.first()),
                    );
                }
                // PHPStan reads a call on `Foo|false|null` by the class, the only member with the method
                let object = self.optional(call.var.as_ref()).map(|object| {
                    let objects = object.keep(Atom::is_object);
                    if objects.is_never() {
                        object.without_null()
                    } else {
                        objects
                    }
                });
                let object = object.or_else(|| self.declared_object(call.var.as_ref()?));
                let variable = variable_name(call.var.as_ref());
                let returned = self.method_call(object.as_ref(), variable, call.method.as_ref(), call.args.as_deref());
                self.declare_call(expr);
                let checked = self.checked_call(expr);
                self.forget_changed_calls(expr);
                let returned = checked.or(returned);
                self.note_declared_call(expr, object.as_ref(), call.method.as_ref());
                // PHPStan reads the object by its docblocks too
                let documented_object = call
                    .var
                    .as_ref()
                    .and_then(|var| self.documented.get(&node_id(var)))
                    .map(Type::without_null)
                    .or(object);
                let documented =
                    self.documented_return(documented_object.as_ref(), call.method.as_ref(), call.args.as_deref());
                let documented = documented.or_else(|| {
                    returned
                        .is_none()
                        .then(|| self.native_return(documented_object.as_ref()?, call.method.as_ref()))?
                });
                self.document(expr, documented);
                returned
            }
            Node::ExprNullsafeMethodCall(call) => {
                let object = self.optional(call.var.as_ref());
                let before = self.env.clone();
                let called = object.as_ref().map(Type::without_null);
                let variable = variable_name(call.var.as_ref());
                let value = self.method_call(called.as_ref(), variable, call.method.as_ref(), call.args.as_deref());
                self.note_declared_call(expr, called.as_ref(), call.method.as_ref());
                self.env = join(before, self.env.take());
                let object = object?;
                let is_nullable = object.atoms().contains(&Atom::Null);
                let documented = self
                    .documented_return(called.as_ref(), call.method.as_ref(), call.args.as_deref())
                    .map(|documented| {
                        if is_nullable {
                            documented.union(&Atom::Null.into())
                        } else {
                            documented
                        }
                    });
                self.document(expr, documented);
                Some(if object.atoms().contains(&Atom::Null) {
                    value?.union(&Atom::Null.into())
                } else {
                    value?
                })
            }
            Node::ExprStaticCall(call) => {
                let is_bind = call
                    .class
                    .as_ref()
                    .and_then(resolved_name)
                    .is_some_and(|name| name.trim_start_matches('\\').eq_ignore_ascii_case("Closure"))
                    && identifier_name(call.call.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("bind"));
                if is_bind && let Some([Node::Argument(callable), new_this, ..]) = call.args.as_deref() {
                    self.bind(callable.expr.as_ref(), Some(new_this));
                }
                self.declared_call = None;
                let returned = self.static_call(call);
                self.declare_call(expr);
                let class = call
                    .class
                    .as_ref()
                    .and_then(|class| self.class_atom(class).or_else(|| self.class_string_class(class)))
                    .map(Type::from);
                let documented = self.documented_return(class.as_ref(), call.call.as_ref(), call.args.as_deref());
                self.document(expr, documented);
                self.note_declared_call(expr, class.as_ref(), call.call.as_ref());
                returned
            }
            Node::ExprArrayDimFetch(fetch) if self.built_item(fetch.var.as_ref(), fetch.dim.as_ref()).is_some() => {
                let item = self.built_item(fetch.var.as_ref(), fetch.dim.as_ref())?;
                self.children(expr, item)
            }
            Node::ExprArrayDimFetch(_) if self.captured_item(expr).is_some() => {
                let item = self.captured_item(expr)?;
                self.children(expr, item)
            }
            Node::ExprArrayDimFetch(_) if self.narrowed_item(expr).is_some() => {
                let item = self.narrowed_item(expr)?;
                self.children(expr, item)
            }
            Node::ExprArrayDimFetch(fetch) if fetch.dim.is_some() && self.item_type(fetch.var.as_ref()).is_some() => {
                let item = self.item_type(fetch.var.as_ref())?;
                self.children(expr, item)
            }
            Node::ExprArrayDimFetch(fetch)
                if fetch.dim.is_some() && self.held_list_item(fetch.var.as_ref()).is_some() =>
            {
                let item = self.held_list_item(fetch.var.as_ref())?;
                self.children(expr, item)
            }
            Node::ExprArrayDimFetch(fetch) if fetch.dim.is_some() && matches!(fetch.var, Some(Node::ExprArray(_))) => {
                let item = self.literal_item_type(fetch.var.as_ref()?);
                self.optional(fetch.dim.as_ref());
                item
            }
            // PHPStan reads an item of a list of strings as a string, whether the key exists or not
            Node::ExprArrayDimFetch(fetch)
                if fetch.dim.is_some() && fetch.var.as_ref().is_some_and(nativefunction::returns_string_list) =>
            {
                self.children(expr, Atom::String.into())
            }
            Node::ExprArrayDimFetch(fetch) => {
                self.children(expr, Type::never());
                let documented = self.xml_child(fetch.var.as_ref()).or_else(|| {
                    // `$this->packages['asset']` of `@var array<string, Package>`
                    fetch.dim.as_ref()?;
                    self.documented_item(fetch.var.as_ref()?).filter(is_only_objects)
                });
                self.document(expr, documented);
                None
            }
            Node::ExprStaticPropertyFetch(fetch) => {
                self.children(expr, Type::never());
                let documented = self.static_property(fetch);
                self.document(expr, documented);
                None
            }
            Node::ExprYield(_) | Node::ExprYieldFrom(_) => {
                self.returns.push(None);
                self.children(expr, Type::never());
                None
            }
            _ => {
                self.children(expr, Type::never());
                None
            }
        }
    }

    /// Walks an array literal and gives the one type all its items share, which any item read of it has.
    fn literal_item_type(&mut self, literal: &Node<'a>) -> Option<Type> {
        let Node::ExprArray(array) = literal else {
            return None;
        };
        let mut shared: Option<Option<Type>> = None;
        for item in array.items.iter().flatten() {
            let Node::ExprArrayItem(item) = item else {
                continue;
            };
            // the slot after a trailing comma
            if item.val.is_none() {
                continue;
            }
            self.optional(item.key.as_ref());
            let value = self.optional(item.val.as_ref());
            let plain = item.ellipsis_tkn.is_none() && item.ampersand_tkn.is_none();
            shared = Some(match shared {
                None => value.filter(|_| plain),
                Some(known) => known
                    .zip(value)
                    .filter(|(known, value)| plain && known == value)
                    .map(|(known, _)| known),
            });
        }
        self.record(literal, Some(Atom::ARRAY.into()));
        shared.flatten()
    }

    /// The items PHPStan reads `$check ? $items : []` as, either way round: those of the array, as the empty one adds
    /// none.
    fn documented_or_empty(&self, left: &Node<'a>, right: &Node<'a>) -> Option<Type> {
        let is_empty = |node: &Node<'a>| match node {
            Node::ExprArray(array) => array.items.as_deref().unwrap_or_default().is_empty(),
            _ => false,
        };
        let array = match (is_empty(left), is_empty(right)) {
            (false, true) => left,
            (true, false) => right,
            _ => return None,
        };
        self.documented_value(array)
            .filter(|documented| matches!(documented.atoms(), [Atom::Array(Some(_))]))
    }

    /// What PHPStan reads `$object ?? $other` as, where its left side is documented as objects.
    fn documented_object_or(&self, left: &Node<'a>, right: &Node<'a>) -> Option<Type> {
        let object = self.documented_value(left)?.without_null();
        is_only_objects(&object).then_some(())?;
        Some(object.union(&self.documented_value(right)?))
    }

    /// The local an item write `$items[...] = ` writes, with the items it documents before.
    fn held_items(&self, target: &Node<'a>) -> Option<(&'a str, Type)> {
        let Node::ExprArrayDimFetch(fetch) = target else {
            return None;
        };
        let Some(Node::ExprVariable(variable)) = &fetch.var else {
            return None;
        };
        let name = identifier_name(variable.name.as_ref())?;
        let held = self.env.as_ref()?.documented.get(name)?;
        matches!(held.atoms(), [Atom::Array(Some(_))]).then(|| (name, held.clone()))
    }

    /// Documents a local by the items it held and the one just written, under an int or string key or any.
    fn write_item(&mut self, name: &'a str, held: Type, target: &Node<'a>, value: Option<&Node<'a>>) {
        let Node::ExprArrayDimFetch(fetch) = target else {
            return;
        };
        let Some(value) = value
            .and_then(|value| self.documented_value(value))
            .filter(|value| !value.is_never())
        else {
            return;
        };
        let key = match &fetch.dim {
            None => Some(Atom::Int.into()),
            Some(Node::ScalarString(literal)) => literal_key(literal.value.unwrap_or_default()),
            Some(dim) => self
                .types
                .get(&node_id(dim))
                .and_then(|key| [Atom::Int, Atom::String].into_iter().find(|atom| key.is(atom)))
                .map(Type::from),
        };
        let written: Type = Atom::Array(Some(Rc::new(Items {
            key,
            value: Some(value),
            non_empty: false,
        })))
        .into();
        if let Some(env) = &mut self.env {
            env.documented.insert(name, held.union(&written));
        }
    }

    /// The items PHPStan reads a walked array literal with, where the type of every key and value is known: int keys
    /// or literal string ones.
    fn literal_items(&self, array: &ExprArray<'a>) -> Option<Type> {
        let mut keys: Option<Type> = None;
        let mut values: Option<Type> = None;
        for item in array.items.iter().flatten() {
            let Node::ExprArrayItem(item) = item else {
                return None;
            };
            let Some(value) = &item.val else {
                continue;
            };
            // PHPStan reads no items into a literal from a spread of an array of unknown size
            if item.ampersand_tkn.is_some() || item.ellipsis_tkn.is_some() {
                return None;
            }
            let key: Type = match &item.key {
                None => Atom::Int.into(),
                Some(Node::ScalarString(literal)) => literal_key(literal.value.unwrap_or_default())?,
                Some(key) => {
                    self.types.get(&node_id(key)).filter(|key| key.is(&Atom::Int))?;
                    Atom::Int.into()
                }
            };
            // an empty literal adds no items to those of the other arrays
            let value = match value {
                Node::ExprArray(array) if array.items.as_deref().unwrap_or_default().is_empty() => {
                    Atom::Array(Some(Rc::new(Items {
                        key: Some(Type::never()),
                        value: Some(Type::never()),
                        non_empty: false,
                    })))
                    .into()
                }
                value => self.documented_value(value)?,
            };
            if value.is_never() {
                return None;
            }
            keys = Some(keys.map_or(key.clone(), |known| known.union(&key)));
            values = Some(values.map_or(value.clone(), |known| known.union(&value)));
        }
        // PHPStan's union puts the arrays after the other members
        let values = values?;
        let values = values.keep(|atom| !atom.is_array()).union(&values.keep(Atom::is_array));
        let items = Items {
            key: Some(keys?),
            value: Some(values),
            non_empty: false,
        };
        Some(Atom::Array(Some(Rc::new(items))).into())
    }

    /// The type a check narrowed an item to, as `is_object($options['data'])` does.
    fn narrowed_item(&self, expr: &Node<'a>) -> Option<Type> {
        let Some(Place::Item(variable, key)) = Place::item(expr) else {
            return None;
        };
        self.env.as_ref()?.items.get(&(variable, key)).cloned()
    }

    /// The type of every item of the array a variable holds, as `preg_match()` fills one.
    fn item_type(&self, array: Option<&Node<'a>>) -> Option<Type> {
        let Some(Node::ExprVariable(variable)) = array else {
            return None;
        };
        let known = self.read(identifier_name(variable.name.as_ref())?)?;
        match known.atoms() {
            [Atom::Array(Some(items))] => items.value.clone(),
            _ => None,
        }
    }

    /// The item of a local holding the list of strings a native function gave since its last write, as `explode()`:
    /// PHPStan reads any item of it as a string.
    fn held_list_item(&self, array: Option<&Node<'a>>) -> Option<Type> {
        let Some(Node::ExprVariable(variable)) = array else {
            return None;
        };
        let name = identifier_name(variable.name.as_ref())?;
        if !self.read(name)?.is(&Atom::ARRAY) {
            return None;
        }
        let held = self.env.as_ref()?.values.get(name)?;
        // an item of a literal is read by its key
        if self.literal_items.contains_key(held) {
            return None;
        }
        let items = self.iterated.get(held)?;
        let string = Type::from(Atom::String);
        (items.key == Some(Atom::Int.into()) && items.value.as_ref() == Some(&string)).then_some(string)
    }

    /// The type PHPStan reads a constant a project class declares as, by its literal value, or a case of an enum as
    /// the enum.
    fn project_constant(&mut self, fetch: &Node<'a>, class: &str, name: &str) -> Option<Type> {
        let signatures = self.signatures?;
        if let Some(declared) = signatures.enum_declaration(class) {
            return declared.cases.contains(name).then(|| Atom::class(class).into());
        }
        let constant = signatures.valued_constant(class, name)?;
        if constant.is_non_numeric_string {
            self.non_numeric.insert(node_id(fetch));
        }
        Type::parse(constant.value_type)
    }

    /// The scalar a constant the project declares holds. An unqualified name falls back to the global constant.
    pub(super) fn constant(&self, fetch: &ExprConstFetch<'a>) -> Option<ConstantScalar> {
        let signatures = self.signatures?;
        let node = fetch.r#const.as_ref()?;
        let resolved = resolved_name(node)?;
        let own = matches!(node, Node::Name(_))
            .then(|| resolved.rsplit_once('\\'))
            .flatten()
            .filter(|(namespace, _)| namespace.eq_ignore_ascii_case(&self.namespace));
        match own {
            Some((_, name)) if !signatures.declares_constant(resolved) => signatures.constant_scalar(name),
            _ => signatures.constant_scalar(resolved),
        }
    }

    /// The type of a branch, never when the path to it or its value cannot complete.
    fn value(&mut self, expr: Option<&Node<'a>>) -> Option<Type> {
        if self.env.is_none() {
            return Some(Type::never());
        }
        let value = self.optional(expr);
        if self.env.is_none() { Some(Type::never()) } else { value }
    }

    /// Walks the expressions right below a node whose type does not depend on them.
    /// Whether what is checked holds nothing but instances of the class.
    fn always_instance(&self, check: &ExprInstanceOf<'a>) -> bool {
        let (Some(checked), Some(class)) = (&check.expr, &check.class) else {
            return false;
        };
        let Some(target) = self.class_atom(class) else {
            return false;
        };
        self.types.get(&node_id(checked)).is_some_and(|known| {
            !known.is_never()
                && known
                    .atoms()
                    .iter()
                    .all(|atom| atom.is_object() && self.is_instance(atom, &target))
        })
    }

    /// Whether one side is an int literal and the other side, already walked, is an int range without it.
    fn differs_from_int_literal(&self, left: Option<&Node<'a>>, right: Option<&Node<'a>>) -> bool {
        let (Some(left), Some(right)) = (left, right) else {
            return false;
        };
        [(left, right), (right, left)].into_iter().any(|(literal, other)| {
            matches!(literal, Node::ScalarLnumber(_))
                && literal_of(literal).value.parse::<i64>().is_ok_and(|value| {
                    self.types
                        .get(&node_id(other))
                        .is_some_and(|known| known.excludes_int(value))
                })
        })
    }

    fn children(&mut self, expr: &Node<'a>, value: Type) -> Option<Type> {
        for_each_child(expr, &mut |child| match child {
            Node::ExprArrayItem(item) => {
                self.optional(item.key.as_ref());
                self.optional(item.val.as_ref());
            }
            Node::Argument(argument) => {
                self.optional(argument.expr.as_ref());
            }
            Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_) | Node::Identifier(_) => {}
            _ => {
                self.expression(child);
            }
        });
        Some(value)
    }

    /// Walks nested concats on the left without recursion, a long chain of them would overflow the stack.
    fn concat_chain(&mut self, expr: &Node<'a>) -> Option<Type> {
        let mut spine = vec![expr];
        while let Some(Node::ExprBinaryConcat(binary)) = spine.last()
            && let Some(left @ Node::ExprBinaryConcat(_)) = binary.left.as_ref()
        {
            spine.push(left);
        }
        let mut value = match spine.last() {
            Some(Node::ExprBinaryConcat(innermost)) => self.optional(innermost.left.as_ref()),
            _ => None,
        };
        // an array anywhere in the chain leaves the whole chain out
        let mut holds_array = false;
        for (depth, node) in spine.iter().enumerate().rev() {
            let Node::ExprBinaryConcat(binary) = node else {
                continue;
            };
            let right = self.optional(binary.right.as_ref());
            let joined = concat(value.as_ref(), right.as_ref());
            holds_array |= joined.is_none();
            value = joined.filter(|_| !holds_array);
            if depth > 0 {
                value = self.record(node, value);
            }
        }
        value
    }

    /// The number `-` or `+` makes of the operand: a call of a `callable`, mixed to PHPStan, makes an int or a float.
    fn signed_operand(&mut self, operand: Option<&Node<'a>>) -> Option<Type> {
        let known = self.optional(operand);
        if known.is_none() && operand.is_some_and(|operand| self.is_callable_call(operand)) {
            return Some([Atom::Int, Atom::Float].into_iter().collect());
        }
        known.and_then(signed)
    }

    /// Whether the walked expression calls a variable of the `callable` type, which returns mixed.
    fn is_callable_call(&self, expr: &Node<'a>) -> bool {
        match expr {
            Node::ExprBrackets(brackets) => brackets.expr.as_ref().is_some_and(|expr| self.is_callable_call(expr)),
            Node::ExprFunctionCall(call) => {
                matches!(call.function, Some(Node::ExprVariable(_)))
                    && !is_first_class_callable(call.args.as_deref().unwrap_or_default())
                    && call
                        .function
                        .as_ref()
                        .and_then(|function| self.types.get(&node_id(function)))
                        .is_some_and(|known| known.atoms() == [Atom::Callable])
            }
            _ => false,
        }
    }

    fn operands(&mut self, left: Option<&Node<'a>>, right: Option<&Node<'a>>) -> (Option<Type>, Option<Type>) {
        (self.optional(left), self.optional(right))
    }

    fn math(&mut self, operator: Math, left: Option<&Node<'a>>, right: Option<&Node<'a>>) -> Option<Type> {
        let (left, right) = self.operands(left, right);
        math(operator, &left?, &right?)
    }

    fn compound(
        &mut self,
        target: &Node<'a>,
        operand: &Node<'a>,
        combine: impl FnOnce(Option<&Type>, Option<&Type>) -> Option<Type>,
    ) -> Option<Type> {
        let left = self.expression(target);
        let right = self.expression(operand);
        let value = combine(left.as_ref(), right.as_ref());
        self.assign(target, value.clone(), None);
        value
    }

    /// `??`, or `??=` when it assigns, with whether its right side never completes.
    fn coalesce(&mut self, left: &Node<'a>, right: &Node<'a>, assigns: bool) -> (Option<Type>, bool) {
        let known = self.expression(left);
        let known = if assigns {
            known.or_else(|| self.only_coalesced(left))
        } else {
            known
        };
        let before = self.env.clone();
        let other = self.value(Some(right));
        let throws = self.env.is_none();
        self.env = join(before, self.env.take());
        let value = known
            .zip(other)
            .map(|(known, other)| known.without_null().union(&other));
        (value, throws)
    }

    /// The declared type of a static property a `??=` is the one write or check of in the body: nothing narrows what
    /// it reads.
    fn only_coalesced(&self, left: &Node<'a>) -> Option<Type> {
        let Node::ExprStaticPropertyFetch(fetch) = left else {
            return None;
        };
        let Some(Node::ExprVariable(variable)) = &fetch.prop else {
            return None;
        };
        let name = identifier_name(variable.name.as_ref())?.trim_start_matches('$');
        self.facts
            .narrows_static_property_once(name)
            .then(|| self.bound(left))
            .flatten()
    }

    /// Keeps the type the call just walked declares.
    fn declare_call(&mut self, call: &Node<'a>) {
        match self.declared_call.take() {
            Some(declared) => self.declared_calls.insert(node_id(call), declared),
            None => self.declared_calls.remove(&node_id(call)),
        };
    }

    /// The type before and after `++` or `--`.
    fn step(&mut self, target: Option<&Node<'a>>) -> (Option<Type>, Option<Type>) {
        let Some(target) = target else {
            return (None, None);
        };
        let before = self.expression(target);
        let after = before.as_ref().filter(|before| is_number(before)).map(Type::base);
        self.assign(target, after.clone(), None);
        (before, after)
    }

    /// Writes a value, or one of unknown type with its bound, to a variable, an array item, a property or each
    /// variable of a list.
    pub(super) fn assign(&mut self, target: &Node<'a>, value: Option<Type>, bound: Option<Type>) {
        match target {
            Node::ExprVariable(variable) => {
                if let Some(name) = identifier_name(variable.name.as_ref()) {
                    self.write_bound(name, value, bound);
                    let written = self.env.as_ref().and_then(|env| env.bound(name)).cloned();
                    self.record_bound(target, written);
                }
            }
            Node::ExprBrackets(brackets) => {
                if let Some(target) = &brackets.expr {
                    self.assign(target, value, bound);
                }
            }
            Node::ExprArrayDimFetch(fetch) => {
                let key = match &fetch.dim {
                    Some(dim) => self.expression(dim),
                    None => Some(Atom::Int.into()),
                };
                let mut base = fetch.var.as_ref();
                // a nested write `$items[$key][...] = ` makes the item under `$key` an array
                let mut nested_key = None;
                while let Some(Node::ExprArrayDimFetch(outer)) = base {
                    let outer_key = self.optional(outer.dim.as_ref());
                    nested_key = Some(if outer.dim.is_some() {
                        outer_key
                    } else {
                        Some(Atom::Int.into())
                    });
                    base = outer.var.as_ref();
                }
                match base {
                    Some(Node::ExprVariable(variable)) => {
                        let Some(name) = identifier_name(variable.name.as_ref()) else {
                            return;
                        };
                        // an item write keeps an array an array, a string a string and an object an object
                        let bound = self.env.as_ref().and_then(|env| env.bound(name)).cloned();
                        if let Some(base) = base {
                            self.record_bound(base, bound.clone());
                        }
                        let kept = self.read(name).map(|known| known.base()).filter(|known| {
                            known.is(&Atom::ARRAY)
                                || known.is(&Atom::String)
                                || known.atoms().iter().all(Atom::is_object)
                        });
                        let built = self.env.as_ref().and_then(|env| env.built.get(name)).cloned();
                        self.write_bound(
                            name,
                            kept,
                            bound.filter(|known| known.atoms().iter().all(Atom::is_object)),
                        );
                        match nested_key {
                            Some(nested_key) => self.build(name, built, nested_key, Some(Atom::ARRAY.into())),
                            None => self.build(name, built, key, value),
                        }
                    }
                    Some(base) => {
                        let known = self.expression(base);
                        if let Some(Place::Property(object, property)) = Place::of(base) {
                            let is_array = |known: &Type| {
                                known.atoms().iter().any(Atom::is_array) && known.without_null().atoms().len() == 1
                            };
                            match known {
                                Some(known) if is_array(&known) => {
                                    self.assign_property(object, property, Some(Atom::ARRAY.into()));
                                }
                                Some(known) if known.atoms().iter().all(Atom::is_object) => {}
                                _ => self.forget_property(object, property),
                            }
                        }
                    }
                    None => {}
                }
            }
            Node::ExprArray(array) => self.assign_items(array.items.as_deref()),
            Node::ExprList(list) => self.assign_items(list.items.as_deref()),
            Node::ExprPropertyFetch(fetch) => {
                self.optional(fetch.var.as_ref());
                let declared = self.bound(target);
                self.record_bound(target, declared);
                if let Some(Place::Property(object, property)) = Place::of(target) {
                    self.assign_property(object, property, value);
                }
            }
            _ => {}
        }
    }

    fn assign_items(&mut self, items: Option<&[Node<'a>]>) {
        for item in items.unwrap_or_default() {
            if let Node::ExprArrayItem(item) = item {
                self.optional(item.key.as_ref());
                if let Some(target) = &item.val {
                    self.assign(target, None, None);
                }
            }
        }
    }

    /// The type of `$this`: the object a call binds the closure walked to, else the class's own.
    pub(super) fn this(&self) -> Option<Type> {
        self.this
            .clone()
            .or_else(|| self.class.has_this.then(|| Atom::Static.into()))
    }

    /// Notes the object a call binds a closure or arrow function to, when the argument is a variable of one class,
    /// as PHPStan types `$this` inside by it.
    fn bind(&mut self, callable: Option<&Node<'a>>, new_this: Option<&Node<'a>>) {
        let mut callable = callable;
        while let Some(Node::ExprBrackets(brackets)) = callable {
            callable = brackets.expr.as_ref();
        }
        let is_bindable = match callable {
            Some(Node::ExprClosure(closure)) => closure.static_tkn.is_none(),
            Some(Node::ExprArrowFunction(function)) => function.static_tkn.is_none(),
            _ => false,
        };
        let Some(Node::Argument(argument)) = new_this else {
            return;
        };
        if !is_bindable || argument.name.is_some() || argument.variadic_tkn.is_some() {
            return;
        }
        // a check of a callable leaves no exact type, the bound is the checked class
        let object = match variable_name(argument.expr.as_ref()) {
            Some("$this") => self.this(),
            Some(name) => self.read(name).or_else(|| self.env.as_ref()?.bounds.get(name).cloned()),
            None => None,
        };
        if let (Some(callable), Some(object)) = (callable, object)
            && let [Atom::Class(_)] = object.atoms()
        {
            self.binding = Some((node_id(callable), object));
        }
    }

    /// Enters the closure a call binds, if this is the one: `$this` is the object inside. Gives the outer `$this`
    /// back to restore after the walk, None where nothing was bound.
    fn enter_bound(&mut self, expr: &Node<'a>) -> Option<Option<Type>> {
        let id = node_id(expr);
        let (_, object) = self.binding.take_if(|(closure, _)| *closure == id)?;
        Some(self.this.replace(object))
    }

    /// Notes the parameters of a closure or arrow function, which PHPStan reads a call of it by.
    fn note_parameters(&mut self, expr: &Node<'a>, parameters: Option<&[Node<'a>]>) {
        let parameters = parameters
            .unwrap_or_default()
            .iter()
            .filter_map(|parameter| match parameter {
                Node::Parameter(parameter) => Some((
                    variable_name(parameter.var.as_ref()).unwrap_or_default(),
                    parameter.ampersand_tkn.is_some(),
                    parameter.variadic_tkn.is_some(),
                )),
                _ => None,
            });
        self.closure_parameters.insert(node_id(expr), parameters.collect());
    }

    /// Notes what a walked closure or arrow function returns, as PHPStan infers it from the body, else as declared.
    fn note_closure_return(&mut self, expr: &Node<'a>, returned: Option<Type>, return_type: Option<&Node<'a>>) {
        let declared = declared_type(return_type, &self.class).filter(|declared| !declared.is_never());
        let is_declared = declared.is_some()
            && returned
                .as_ref()
                .is_none_or(|returned| Some(returned) == declared.as_ref());
        let returned = returned.or(declared).map(|known| ClosureReturn { known, is_declared });
        match returned.filter(|_| !self.aside) {
            Some(returned) => self.closure_returns.insert(node_id(expr), returned),
            None => self.closure_returns.remove(&node_id(expr)),
        };
    }

    fn closure(&mut self, closure: &ExprClosure<'a>) -> Option<Type> {
        let outer = self.captured.clone();
        let returned = self.closure_body(closure);
        self.captured = outer;
        returned
    }

    fn closure_body(&mut self, closure: &ExprClosure<'a>) -> Option<Type> {
        let mut env = Env::default();
        if let Some(outer) = &self.env {
            // the closure may run once they changed
            let own = outer.properties.keys().filter(|(object, _)| *object == "$this");
            env.properties = own.map(|place| (*place, None)).collect();
        }
        let mut captured = HashMap::new();
        for used in closure.uses.iter().flatten() {
            if let Node::ExprClosureUse(used) = used
                && let Some(Node::ExprVariable(variable)) = &used.var
                && let Some(name) = identifier_name(variable.name.as_ref())
                && let Some(outer) = &self.env
            {
                env.set(name, outer.variable(name));
                env.set_bound(name, outer.bounds.get(name).cloned());
                if used.ampersand_tkn.is_none()
                    && let Some(returned) = outer.closures.get(name)
                {
                    env.closures.insert(name, returned.clone());
                }
                if used.ampersand_tkn.is_none() {
                    if let Some(names) = outer.names.get(name) {
                        env.names.insert(name, names.clone());
                    }
                    if let Some(documented) = outer.documented.get(name) {
                        env.documented.insert(name, documented.clone());
                    }
                    if let Some(built) = outer.built.get(name) {
                        env.built.insert(name, built.clone());
                        let literal = outer.values.get(name).or_else(|| self.captured.get(name));
                        captured.extend(literal.map(|literal| (name, *literal)));
                    }
                }
                if self.env.as_ref().is_some_and(|env| env.maybe_undefined.contains(name)) {
                    env.maybe_undefined.insert(name);
                }
            }
        }
        self.captured = captured;
        let parameters = closure.params.as_deref().unwrap_or_default();
        let uses = closure.uses.as_deref().unwrap_or_default();
        let body = closure.stmts.as_deref().unwrap_or_default();
        let by_reference: Vec<&'a str> = uses
            .iter()
            .filter_map(|used| match used {
                Node::ExprClosureUse(used) if used.ampersand_tkn.is_some() => variable_name(used.var.as_ref()),
                _ => None,
            })
            .collect();
        if by_reference.is_empty() || self.env.is_none() {
            return self.callable(parameters, uses, body, env, Vec::new());
        }
        // one undefined before is null in the closure
        for name in &by_reference {
            if self
                .env
                .as_ref()
                .is_some_and(|outer| outer.variables.get(name).is_some_and(Type::is_never))
            {
                env.set(name, Some(Atom::Null.into()));
                env.maybe_undefined.remove(name);
            }
        }
        // PHPStan walks the closure until what it leaves the variables taken by reference no longer widens them
        let mut returned = None;
        let mut widened: Vec<Option<Type>> = Vec::new();
        for _ in 0..3 {
            self.keep_exits = true;
            returned = self.callable(parameters, uses, body, env.clone(), Vec::new());
            let exits = std::mem::take(&mut self.kept_exits);
            widened = by_reference
                .iter()
                .map(|name| {
                    let before = env.variable(name)?;
                    let left = exits
                        .iter()
                        .map(|exit| exit.variable(name))
                        .reduce(|left, right| left.zip(right).map(|(left, right)| left.union(&right)))??;
                    Some(left.union(&before))
                })
                .collect();
            let stable = by_reference
                .iter()
                .zip(&widened)
                .all(|(name, known)| env.variable(name) == *known);
            if stable {
                break;
            }
            for (name, known) in by_reference.iter().zip(&widened) {
                env.set(name, known.clone());
            }
        }
        for (name, known) in by_reference.into_iter().zip(widened) {
            self.write(name, known);
        }
        returned
    }
}

/// Whether evaluating the expression may write a variable or change an object, after which a narrowed item is
/// not known.
fn writes_or_calls(expr: &Node<'_>) -> bool {
    matches!(
        expr,
        Node::ExprFunctionCall(_)
            | Node::ExprMethodCall(_)
            | Node::ExprNullsafeMethodCall(_)
            | Node::ExprStaticCall(_)
            | Node::ExprNew(_)
            | Node::ExprClone(_)
            | Node::ExprAssign(_)
            | Node::ExprAssignReference(_)
            | Node::ExprAssignCoalesce(_)
            | Node::ExprAssignConcat(_)
            | Node::ExprAssignPlus(_)
            | Node::ExprAssignMinus(_)
            | Node::ExprAssignMul(_)
            | Node::ExprAssignDiv(_)
            | Node::ExprAssignPow(_)
            | Node::ExprAssignMod(_)
            | Node::ExprAssignShiftLeft(_)
            | Node::ExprAssignShiftRight(_)
            | Node::ExprAssignBitwiseAnd(_)
            | Node::ExprAssignBitwiseOr(_)
            | Node::ExprAssignBitwiseXor(_)
            | Node::ExprPreInc(_)
            | Node::ExprPreDec(_)
            | Node::ExprPostInc(_)
            | Node::ExprPostDec(_)
            | Node::ExprInclude(_)
            | Node::ExprIncludeOnce(_)
            | Node::ExprRequire(_)
            | Node::ExprRequireOnce(_)
            | Node::ExprEval(_)
            | Node::ExprShellExec(_)
            | Node::ExprYield(_)
            | Node::ExprYieldFrom(_)
            | Node::ExprBinaryPipe(_)
    )
}

pub(super) fn variable_name<'a>(expr: Option<&Node<'a>>) -> Option<&'a str> {
    match expr {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()),
        _ => None,
    }
}

fn is_number(known: &Type) -> bool {
    !known.is_never()
        && known
            .atoms()
            .iter()
            .all(|atom| matches!(atom.base(), Atom::Int | Atom::Float))
}

/// A string, unless a side may be an array, which PHPStan gives an error type.
fn concat(left: Option<&Type>, right: Option<&Type>) -> Option<Type> {
    let mut sides = left.into_iter().chain(right);
    let may_be_array = sides.any(|side| side.atoms().iter().any(Atom::is_array));
    (!may_be_array).then(|| Atom::String.into())
}

/// `(object)` keeps an object and makes a `stdClass` of anything else, an untyped variable included.
fn object_cast(known: Option<Type>, is_variable: bool) -> Option<Type> {
    let std_class = || Some(Atom::class("stdClass").into());
    match known {
        None => is_variable.then(std_class).flatten(),
        Some(known) if known.atoms().iter().all(Atom::is_object) => Some(known),
        Some(known) if !known.atoms().iter().any(Atom::is_object) => std_class(),
        Some(_) => None,
    }
}

/// The type of a string literal key as PHP casts it: int for a decimal integer.
fn literal_key(literal: &[u8]) -> Option<Type> {
    let (key, _) = crate::phpstring::decode(literal)?;
    let key = String::from_utf8(key).ok()?;
    let is_int = key.parse::<i64>().is_ok_and(|number| number.to_string() == key);
    Some(if is_int { Atom::Int } else { Atom::String }.into())
}

/// An operand PHPStan reads as `mixed` when this pass does not know it: an untyped variable, property or call.
fn is_untyped_read(expr: &Node<'_>) -> bool {
    match expr {
        // an assignment holds what it assigns, a ternary either branch
        Node::ExprAssign(assign) => return assign.expr.as_ref().is_some_and(is_untyped_read),
        Node::ExprTernary(ternary) => {
            return ternary.if_true.as_ref().is_some_and(is_untyped_read)
                && ternary.if_false.as_ref().is_some_and(is_untyped_read);
        }
        _ => {}
    }
    matches!(
        expr,
        Node::ExprVariable(_)
            | Node::ExprPropertyFetch(_)
            | Node::ExprStaticPropertyFetch(_)
            | Node::ExprArrayDimFetch(_)
            | Node::ExprMethodCall(_)
            | Node::ExprStaticCall(_)
    )
}

/// A number added to, taken from, multiplied or divided by `mixed`: an int may grow into a float.
fn with_mixed(known: &Type) -> Option<Type> {
    if !is_number(known) {
        return None;
    }
    let mut atoms = Vec::new();
    for atom in known.atoms() {
        if atom.base() == Atom::Int {
            atoms.push(Atom::Int);
        }
        atoms.push(Atom::Float);
    }
    Some(atoms.into_iter().collect())
}

fn plus(left: &Type, right: &Type) -> Option<Type> {
    if left.is(&Atom::ARRAY) && right.is(&Atom::ARRAY) {
        return Some(Atom::ARRAY.into());
    }
    math(Math::Keep, left, right)
}

pub(super) fn keep_math(left: &Type, right: &Type) -> Option<Type> {
    math(Math::Keep, left, right)
}

/// The number an operand atom counts as in arithmetic: `null`, `true` and `false` count as ints.
fn number_atom(atom: &Atom) -> Option<Atom> {
    match atom.base() {
        Atom::Int | Atom::Null | Atom::True | Atom::False => Some(Atom::Int),
        Atom::Float => Some(Atom::Float),
        _ => None,
    }
}

/// The operand of a unary `-` or `+`: a number keeps its type, `null` and the booleans among numbers give ints.
fn signed(known: Type) -> Option<Type> {
    if is_number(&known) {
        return Some(known);
    }
    if known.is_never() {
        return None;
    }
    known
        .atoms()
        .iter()
        .map(number_atom)
        .collect::<Option<Vec<_>>>()
        .map(|atoms| atoms.into_iter().collect())
}

/// The number a unary `-` gives: PHPStan names the float first, in whatever order the operand names them.
fn negated(number: Type) -> Type {
    match number.atoms() {
        [Atom::Int, Atom::Float] => [Atom::Float, Atom::Int].into_iter().collect(),
        _ => number,
    }
}

fn math(operator: Math, left: &Type, right: &Type) -> Option<Type> {
    let numbers = |known: &Type| -> Option<Vec<Atom>> {
        if known.is_never() {
            return None;
        }
        known.atoms().iter().map(number_atom).collect()
    };
    let (left, right) = (numbers(left)?, numbers(right)?);
    if operator == Math::Int {
        return Some(Atom::Int.into());
    }
    let (mut int, mut float) = (false, false);
    for left in &left {
        for right in &right {
            if *left == Atom::Int && *right == Atom::Int {
                int = true;
                float |= operator != Math::Keep;
            } else {
                float = true;
            }
        }
    }
    let atoms = match operator {
        Math::Pow => [(float, Atom::Float), (int, Atom::Int)],
        _ => [(int, Atom::Int), (float, Atom::Float)],
    };
    Some(
        atoms
            .into_iter()
            .filter_map(|(known, atom)| known.then_some(atom))
            .collect(),
    )
}

fn bitwise(left: &Type, right: &Type) -> Option<Type> {
    (left.is(&Atom::Int) && right.is(&Atom::Int)).then(|| Atom::Int.into())
}

/// The type of `$object::class` by the type of the object, as PHPStan reads it: a string of an object, null of null,
/// none of what may hold anything else.
fn class_name_of(object: &Type) -> Option<Type> {
    let atoms = object.atoms();
    let has_object = atoms.iter().any(Atom::is_object);
    let has_null = atoms.contains(&Atom::Null);
    if !has_object || !atoms.iter().all(|atom| atom.is_object() || *atom == Atom::Null) {
        return None;
    }
    let string = Type::from(Atom::String);
    Some(if has_null {
        string.union(&Atom::Null.into())
    } else {
        string
    })
}

fn is_only_objects(value: &Type) -> bool {
    !value.atoms().is_empty() && value.atoms().iter().all(Atom::is_object)
}
