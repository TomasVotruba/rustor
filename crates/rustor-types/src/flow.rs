//! Walks a file once, statement by statement, and records the native type of every expression it proves, as
//! PHPStan's scope does without docblocks: a local holds what its last write or check on the path leaves it,
//! branches join where they meet, a loop body is walked until its types settle.
//!
//! An expression the pass cannot type is left out of the map, never guessed. So is one PHPStan would narrow
//! in a way the pass does not follow.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use php_parser::ast::Node;

use super::nodeutil::{identifier_name, node_id};
use super::nodewalk::inspect;
use crate::classsignature::Collector;
use facts::Facts;
pub use types::{Atom, Items, Kind, Type};

mod asserts;
mod bounds;
mod calls;
mod checkedcalls;
mod conditions;
mod expressions;
mod facts;
mod held;
mod statements;
mod types;

/// The type of each expression the pass proved, by node identity. Holds until a rule changes the tree.
#[derive(Debug, Default)]
pub struct TypeMap {
    types: HashMap<usize, Type>,
    /// The variable reads a path reaches without a write.
    maybe_undefined: HashSet<usize>,
    /// The bound of each expression without a proven type.
    bounds: HashMap<usize, Type>,
    /// The type of each property fetch whose `@var` PHPStan reads.
    documented: HashMap<usize, Type>,
    /// The expression each variable read was assigned, by id.
    values: HashMap<usize, usize>,
    /// The constant fetches that read a string PHP never reads as a number.
    non_numeric: HashSet<usize>,
    /// The method calls typed by the native return type of a method that returns no template.
    natively_declared_calls: HashSet<usize>,
    /// The `str_replace()` calls on a subject that may be a string and never an array.
    replaced_strings: HashSet<usize>,
    /// The expressions of a non-empty array type, which Rector reads as an array of mixed.
    non_empty: HashSet<usize>,
}

impl TypeMap {
    pub fn of(root: &Node<'_>, signatures: Option<&Collector>) -> TypeMap {
        TypeMap::for_php(root, signatures, false)
    }

    /// Like [`Self::of`], before PHP 8.0 leaving out the calls of the native functions whose return type it changed,
    /// as `substr()` that returned false.
    pub fn for_php(root: &Node<'_>, signatures: Option<&Collector>, before_php80: bool) -> TypeMap {
        let mut flow = Flow {
            signatures,
            before_php80,
            types: HashMap::new(),
            maybe_undefined: HashSet::new(),
            bounds: HashMap::new(),
            documented: HashMap::new(),
            values: HashMap::new(),
            non_numeric: HashSet::new(),
            iterated: HashMap::new(),
            natively_declared_calls: HashSet::new(),
            replaced_strings: HashSet::new(),
            aside: false,
            last: None,
            class: ClassScope::default(),
            namespace: String::new(),
            facts: Rc::new(Facts::of_file(root)),
            env: Some(Env::default()),
            jumps: Vec::new(),
            tries: Vec::new(),
            matches_parameter: None,
            returns: Vec::new(),
            closure_returns: HashMap::new(),
            this: None,
            binding: None,
            declared_call: None,
            declared_calls: HashMap::new(),
            closure_parameters: HashMap::new(),
            callback_parameters: HashMap::new(),
            literal_items: HashMap::new(),
            captured: HashMap::new(),
            keep_exits: false,
            exits: None,
            kept_exits: Vec::new(),
        };
        flow.statement(root);
        flow.attributes(root);
        let mut non_empty = HashSet::new();
        for map in [&mut flow.types, &mut flow.bounds, &mut flow.documented] {
            for (id, known) in map.iter_mut() {
                if let Some(corrected) = known.corrected() {
                    *known = corrected;
                    non_empty.insert(*id);
                }
            }
        }
        TypeMap {
            types: flow.types,
            maybe_undefined: flow.maybe_undefined,
            bounds: flow.bounds,
            documented: flow.documented,
            values: flow.values,
            non_numeric: flow.non_numeric,
            natively_declared_calls: flow.natively_declared_calls,
            replaced_strings: flow.replaced_strings,
            non_empty,
        }
    }

