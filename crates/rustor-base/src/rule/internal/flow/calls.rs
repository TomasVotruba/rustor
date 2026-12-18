//! Types calls and property reads by what the project and PHP itself declare.

use php_parser::ast::{ExprFunctionCall, ExprStaticCall, Node};
use php_parser::visitor::nsresolver::resolved_name;

use super::{Atom, Flow, Type};
use crate::classsignature::Method;
use crate::rule::internal::arrayvariable::ARRAY_KEEPING_FUNCTIONS;
use crate::rule::internal::callarg::is_first_class_callable;
use crate::rule::internal::funccall::single_name_part;
use crate::rule::internal::nativeclass;
use crate::rule::internal::nativefunction;
use crate::rule::internal::nodeutil::{identifier_name, text};

impl<'a> Flow<'a, '_> {
    pub(super) fn function_call(&mut self, expr: &Node<'a>, call: &ExprFunctionCall<'a>) -> Option<Type> {
        let arguments = call.args.as_deref();
        let Some(part) = single_name_part(call.function.as_ref()) else {
            if !matches!(
                call.function,
                Some(Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_))
            ) {
                self.optional(call.function.as_ref());
            }
            self.arguments(arguments, |_, _| true);
            return None;
        };
        let name = text(part.value);
        let kept = self.kept_array(name, arguments);
        if let Some(parameters) = nativefunction::parameters(name) {
            self.arguments(arguments, |position, named| {
                by_reference(
                    parameters
                        .iter()
                        .map(|known| (known.name, known.by_reference, known.variadic)),
                    position,
                    named,
                )
            });
        } else {
            let declared = call.function.as_ref().and_then(resolved_name);
            let declared = self.signatures.zip(declared).and_then(|(all, name)| all.function(name));
            self.arguments(arguments, |position, named| {
                declared.is_none_or(|declared| method_by_reference(declared, position, named))
            });
        }
        if let Some(kept) = kept {
            self.write(kept, Some(Atom::Array.into()));
        }
        if is_first_class_callable(arguments.unwrap_or_default()) {
            return Some(Atom::class("Closure").into());
        }
        // a check of the same call does not narrow it
        if let Some(replacing) = nativefunction::replacing_return_type(expr) {
            return Type::parse(replacing);
        }
        let known = nativefunction::return_type(expr)
            .or_else(|| nativefunction::union_return_type(expr))
            .or_else(|| nativefunction::call_return_type(expr));
        self.called(name, Type::parse(known?)?)
    }

    pub(super) fn method_call(
        &mut self,
        object: Option<&Type>,
        method: Option<&Node<'a>>,
        arguments: Option<&[Node<'a>]>,
    ) -> Option<Type> {
        let Some(name) = identifier_name(method) else {
            self.optional(method);
            self.arguments(arguments, |_, _| true);
            return None;
        };
        let receiver = object.and_then(|object| self.receiver(object));
        self.call(receiver, name, arguments)
    }

    pub(super) fn static_call(&mut self, call: &ExprStaticCall<'a>) -> Option<Type> {
        let class = call.class.as_ref()?;
        let atom = self.class_atom(class);
        if atom.is_none() && !matches!(class, Node::Name(_)) {
            self.expression(class);
        }
        let Some(name) = identifier_name(call.call.as_ref()) else {
            self.optional(call.call.as_ref());
            self.arguments(call.args.as_deref(), |_, _| true);
            return None;
        };
        // `parent::create()` hands `static` through
        let forwards = matches!(class, Node::Name(_) | Node::Identifier(_))
            && (atom == Some(Atom::Static)
                || resolved_name(class)
                    .is_some_and(|name| name.eq_ignore_ascii_case("self") || name.eq_ignore_ascii_case("parent")));
        let receiver = atom.and_then(|atom| {
            Some(Receiver {
                class_name: self.class_name(&atom)?,
                is_static: forwards,
            })
        });
        self.call(receiver, name, call.args.as_deref())
    }

    fn call(&mut self, receiver: Option<Receiver>, name: &'a str, arguments: Option<&[Node<'a>]>) -> Option<Type> {
        let declared = receiver
            .as_ref()
            .zip(self.signatures)
            .and_then(|(receiver, signatures)| signatures.declared_method(&receiver.class_name, name));
        self.method_arguments(declared, name, arguments);
        if is_first_class_callable(arguments.unwrap_or_default()) {
            return Some(Atom::class("Closure").into());
        }
        let receiver = receiver?;
        let declared_type = declared.map(|declared| &declared.return_type);
        if declared_type.is_some_and(|declared| declared.source.eq_ignore_ascii_case("never")) {
            self.die();
            return Some(Type::never());
        }
        let source = match declared_type {
            Some(declared) => declared.source.as_str(),
            None => {
                let owner = self.signatures?.builtin_method_owner(&receiver.class_name, name)?;
                nativefunction::method_return_type(&owner, name)?
            }
        };
        let own = Atom::class(&receiver.class_name);
        let returned = Type::parse(source)?
            .atoms()
            .iter()
            .map(|atom| match atom {
                Atom::Static if !receiver.is_static => own.clone(),
                _ => atom.clone(),
            })
            .collect();
        self.called(name, returned)
    }

    /// The type of a call, unless a check of the same call elsewhere in the body may narrow it.
    fn called(&self, name: &str, returned: Type) -> Option<Type> {
        (returned.atoms().len() == 1 || !self.facts.repeats_call(name)).then_some(returned)
    }

    pub(super) fn property(&mut self, object: &Type, property: &'a str) -> Option<Type> {
        if self.facts.narrows_property(property) {
            return None;
        }
        let receiver = self.receiver(object)?;
        let declared = if object.is(&Atom::Static) {
            self.class.properties.get(property).cloned()
        } else {
            None
        };
        let declared = match declared {
            Some(declared) => declared,
            None => {
                let declared = self.signatures?.read_property_type(&receiver.class_name, property)?;
                Type::parse(&declared.source)?
            }
        };
        // a check may narrow a union, which the pass does not follow for properties
        (declared.atoms().len() == 1).then_some(declared)
    }

    fn receiver(&self, object: &Type) -> Option<Receiver> {
        let [atom] = object.atoms() else {
            return None;
        };
        Some(Receiver {
            class_name: self.class_name(atom)?,
            is_static: *atom == Atom::Static,
        })
    }

    fn class_name(&self, atom: &Atom) -> Option<String> {
        match atom {
            Atom::Class(name) => Some(name.to_string()),
            Atom::Static if !self.class.name.is_empty() => Some(self.class.name.clone()),
            _ => None,
        }
    }

    pub(super) fn constructor_arguments(&mut self, class: Option<&Atom>, arguments: Option<&[Node<'a>]>) {
        let declared = class
            .and_then(|class| self.class_name(class))
            .zip(self.signatures)
            .and_then(|(class_name, signatures)| signatures.declared_method(&class_name, "__construct"));
        self.method_arguments(declared, "__construct", arguments);
    }

    fn method_arguments(&mut self, declared: Option<&Method>, name: &str, arguments: Option<&[Node<'a>]>) {
        if let Some(declared) = declared {
            self.arguments(arguments, |position, named| {
                method_by_reference(declared, position, named)
            });
            return;
        }
        let signatures = self.signatures;
        self.arguments(arguments, |position, named| {
            let position = named.is_none().then_some(position);
            signatures.is_none_or(|signatures| signatures.any_method_takes_by_reference(name, position))
                || nativeclass::any_method_takes_by_reference(name, position)
        });
    }

    /// The array variable a native function sorts, fills or steps through by reference, which stays an array.
    fn kept_array(&self, name: &str, arguments: Option<&[Node<'a>]>) -> Option<&'a str> {
        let name = name.trim_start_matches('\\').to_ascii_lowercase();
        if !ARRAY_KEEPING_FUNCTIONS.contains(&name.as_str())
            && !["end", "reset", "next", "prev"].contains(&name.as_str())
        {
            return None;
        }
        let Some(Node::Argument(argument)) = arguments?.first() else {
            return None;
        };
        if argument.name.is_some() || argument.variadic_tkn.is_some() {
            return None;
        }
        let Some(Node::ExprVariable(variable)) = &argument.expr else {
            return None;
        };
        let variable = identifier_name(variable.name.as_ref())?;
        let known = self.read(variable)?;
        (!known.atoms().is_empty() && known.atoms().iter().all(|atom| *atom == Atom::Array)).then_some(variable)
    }

    /// Walks the arguments. One passed by reference may come back as anything; takes_reference answers by position
    /// and by name.
    pub(super) fn arguments(
        &mut self,
        arguments: Option<&[Node<'a>]>,
        takes_reference: impl Fn(usize, Option<&str>) -> bool,
    ) {
        let arguments = arguments.unwrap_or_default();
        for argument in arguments {
            if let Node::Argument(argument) = argument {
                self.optional(argument.expr.as_ref());
            }
        }
        for (position, argument) in arguments.iter().enumerate() {
            let Node::Argument(argument) = argument else {
                continue;
            };
            let mut target = argument.expr.as_ref();
            while let Some(Node::ExprArrayDimFetch(fetch)) = target {
                target = fetch.var.as_ref();
            }
            if let Some(Node::ExprVariable(variable)) = target
                && let Some(name) = identifier_name(variable.name.as_ref())
                && self.env.as_ref().is_some_and(|env| env.contains_key(name))
                && takes_reference(position, identifier_name(argument.name.as_ref()))
            {
                self.write(name, None);
            }
        }
    }
}

/// The class a method is called on.
struct Receiver {
    class_name: String,
    /// Whether a returned `static` is the static of the calling class.
    is_static: bool,
}

fn method_by_reference(declared: &Method, position: usize, named: Option<&str>) -> bool {
    by_reference(
        declared
            .params
            .iter()
            .map(|known| (known.name.as_str(), known.by_reference, known.variadic)),
        position,
        named,
    )
}

fn by_reference<'p>(
    mut parameters: impl Iterator<Item = (&'p str, bool, bool)>,
    position: usize,
    named: Option<&str>,
) -> bool {
    match named {
        Some(named) => parameters.any(|(name, by_reference, _)| by_reference && name.trim_start_matches('$') == named),
        None => parameters.enumerate().any(|(index, (_, by_reference, variadic))| {
            by_reference && (index == position || (variadic && index < position))
        }),
    }
}
