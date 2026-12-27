//! Narrows a method call by a check of the same call before it, as `$order->getWeight()` in
//! `$order->getWeight() !== null ? $order->getWeight() : 0.0`.

use php_parser::ast::Node;

use super::statements::is_null;
use super::{CheckedCall, Env, Flow, Type};
use crate::nodeutil::{identifier_name, node_id, text};

/// The code of a method call and the variables it reads.
type CallKey<'a> = (String, Vec<&'a str>);

impl<'a> Flow<'a, '_> {
    /// Splits the path at a check of a method call: for truth, by `empty()` or against null. None for another check.
    pub(super) fn narrow_call(
        &self,
        condition: &Node<'a>,
        env: &Env<'a>,
    ) -> Option<(Option<Env<'a>>, Option<Env<'a>>)> {
        match condition {
            Node::ExprMethodCall(_) => self.split_call(condition, env, Type::truthy, Type::falsy),
            Node::ExprEmpty(empty) => self.split_call(empty.expr.as_ref()?, env, Type::falsy, Type::truthy),
            Node::ExprBinaryIdentical(binary) => {
                let checked = compared_to_null(binary.left.as_ref()?, binary.right.as_ref()?)?;
                self.split_call(checked, env, only_null, Type::without_null)
            }
            Node::ExprBinaryNotIdentical(binary) => {
                let checked = compared_to_null(binary.left.as_ref()?, binary.right.as_ref()?)?;
                self.split_call(checked, env, Type::without_null, only_null)
            }
            _ => None,
        }
    }

    fn split_call(
        &self,
        checked: &Node<'a>,
        env: &Env<'a>,
        holds: fn(&Type) -> Type,
        fails: fn(&Type) -> Type,
    ) -> Option<(Option<Env<'a>>, Option<Env<'a>>)> {
        let (call, variables) = call_key(checked)?;
        if !variables.iter().all(|name| self.facts.tracks(name)) {
            return None;
        }
        let known = match env.calls.get(&call) {
            Some(checked) => checked.known.clone(),
            None => self.declared_calls.get(&node_id(checked))?.clone(),
        };
        let side = |known: Type| {
            let mut env = env.clone();
            if known.is_never() {
                env.calls.remove(&call);
            } else {
                let variables = variables.clone();
                env.calls.insert(call.clone(), CheckedCall { variables, known });
            }
            Some(env)
        };
        Some((side(holds(&known)), side(fails(&known))))
    }

    /// The class of a call that may give `false` or null besides one, unknown as a check of the same call may narrow it.
    pub(super) fn declared_object(&self, call: &Node<'a>) -> Option<Type> {
        let object = self.declared_calls.get(&node_id(call))?.keep(super::Atom::is_object);
        (object.atoms().len() == 1).then_some(object)
    }

    /// The one type a check on this path left of a method call.
    pub(super) fn checked_call(&self, call: &Node<'a>) -> Option<Type> {
        let env = self.env.as_ref().filter(|env| !env.calls.is_empty())?;
        let checked = env.calls.get(&call_key(call)?.0)?;
        let is_single = checked.known.atoms().len() == 1 || checked.known.is_truthy_int() || checked.known.is_bool();
        is_single.then(|| checked.known.clone())
    }

    /// Stops knowing the checked calls another method call may change: those that read its object or an argument.
    pub(super) fn forget_changed_calls(&mut self, call: &Node<'a>) {
        if self.env.as_ref().is_none_or(|env| env.calls.is_empty()) && self.tries.iter().all(|env| env.calls.is_empty())
        {
            return;
        }
        let key = call_key(call);
        let mut variables = Vec::new();
        php_parser::visitor::walk::walk(call, &mut |node| {
            if let Node::ExprVariable(variable) = node {
                variables.extend(identifier_name(variable.name.as_ref()));
            }
        });
        for variable in variables {
            self.forget_calls(variable, key.as_ref().map(|(call, _)| call.as_str()));
        }
    }
}

fn only_null(known: &Type) -> Type {
    known.keep(|atom| *atom == super::Atom::Null)
}

fn compared_to_null<'t, 'a>(left: &'t Node<'a>, right: &'t Node<'a>) -> Option<&'t Node<'a>> {
    if is_null(right) {
        Some(left)
    } else {
        is_null(left).then_some(right)
    }
}

/// The key of a method call on a variable, a property or on the result of another one, passing only literals and variables.
fn call_key<'a>(expr: &Node<'a>) -> Option<CallKey<'a>> {
    match expr {
        Node::ExprBrackets(brackets) => call_key(brackets.expr.as_ref()?),
        Node::ExprVariable(variable) => {
            let name = identifier_name(variable.name.as_ref())?;
            Some((name.to_string(), vec![name]))
        }
        Node::ExprPropertyFetch(fetch) => {
            let (key, variables) = call_key(fetch.var.as_ref()?)?;
            Some((format!("{key}->{}", identifier_name(fetch.prop.as_ref())?), variables))
        }
        Node::ExprMethodCall(call) => {
            let (mut key, mut variables) = call_key(call.var.as_ref()?)?;
            key.push_str("->");
            key.push_str(&identifier_name(call.method.as_ref())?.to_ascii_lowercase());
            key.push('(');
            for argument in call.args.iter().flatten() {
                let Node::Argument(argument) = argument else {
                    return None;
                };
                if argument.name.is_some() || argument.variadic_tkn.is_some() || argument.placeholder_tkn.is_some() {
                    return None;
                }
                match argument.expr.as_ref()? {
                    Node::ScalarString(string) => key.push_str(text(string.value)),
                    Node::ScalarLnumber(number) => key.push_str(text(number.value)),
                    Node::ExprVariable(variable) => {
                        let name = identifier_name(variable.name.as_ref())?;
                        key.push_str(name);
                        variables.push(name);
                    }
                    _ => return None,
                }
                key.push(',');
            }
            key.push(')');
            Some((key, variables))
        }
        _ => None,
    }
}