    /// Whether the pass proved a non-empty array, which it gives as an array of mixed, as Rector's `getType` does.
    pub fn is_non_empty_array(&self, expr: &Node<'_>) -> bool {
        match expr {
            Node::ExprBrackets(brackets) => brackets.expr.as_ref().is_some_and(|expr| self.is_non_empty_array(expr)),
            _ => self.non_empty.contains(&node_id(expr)),
        }
    }

    /// The id of the expression a variable read was assigned, when every path here assigned it that one.
    pub fn value_id(&self, expr: &Node<'_>) -> Option<usize> {
        match expr {
            Node::ExprBrackets(brackets) => self.value_id(brackets.expr.as_ref()?),
            _ => self.values.get(&node_id(expr)).copied(),
        }
    }

    /// Whether an expression is a constant holding a string PHP never reads as a number, or a variable assigned one.
    pub fn is_non_numeric_constant(&self, expr: &Node<'_>) -> bool {
        self.non_numeric.contains(&node_id(expr))
            || self
                .value_id(expr)
                .is_some_and(|value| self.non_numeric.contains(&value))
    }

    /// The type of an expression of the walked tree; None when the pass did not prove it.
    pub fn get(&self, expr: &Node<'_>) -> Option<&Type> {
        self.types.get(&node_id(expr))
    }

    /// The type of an expression, or the widest one it may hold where the pass proves none: what is declared, also in
    /// code no path reaches. A check PHPStan follows may narrow it further.
    pub fn bound(&self, expr: &Node<'_>) -> Option<&Type> {
        self.get(expr).or_else(|| self.bounds.get(&node_id(expr)))
    }

    /// The type of an expression as PHPStan's `getType` reads it, with the `@var` of a property the path left as
    /// declared; [`Self::get`] for any other.
    pub fn documented(&self, expr: &Node<'_>) -> Option<&Type> {
        self.documented.get(&node_id(expr)).or_else(|| self.get(expr))
    }

    /// Whether a method call is typed by the native return type of the method it reaches, which returns no template
    /// PHPStan would resolve by the generics instead.
    pub fn is_declared_call(&self, expr: &Node<'_>) -> bool {
        self.natively_declared_calls.contains(&node_id(expr))
    }

    /// Whether the expression is `str_replace()`, `str_ireplace()` or `substr_replace()` on a subject that may be a
    /// string and never an array, as `?string` or `int|string`. It is typed as declared, `string|array`, as PHPStan
    /// reads it for a method return type, but PHPStan's extension reads it as `string` for a closure.
    pub fn replaces_in_string(&self, expr: &Node<'_>) -> bool {
        self.replaced_strings.contains(&node_id(expr))
    }

    /// The one native type of an expression or of its bound, Unknown where the pass proves none or several.
    pub fn kind(&self, expr: &Node<'_>) -> Kind {
        self.bound(expr).map_or(Kind::Unknown, Type::kind)
    }

    /// Whether some path leaves the variable read undefined.
    pub fn is_maybe_undefined(&self, expr: &Node<'_>) -> bool {
        self.maybe_undefined.contains(&node_id(expr))
    }

    /// Like [`Self::get`], also None for a variable some path leaves undefined, which reads as null.
    pub fn get_defined(&self, expr: &Node<'_>) -> Option<&Type> {
        self.get(expr)
            .filter(|_| !self.maybe_undefined.contains(&node_id(expr)))
    }
}

/// What PHPStan reads a variable as where a path that knows it only by its docblock joins one that knows its type:
/// the union of both, where both are scalars.
fn scalar_documented<'a>(documented: &Env<'a>, known: &Env<'a>) -> Vec<(&'a str, Type)> {
    let is_scalar = |value: &Type| {
        !value.is_never()
            && value.atoms().iter().all(|atom| {
                matches!(
                    atom.base(),
                    Atom::Int | Atom::Float | Atom::String | Atom::True | Atom::False
                )
            })
    };
    documented
        .documented
        .iter()
        .filter(|(name, item)| {
            !known.documented.contains_key(*name) && !documented.variables.contains_key(*name) && is_scalar(item)
        })
        .filter_map(|(name, item)| {
            let value = known.variables.get(name).filter(|value| is_scalar(value))?;
            Some((*name, item.union(value)))
        })
        .collect()
}

