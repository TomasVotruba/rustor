//! The widest type an expression may hold where the exact one is not known: what is declared, before a check the
//! pass does not follow narrows it.

use php_parser::ast::Node;

use super::{Atom, Flow, Type};
use crate::boolexpr;
use crate::callarg::is_first_class_callable;
use crate::nativefunction;
use crate::nodeutil::{identifier_name, node_id};
use crate::scope::class_like_name;

impl<'a> Flow<'a, '_> {
    /// The type of a walked expression, or its bound.
    pub(super) fn bound_at(&self, expr: &Node<'a>) -> Option<Type> {
        let id = node_id(expr);
        self.types.get(&id).or_else(|| self.bounds.get(&id)).cloned()
    }

    /// The bound of an expression of unknown type, once everything below it is walked.
    pub(super) fn bound(&self, expr: &Node<'a>) -> Option<Type> {
        match expr {
            Node::ExprBrackets(brackets) => self.bound_at(brackets.expr.as_ref()?),
            Node::ExprErrorSuppress(suppress) => self.bound_at(suppress.expr.as_ref()?),
            Node::ExprVariable(variable) => {
                let name = identifier_name(variable.name.as_ref())?;
                if name == "$this" {
                    // a static method has none, yet the rules read what it stands for
                    return Some(Atom::Static.into());
                }
                self.env.as_ref()?.bounds.get(name).cloned()
            }
            Node::ExprAssign(assign) => self.bound_at(assign.expr.as_ref()?),
            Node::ExprAssignCoalesce(assign) => self.coalesced(assign.var.as_ref()?, assign.expr.as_ref()?),
            Node::ExprBinaryCoalesce(coalesce) => self.coalesced(coalesce.left.as_ref()?, coalesce.right.as_ref()?),
            Node::ExprTernary(ternary) => {
                let chosen = match &ternary.if_true {
                    Some(if_true) => self.bound_at(if_true)?,
                    None => self.bound_at(ternary.cond.as_ref()?)?.truthy(),
                };
                Some(chosen.union(&self.bound_at(ternary.if_false.as_ref()?)?))
            }
            Node::ExprClone(clone) => self
                .bound_at(clone.expr.as_ref()?)
                .filter(|known| known.atoms().iter().all(Atom::is_object)),
            Node::ExprNew(new) => match new.class.as_ref()? {
                class @ Node::StmtClass(_) => Some(Atom::class(&class_like_name(class)).into()),
                _ => None,
            },
            Node::ExprPropertyFetch(fetch) => {
                let object = self.bound_at(fetch.var.as_ref()?)?;
                let property = identifier_name(fetch.prop.as_ref())?;
                self.over_classes(&object, |atom| self.declared_by(atom, property))
            }
            Node::ExprStaticPropertyFetch(fetch) => {
                let class = self.class_atom(fetch.class.as_ref()?)?;
                let Some(Node::ExprVariable(property)) = &fetch.prop else {
                    return None;
                };
                let property = identifier_name(property.name.as_ref())?.trim_start_matches('$');
                if class == Atom::Static || class == Atom::class(&self.class.name) {
                    return self.class.properties.get(property).cloned();
                }
                let declared = self
                    .signatures?
                    .property_type(&self.class_name(&class)?, property, true)?;
                Type::parse(&declared.source)
            }
            Node::ExprMethodCall(call) => {
                let object = self.bound_at(call.var.as_ref()?)?;
                self.returned(&object, call.method.as_ref(), call.args.as_deref())
            }
            Node::ExprNullsafeMethodCall(call) => {
                let object = self.bound_at(call.var.as_ref()?)?;
                let returned = self.returned(&object, call.method.as_ref(), call.args.as_deref())?;
                Some(returned.union(&Atom::Null.into()))
            }
            Node::ExprStaticCall(call) => {
                let class = self.class_atom(call.class.as_ref()?)?;
                self.returned(&class.into(), call.call.as_ref(), call.args.as_deref())
            }
            // a check PHPStan may read as `true` or `false` alone
            Node::ExprFunctionCall(_) if boolexpr::is_bool(expr) => Some(Type::bool()),
            _ => None,
        }
    }

    /// `$left ?? $right`.
    fn coalesced(&self, left: &Node<'a>, right: &Node<'a>) -> Option<Type> {
        Some(self.bound_at(left)?.without_null().union(&self.bound_at(right)?))
    }

    /// What any of the classes an object may be declares the method to return.
    fn returned(&self, object: &Type, method: Option<&Node<'a>>, arguments: Option<&[Node<'a>]>) -> Option<Type> {
        let name = identifier_name(method)?;
        if is_first_class_callable(arguments.unwrap_or_default()) {
            return Some(Atom::class("Closure").into());
        }
        self.over_classes(object, |atom| {
            let class_name = self.class_name(atom)?;
            let signatures = self.signatures?;
            let source = match signatures.declared_method(&class_name, name) {
                Some(declared) if declared.by_reference_return => return None,
                Some(declared) => declared.return_type.source.as_str(),
                None => {
                    let owner = signatures.builtin_method_owner(&class_name, name)?;
                    nativefunction::method_return_type(&owner, name)?
                }
            };
            let returned = Type::parse(source)?;
            Some(
                returned
                    .atoms()
                    .iter()
                    .map(|returned| if *returned == Atom::Static { atom } else { returned }.clone())
                    .collect(),
            )
        })
    }

    /// Joins what each class of an object type answers; null is never called or read.
    fn over_classes(&self, object: &Type, answer: impl Fn(&Atom) -> Option<Type>) -> Option<Type> {
        let object = object.without_null();
        let mut answers = object.atoms().iter().map(answer);
        let first = answers.next()??;
        answers.try_fold(first, |joined, next| Some(joined.union(&next?)))
    }

    fn declared_by(&self, atom: &Atom, property: &str) -> Option<Type> {
        if *atom == Atom::Static
            && let Some(own) = self.class.properties.get(property)
        {
            return Some(own.clone());
        }
        let declared = self.signatures?.read_property_type(&self.class_name(atom)?, property)?;
        Type::parse(&declared.source)
    }
}
