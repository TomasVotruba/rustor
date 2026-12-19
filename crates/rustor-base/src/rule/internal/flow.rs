//! Walks a file once, statement by statement, and records the native type of every expression it proves, as
//! PHPStan's scope does without docblocks: a local holds what its last write or check on the path leaves it,
//! branches join where they meet, a loop body is walked until its types settle.
//!
//! An expression the pass cannot type is left out of the map, never guessed. So is one PHPStan would narrow
//! in a way the pass does not follow.

use std::collections::HashMap;
use std::rc::Rc;

use php_parser::ast::Node;

use super::inarraychain::node_id;
use crate::classsignature::Collector;
use facts::Facts;
pub use types::{Atom, Type};

mod calls;
mod conditions;
mod expressions;
mod facts;
mod statements;
mod types;

/// The type of each expression the pass proved, by node identity. Holds until a rule changes the tree.
#[derive(Debug, Default)]
pub struct TypeMap {
    types: HashMap<usize, Type>,
}

impl TypeMap {
    pub fn of(root: &Node<'_>, signatures: Option<&Collector>) -> TypeMap {
        let mut flow = Flow {
            signatures,
            types: HashMap::new(),
            class: ClassScope::default(),
            namespace: String::new(),
            facts: Rc::new(Facts::collect(std::iter::once(root))),
            env: Some(Env::new()),
            jumps: Vec::new(),
            tries: Vec::new(),
        };
        flow.statement(root);
        TypeMap { types: flow.types }
    }

    /// The type of an expression of the walked tree; None when the pass did not prove it.
    pub fn get(&self, expr: &Node<'_>) -> Option<&Type> {
        self.types.get(&node_id(expr))
    }
}

/// The variables of known type on the current path, `$` included. One that is missing may hold anything, one of
/// the never type is undefined.
type Env<'a> = HashMap<&'a str, Type>;

/// The class-like the walk is in.
#[derive(Clone, Default)]
struct ClassScope {
    /// Empty outside a class, in an anonymous class and in a trait, where `self` is another class.
    name: String,
    parent: String,
    /// Whether `$this` may be read.
    has_this: bool,
    /// The declared types of the instance properties, by name without `$`.
    properties: Rc<HashMap<String, Type>>,
    /// The types of the constants declared here, by name.
    constants: HashMap<String, Type>,
}

/// What reaches the end and the next round of a loop or `switch` by `break` and `continue`.
#[derive(Default)]
struct Jump<'a> {
    breaks: Vec<Env<'a>>,
    continues: Vec<Env<'a>>,
}

struct Flow<'a, 's> {
    signatures: Option<&'s Collector>,
    types: HashMap<usize, Type>,
    class: ClassScope,
    /// The namespace the walk is in, empty for the global one
    namespace: String,
    facts: Rc<Facts<'a>>,
    /// None on a path that cannot be reached
    env: Option<Env<'a>>,
    jumps: Vec<Jump<'a>>,
    /// Per open `try`, what the variables may hold when it throws
    tries: Vec<Env<'a>>,
}

impl<'a> Flow<'a, '_> {
    /// Walks a function body in a scope of its own.
    fn function(&mut self, facts: Facts<'a>, env: Env<'a>, walk: impl FnOnce(&mut Self)) {
        let env = env.into_iter().filter(|(name, _)| facts.tracks(name)).collect();
        let outer_facts = std::mem::replace(&mut self.facts, Rc::new(facts));
        let outer_env = self.env.replace(env);
        let outer_jumps = std::mem::take(&mut self.jumps);
        let outer_tries = std::mem::take(&mut self.tries);
        walk(self);
        self.facts = outer_facts;
        self.env = outer_env;
        self.jumps = outer_jumps;
        self.tries = outer_tries;
    }

    fn read(&self, name: &str) -> Option<Type> {
        self.env.as_ref()?.get(name).filter(|known| !known.is_never()).cloned()
    }

    /// Writes a variable; None stops knowing its type.
    fn write(&mut self, name: &'a str, value: Option<Type>) {
        let value = value.filter(|_| self.facts.tracks(name));
        for thrown in &mut self.tries {
            match (&value, thrown.get_mut(name)) {
                (Some(value), Some(known)) => *known = known.union(value),
                (None, _) => {
                    thrown.remove(name);
                }
                _ => {}
            }
        }
        if let Some(env) = &mut self.env {
            set(env, name, value);
        }
    }

    fn die(&mut self) {
        self.env = None;
    }
}

fn set<'a>(env: &mut Env<'a>, name: &'a str, value: Option<Type>) {
    match value {
        Some(value) => env.insert(name, value),
        None => env.remove(name),
    };
}

/// What holds where two paths meet: a variable both know may hold either type. The types of the left path come first,
/// as in PHPStan's `$left->mergeWith($right)`.
fn join<'a>(left: Option<Env<'a>>, right: Option<Env<'a>>) -> Option<Env<'a>> {
    let (Some(left), Some(right)) = (&left, &right) else {
        return left.or(right);
    };
    Some(
        left.iter()
            .filter_map(|(name, known)| Some((*name, known.union(right.get(name)?))))
            .collect(),
    )
}

#[cfg(test)]
mod tests;