/// What the current path knows.
#[derive(Clone, Default, PartialEq)]
struct Env<'a> {
    /// The variables of known type, `$` included. One that is missing may hold anything, one of the never type is
    /// undefined.
    variables: HashMap<&'a str, Type>,
    /// The variables of known type some path here leaves undefined.
    maybe_undefined: HashSet<&'a str>,
    /// The bounds of the variables of unknown type.
    bounds: HashMap<&'a str, Type>,
    /// The native function names a variable holds, each one a string literal some path assigned it.
    names: HashMap<&'a str, Vec<String>>,
    /// What PHPStan reads a variable of unknown native type as, with the callbacks and the values followed.
    documented: HashMap<&'a str, Type>,
    /// What a check proved a variable of unknown type does not hold.
    excluded: HashMap<&'a str, Vec<Atom>>,
    /// The expression a variable was assigned, by id.
    values: HashMap<&'a str, usize>,
    /// What calling the closure or arrow function each local holds returns, where it is known.
    closures: HashMap<&'a str, ClosureReturn>,
    /// The array of each local built from array literals and item writes of known type, with its items: PHPStan
    /// knows them natively.
    built: HashMap<&'a str, Type>,
    /// The properties written or checked, by variable and name: `$this->name`. One that is missing is as declared,
    /// one without a type may hold anything.
    properties: HashMap<(&'a str, &'a str), Option<Type>>,
    /// The items a check narrowed, by variable and literal key as written: `$options['data']`. Any write or call
    /// stops knowing them.
    items: HashMap<(&'a str, &'a str), Type>,
    /// The method calls a check narrowed, by their code.
    calls: HashMap<String, CheckedCall<'a>>,
    /// What the check each variable was assigned proves of the other variables, `$isNew = null === $handler`, as
    /// PHPStan's conditional expressions, until one of them is written.
    conditions: HashMap<&'a str, Rc<Condition<'a>>>,
    /// The objects a variable held before an `instanceof` of a class not surely related to them, by name. PHPStan
    /// makes an intersection there, which a path joining with one of these objects widens back to it.
    intersected: HashMap<&'a str, Type>,
}

/// The types a check leaves the variables it narrows where it holds and where it fails.
#[derive(Clone, PartialEq)]
struct Condition<'a> {
    holds: Vec<(&'a str, Type)>,
    fails: Vec<(&'a str, Type)>,
}

impl Condition<'_> {
    fn mentions(&self, name: &str) -> bool {
        self.holds.iter().chain(&self.fails).any(|(known, _)| *known == name)
    }
}

/// What a check left of the type of a method call, until something may change what it returns.
#[derive(Clone, PartialEq)]
struct CheckedCall<'a> {
    /// The variables the call reads, `$` included.
    variables: Vec<&'a str>,
    known: Type,
}

/// What calling a closure or arrow function returns.
#[derive(Clone, PartialEq)]
struct ClosureReturn {
    known: Type,
    /// Whether that is the native type it declares, rather than one read from its body.
    is_declared: bool,
}

/// The names, the documented types, the excluded types, the values, the closure returns and the built arrays of the
/// variables of an [`Env`].
type Held<'a> = (
    HashMap<&'a str, Vec<String>>,
    HashMap<&'a str, Type>,
    HashMap<&'a str, Vec<Atom>>,
    HashMap<&'a str, usize>,
    HashMap<&'a str, ClosureReturn>,
    HashMap<&'a str, Type>,
);

/// What a check or a write is about.
#[derive(Clone, Copy)]
enum Place<'a> {
    Variable(&'a str),
    /// The variable holding the object, `$` included, and the property name.
    Property(&'a str, &'a str),
    /// The variable holding the array or `ArrayAccess` object, `$` included, and the literal key as written.
    Item(&'a str, &'a str),
}

impl<'a> Place<'a> {
    /// An item of a variable by a literal string or int key, as `$options['data']`.
    fn item(expr: &Node<'a>) -> Option<Place<'a>> {
        let Node::ExprArrayDimFetch(fetch) = expr else {
            return None;
        };
        let Some(Node::ExprVariable(variable)) = &fetch.var else {
            return None;
        };
        let variable = identifier_name(variable.name.as_ref()).filter(|name| *name != "$this")?;
        let key = match fetch.dim.as_ref()? {
            Node::ScalarString(literal) => literal.value?,
            Node::ScalarLnumber(literal) => literal.value?,
            _ => return None,
        };
        Some(Place::Item(variable, std::str::from_utf8(key).ok()?))
    }

    fn of(expr: &Node<'a>) -> Option<Place<'a>> {
        match expr {
            Node::ExprVariable(variable) => Some(Place::Variable(identifier_name(variable.name.as_ref())?)),
            Node::ExprPropertyFetch(fetch) => {
                let Some(Node::ExprVariable(object)) = &fetch.var else {
                    return None;
                };
                let object = identifier_name(object.name.as_ref())?;
                Some(Place::Property(object, identifier_name(fetch.prop.as_ref())?))
            }
            _ => None,
        }
    }
}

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
    /// The ones without hooks, typed or not.
    plain_properties: Rc<HashSet<String>>,
    /// The readonly ones, which no call changes.
    readonly_properties: Rc<HashSet<String>>,
    /// The types of the constants declared here, by name.
    constants: HashMap<String, Type>,
    /// The ones holding a string PHP never reads as a number.
    non_numeric_constants: HashSet<String>,
    /// The arrays with their items of the constants declared here holding an array literal, by name.
    constant_arrays: HashMap<String, Type>,
}

/// What reaches the end and the next round of a loop or `switch` by `break` and `continue`.
#[derive(Default)]
struct Jump<'a> {
    breaks: Vec<Env<'a>>,
    continues: Vec<Env<'a>>,
}

struct Flow<'a, 's> {
    signatures: Option<&'s Collector>,
    /// Whether the code runs before PHP 8.0, which changed what some native functions return.
    before_php80: bool,
    types: HashMap<usize, Type>,
    maybe_undefined: HashSet<usize>,
    bounds: HashMap<usize, Type>,
    documented: HashMap<usize, Type>,
    values: HashMap<usize, usize>,
    non_numeric: HashSet<usize>,
    /// The key and item types of the arrays assigned to a variable, by the id of the assigned expression.
    iterated: HashMap<usize, Items>,
    natively_declared_calls: HashSet<usize>,
    replaced_strings: HashSet<usize>,
    /// Whether the walk is in code no path reaches, which only gets bounds.
    aside: bool,
    /// Where the last path ended.
    last: Option<Env<'a>>,
    class: ClassScope,
    /// The namespace the walk is in, empty for the global one
    namespace: String,
    facts: Rc<Facts<'a>>,
    /// None on a path that cannot be reached
    env: Option<Env<'a>>,
    jumps: Vec<Jump<'a>>,
    /// Per open `try`, what the variables may hold when it throws
    tries: Vec<Env<'a>>,
    /// The parameter, by address, a call passes its matches to, as `preg_replace_callback()` does
    matches_parameter: Option<usize>,
    /// The object `$this` is bound to in the closure walked, where `Closure::bind()` or `call()` binds it.
    this: Option<Type>,
    /// The types the function walked returns, one per reachable `return`, None for one without a value of known
    /// type or a `yield`.
    returns: Vec<Option<Type>>,
    /// What each closure and arrow function walked returns, by id, where it is known.
    closure_returns: HashMap<usize, ClosureReturn>,
    /// The closure, by address, a call binds next, with the object.
    binding: Option<(usize, Type)>,
    /// The type the method last called declares.
    declared_call: Option<Type>,
    /// The declared type of each method call, by id, whatever a check of the same call leaves of it.
    declared_calls: HashMap<usize, Type>,
    /// The parameters of each closure and arrow function, by address: name, by reference, variadic.
    closure_parameters: HashMap<usize, Vec<(&'a str, bool, bool)>>,
    /// The types a called method documents the parameters of a closure passed to it with, by parameter address.
    callback_parameters: HashMap<usize, Type>,
    /// The type of each item of the array literals assigned to a variable, by its key as written, by the id of the
    /// literal.
    literal_items: HashMap<usize, Vec<(String, Type)>>,
    /// The array literal each variable the closure walked takes by value held, by id.
    captured: HashMap<&'a str, usize>,
    /// Whether the next function walked keeps the paths leaving it, for the by-reference uses of a closure.
    keep_exits: bool,
    /// The paths leaving the function walked by a `return`, where kept.
    exits: Option<Vec<Env<'a>>>,
    /// The paths that left the last function walked keeping them, its end included.
    kept_exits: Vec<Env<'a>>,
}

impl<'a> Flow<'a, '_> {
    /// Walks a function body in a scope of its own.
    /// Walks a function body, and gives what it returns where every path returns a value of known type.
    fn function(&mut self, facts: Facts<'a>, mut env: Env<'a>, walk: impl FnOnce(&mut Self)) -> Option<Type> {
        env.untrack(&facts);
        let outer_facts = std::mem::replace(&mut self.facts, Rc::new(facts));
        let outer_env = self.env.replace(env);
        let outer_jumps = std::mem::take(&mut self.jumps);
        let outer_tries = std::mem::take(&mut self.tries);
        let outer_last = self.last.take();
        let outer_returns = std::mem::take(&mut self.returns);
        let keep_exits = std::mem::take(&mut self.keep_exits);
        let outer_exits = std::mem::replace(&mut self.exits, keep_exits.then(Vec::new));
        walk(self);
        if let Some(mut exits) = std::mem::replace(&mut self.exits, outer_exits) {
            exits.extend(self.env.clone());
            self.kept_exits = exits;
        }
        let returns = std::mem::replace(&mut self.returns, outer_returns);
        let returned = if self.env.is_none() {
            returns
                .into_iter()
                .try_fold(Type::never(), |known, returned| Some(known.union(&returned?)))
                .filter(|known| !known.is_never())
        } else {
            None
        };
        self.last = outer_last;
        self.facts = outer_facts;
        self.env = outer_env;
        self.jumps = outer_jumps;
        self.tries = outer_tries;
        returned
    }

    fn read(&self, name: &str) -> Option<Type> {
        Some(self.normalized(self.env.as_ref()?.variable(name)?))
    }

    /// The type without the classes another class of the union is a parent of, as PHPStan writes it.
    fn normalized(&self, known: Type) -> Type {
        let is_class = |atom: &&Atom| matches!(atom, Atom::Class(_));
        if known.atoms().iter().filter(is_class).count() < 2 {
            return known;
        }
        known.keep(|atom| {
            !known
                .atoms()
                .iter()
                .any(|parent| parent != atom && self.is_instance(atom, parent) && !self.is_instance(parent, atom))
        })
    }

    /// Writes a variable; None stops knowing its type.
    fn write(&mut self, name: &'a str, value: Option<Type>) {
        self.write_bound(name, value, None);
    }

    /// Writes a variable, with the bound of a value of unknown type.
    fn write_bound(&mut self, name: &'a str, value: Option<Type>, bound: Option<Type>) {
        let bound = value.clone().or(bound).filter(|_| self.facts.tracks_bound(name));
        let value = value.filter(|_| self.facts.tracks(name));
        for thrown in &mut self.tries {
            let widened = thrown
                .bound(name)
                .zip(value.as_ref().or(bound.as_ref()))
                .map(|(known, value)| known.union(value));
            thrown.forget_held(name);
            thrown.forget_calls(name, None);
            thrown.properties.retain(|(object, _), _| *object != name);
            match (&value, thrown.variables.get_mut(name)) {
                (Some(value), Some(known)) => {
                    if known.is_never() || value.is_never() {
                        thrown.maybe_undefined.insert(name);
                    }
                    *known = known.union(value);
                }
                (None, _) => {
                    thrown.variables.remove(name);
                }
                _ => {}
            }
            thrown.set_bound(name, widened);
        }
        if let Some(env) = &mut self.env {
            env.properties.retain(|(object, _), _| *object != name);
            env.forget_held(name);
            env.forget_calls(name, None);
            env.maybe_undefined.remove(name);
            env.set(name, value);
            env.set_bound(name, bound);
        }
    }

    /// Writes a property; None leaves it as declared.
    fn write_property(&mut self, object: &'a str, property: &'a str, value: Option<Type>) {
        let place = (object, property);
        self.forget_calls(object, None);
        for thrown in &mut self.tries {
            match (&value, thrown.properties.get_mut(&place)) {
                (Some(value), Some(Some(known))) => *known = known.union(value),
                (None, _) => {
                    thrown.properties.remove(&place);
                }
                _ => {}
            }
        }
        if let Some(env) = &mut self.env {
            match value {
                Some(value) => env.properties.insert(place, Some(value)),
                None => env.properties.remove(&place),
            };
        }
    }

    /// Stops knowing a property.
    fn forget_property(&mut self, object: &'a str, property: &'a str) {
        self.forget_calls(object, None);
        for env in self.tries.iter_mut().chain(&mut self.env) {
            env.properties.insert((object, property), None);
        }
    }

    /// Takes the properties of an object back to what they declare, after a call that surely changes something.
    fn reset_properties(&mut self, object: &str) {
        let readonly = Rc::clone(&self.class.readonly_properties);
        for env in self.tries.iter_mut().chain(&mut self.env) {
            env.properties
                .retain(|(known, property), _| *known != object || (object == "$this" && readonly.contains(*property)));
        }
    }

    /// Stops knowing the written or checked properties of an object, after a call that may change something.
    fn forget_properties(&mut self, object: &str) {
        for env in self.tries.iter_mut().chain(&mut self.env) {
            env.forget_properties(object);
        }
    }

    /// Stops knowing the checked calls that read a variable, other than those made on the result of the given one.
    fn forget_calls(&mut self, variable: &str, made_on: Option<&str>) {
        for env in self.tries.iter_mut().chain(&mut self.env) {
            env.forget_calls(variable, made_on);
        }
    }

    fn die(&mut self) {
        if let Some(env) = self.env.take() {
            self.last = Some(env);
        }
    }

    /// Types the arguments of the attributes, constant expressions no path runs.
    fn attributes(&mut self, root: &Node<'a>) {
        inspect(root, &mut |node| {
            if let Node::Attribute(attribute) = node {
                self.env = Some(Env::default());
                for argument in attribute.args.iter().flatten() {
                    if let Node::Argument(argument) = argument {
                        self.optional(argument.expr.as_ref());
                    }
                }
            }
            true
        });
    }

    /// Walks code no path reaches, starting from where the path ended.
    fn unreachable(&mut self, walk: impl FnOnce(&mut Self)) {
        let Some(env) = self.last.clone() else {
            return;
        };
        let outer_aside = std::mem::replace(&mut self.aside, true);
        let outer_jumps = std::mem::take(&mut self.jumps);
        let outer_tries = std::mem::take(&mut self.tries);
        self.env = Some(env);
        walk(self);
        self.env = None;
        self.aside = outer_aside;
        self.jumps = outer_jumps;
        self.tries = outer_tries;
    }
}

impl<'a> Env<'a> {
    /// The type of a defined variable.
    fn variable(&self, name: &str) -> Option<Type> {
        self.variables.get(name).filter(|known| !known.is_never()).cloned()
    }

    fn set(&mut self, name: &'a str, value: Option<Type>) {
        match value {
            Some(value) => self.variables.insert(name, value),
            None => self.variables.remove(name),
        };
        self.bounds.remove(name);
        self.items.retain(|(variable, _), _| *variable != name);
        self.intersected.remove(name);
    }

    /// Stops knowing the variables something may write behind the statements' back.
    fn untrack(&mut self, facts: &Facts<'a>) {
        let untracked = self.variables.extract_if(|name, _| !facts.tracks(name));
        self.bounds.extend(untracked.filter(|(_, known)| !known.is_never()));
        self.bounds.retain(|name, _| facts.tracks_bound(name));
        self.names.retain(|name, _| facts.tracks(name));
        self.documented.retain(|name, _| facts.tracks(name));
        self.excluded.retain(|name, _| facts.tracks(name));
        self.values.retain(|name, _| facts.tracks(name));
        self.closures.retain(|name, _| facts.tracks(name));
        self.calls
            .retain(|_, checked| checked.variables.iter().all(|name| facts.tracks(name)));
        self.built.retain(|name, _| facts.tracks(name));
        self.items.retain(|(name, _), _| facts.tracks(name));
        self.conditions.retain(|name, condition| {
            facts.tracks(name)
                && condition
                    .holds
                    .iter()
                    .chain(&condition.fails)
                    .all(|(known, _)| facts.tracks(known))
        });
        self.intersected.retain(|name, _| facts.tracks(name));
    }

    /// The type of a variable, the never type included, or its bound.
    fn bound(&self, name: &str) -> Option<&Type> {
        self.variables.get(name).or_else(|| self.bounds.get(name))
    }

    /// Sets the bound of a variable, unless its type is known.
    fn set_bound(&mut self, name: &'a str, bound: Option<Type>) {
        match bound.filter(|bound| !bound.is_never() && !self.variables.contains_key(name)) {
            Some(bound) => self.bounds.insert(name, bound),
            None => self.bounds.remove(name),
        };
    }

    /// Notes that a variable holds a non-empty array, in what PHPStan reads it as too.
    fn prove_non_empty(&mut self, place: Place<'a>) {
        let Place::Variable(name) = place else {
            return;
        };
        if let Some(known) = self.variables.get(name) {
            let proven = known.non_empty();
            self.variables.insert(name, proven);
        }
        if let Some(documented) = self.documented.get(name) {
            let proven = documented.non_empty();
            self.documented.insert(name, proven);
        }
    }

    /// Notes that a variable is not null, in what PHPStan reads it as.
    fn prove_not_null(&mut self, place: Place<'a>) {
        if let Place::Variable(name) = place
            && let Some(documented) = self.documented.get(name)
        {
            let proven = documented.without_null();
            self.documented.insert(name, proven);
        }
    }

    /// Narrows a place; None stops knowing it.
    fn narrow(&mut self, place: Place<'a>, value: Option<Type>) {
        match place {
            Place::Variable(name) => {
                let bound = self.bound(name).cloned();
                // what PHPStan reads the variable as loses the members the check rules out, as null by `is_null()`
                if let (Some(value), Some(documented)) = (&value, self.documented.get(name)) {
                    let narrowed = documented
                        .keep(|atom| atom.is_object() || value.atoms().iter().any(|known| known.base() == atom.base()));
                    if narrowed.is_never() {
                        self.documented.remove(name);
                    } else {
                        self.documented.insert(name, narrowed);
                    }
                }
                self.set(name, value);
                self.set_bound(name, bound);
            }
            Place::Property(object, property) => {
                self.properties.insert((object, property), value);
            }
            Place::Item(variable, key) => {
                match value {
                    Some(value) => self.items.insert((variable, key), value),
                    None => self.items.remove(&(variable, key)),
                };
            }
        }
    }

    /// What the variables hold beyond their types.
    fn held(&self) -> Held<'a> {
        (
            self.names.clone(),
            self.documented.clone(),
            self.excluded.clone(),
            self.values.clone(),
            self.closures.clone(),
            self.built.clone(),
        )
    }

    fn hold(&mut self, (names, documented, excluded, values, closures, built): Held<'a>) {
        self.names = names;
        self.documented = documented;
        self.excluded = excluded;
        self.values = values;
        self.closures = closures;
        self.built = built;
    }

    /// Whether the variable holds something beyond its type.
    fn holds(&self, name: &str) -> bool {
        self.values.contains_key(name)
            || self.names.contains_key(name)
            || self.documented.contains_key(name)
            || self.excluded.contains_key(name)
            || self.closures.contains_key(name)
            || self.built.contains_key(name)
    }

    /// Stops knowing what a variable held, once it is written.
    fn forget_held(&mut self, name: &str) {
        self.names.remove(name);
        self.documented.remove(name);
        self.excluded.remove(name);
        self.values.remove(name);
        self.closures.remove(name);
        self.built.remove(name);
        self.conditions
            .retain(|known, condition| *known != name && !condition.mentions(name));
        self.intersected.remove(name);
    }

    fn forget_calls(&mut self, variable: &str, made_on: Option<&str>) {
        self.calls.retain(|call, checked| {
            !checked.variables.contains(&variable) || made_on.is_some_and(|made_on| call.starts_with(made_on))
        });
    }

    fn forget_properties(&mut self, object: &str) {
        for ((known, _), value) in &mut self.properties {
            if *known == object {
                *value = None;
            }
        }
    }
}

/// What holds where two paths meet: a variable both know may hold either type, a property only one of them wrote or
/// checked is as declared again. The types of the left path come first,
/// as in PHPStan's `$left->mergeWith($right)`.
fn join<'a>(left: Option<Env<'a>>, right: Option<Env<'a>>) -> Option<Env<'a>> {
    let (Some(left), Some(right)) = (&left, &right) else {
        return left.or(right);
    };
    let variables = left.variables.iter();
    let mut maybe_undefined: HashSet<_> = left.maybe_undefined.union(&right.maybe_undefined).copied().collect();
    maybe_undefined.extend(variables.clone().filter_map(|(name, known)| {
        let other = right.variables.get(name)?;
        (known.is_never() != other.is_never()).then_some(*name)
    }));
    let mut properties: HashMap<_, _> = left
        .properties
        .iter()
        .filter_map(|(place, known)| {
            let other = right.properties.get(place)?.as_ref();
            Some((
                *place,
                known.as_ref().zip(other).map(|(known, other)| known.union(other)),
            ))
        })
        .collect();
    let unknown = |env: &Env<'a>| env.properties.clone().into_iter().filter(|(_, known)| known.is_none());
    properties.extend(unknown(left).chain(unknown(right)));
    let mut joined = Env {
        variables: variables
            .filter_map(|(name, known)| Some((*name, known.union(right.variables.get(name)?))))
            .collect(),
        maybe_undefined,
        bounds: HashMap::new(),
        names: left
            .names
            .iter()
            .filter_map(|(name, held)| {
                let mut held = held.clone();
                for other in right.names.get(name)? {
                    if !held.contains(other) {
                        held.push(other.clone());
                    }
                }
                Some((*name, held))
            })
            .collect(),
        // two arrays of known items join as one of the items of both
        documented: left
            .documented
            .iter()
            .filter_map(|(name, item)| {
                let other = right.documented.get(name)?;
                if other == item {
                    return Some((*name, item.clone()));
                }
                let is_array = |known: &Type| matches!(known.atoms(), [Atom::Array(Some(_))]);
                (is_array(item) && is_array(other)).then(|| (*name, item.union(other)))
            })
            .chain(scalar_documented(left, right))
            .chain(scalar_documented(right, left))
            .collect(),
        values: left
            .values
            .iter()
            .filter(|(name, value)| right.values.get(*name) == Some(value))
            .map(|(name, value)| (*name, *value))
            .collect(),
        excluded: left
            .excluded
            .iter()
            .filter_map(|(name, excluded)| {
                let other = right.excluded.get(name)?;
                Some((
                    *name,
                    excluded.iter().filter(|atom| other.contains(atom)).cloned().collect(),
                ))
            })
            .collect(),
        properties,
        closures: left
            .closures
            .iter()
            .filter(|(name, returned)| right.closures.get(*name) == Some(returned))
            .map(|(name, returned)| (*name, returned.clone()))
            .collect(),
        calls: left
            .calls
            .iter()
            .filter_map(|(call, checked)| {
                let known = checked.known.union(&right.calls.get(call)?.known);
                let variables = checked.variables.clone();
                Some((call.clone(), CheckedCall { variables, known }))
            })
            .collect(),
        built: left
            .built
            .iter()
            .filter_map(|(name, known)| Some((*name, known.union(right.built.get(name)?))))
            .collect(),
        items: left
            .items
            .iter()
            .filter_map(|(item, known)| Some((*item, known.union(right.items.get(item)?))))
            .collect(),
        conditions: left
            .conditions
            .iter()
            .filter(|(name, condition)| right.conditions.get(*name) == Some(condition))
            .map(|(name, condition)| (*name, Rc::clone(condition)))
            .collect(),
        intersected: left
            .intersected
            .iter()
            .filter(|(name, objects)| right.intersected.get(*name) == Some(objects))
            .map(|(name, objects)| (*name, objects.clone()))
            .collect(),
    };
    // an intersection of the objects a path holds joins with them as they are
    for (intersected, other) in [(left, right), (right, left)] {
        for (name, objects) in &intersected.intersected {
            if let Some(known) = other.variables.get(name)
                && !intersected.variables.contains_key(name)
                && objects.atoms().iter().all(|atom| known.atoms().contains(atom))
            {
                joined.variables.insert(*name, known.clone());
            }
        }
    }
    for name in left.bounds.keys().chain(right.bounds.keys()) {
        let bound = left.bound(name).zip(right.bound(name));
        joined.set_bound(name, bound.map(|(left, right)| left.union(right)));
    }
    Some(joined)
}

#[cfg(test)]
mod tests;
