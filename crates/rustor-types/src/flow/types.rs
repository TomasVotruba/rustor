//! The native types the flow pass tracks: a union of atoms, without docblock details.

use std::rc::Rc;

/// One member of a union. `bool` is `true` and `false` together.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Atom {
    Null,
    True,
    False,
    Int,
    Float,
    String,
    Array,
    Iterable,
    Callable,
    Object,
    Static,
    /// A fully qualified class name without the leading backslash.
    Class(Rc<str>),
}

impl Atom {
    pub fn class(name: &str) -> Atom {
        Atom::Class(Rc::from(name.trim_start_matches('\\')))
    }

    pub fn is_object(&self) -> bool {
        matches!(self, Atom::Object | Atom::Static | Atom::Class(_))
    }
}

/// A union in order of appearance; empty for an expression that never completes.
#[derive(Clone, Debug, Default)]
pub struct Type(Vec<Atom>);

impl PartialEq for Type {
    fn eq(&self, other: &Self) -> bool {
        self.0.len() == other.0.len() && self.0.iter().all(|atom| other.0.contains(atom))
    }
}

impl From<Atom> for Type {
    fn from(atom: Atom) -> Self {
        Type(vec![atom])
    }
}

impl FromIterator<Atom> for Type {
    fn from_iter<I: IntoIterator<Item = Atom>>(atoms: I) -> Self {
        let mut unique = Vec::new();
        for atom in atoms {
            if !unique.contains(&atom) {
                unique.push(atom);
            }
        }
        Type(unique)
    }
}

impl Type {
    pub fn never() -> Type {
        Type::default()
    }

    pub fn bool() -> Type {
        Type(vec![Atom::True, Atom::False])
    }

    /// Reads a declared type with fully qualified class names; None for `mixed`, an intersection and other types
    /// the pass does not track.
    pub fn parse(source: &str) -> Option<Type> {
        let (nullable, source) = match source.strip_prefix('?') {
            Some(rest) => (true, rest),
            None => (false, source),
        };
        let mut atoms = Vec::new();
        for member in source.split('|') {
            let atom = match member.trim().to_ascii_lowercase().as_str() {
                "null" => Atom::Null,
                "true" => Atom::True,
                "false" => Atom::False,
                "bool" => {
                    atoms.push(Atom::True);
                    Atom::False
                }
                "int" => Atom::Int,
                "float" => Atom::Float,
                "string" => Atom::String,
                "array" => Atom::Array,
                "iterable" => Atom::Iterable,
                "callable" => Atom::Callable,
                "object" => Atom::Object,
                "static" => Atom::Static,
                "" | "mixed" | "void" | "never" | "self" | "parent" | "resource" => return None,
                _ if member.contains(['&', '(', '<', '[', '{']) => return None,
                _ => Atom::class(member.trim()),
            };
            atoms.push(atom);
        }
        if nullable {
            atoms.push(Atom::Null);
        }
        Some(atoms.into_iter().collect())
    }

    pub fn atoms(&self) -> &[Atom] {
        &self.0
    }

    pub fn is_never(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether every member is the atom.
    pub fn is(&self, atom: &Atom) -> bool {
        self.0.as_slice() == std::slice::from_ref(atom)
    }

    /// The members of both, in the order PHPStan keeps: this type first, an array both have last.
    pub fn union(&self, other: &Type) -> Type {
        let mut union: Type = self.0.iter().chain(&other.0).cloned().collect();
        if self != other && self.0.contains(&Atom::Array) && other.0.contains(&Atom::Array) {
            union.0.retain(|atom| *atom != Atom::Array);
            union.0.push(Atom::Array);
        }
        union
    }

    /// Orders the members by where they first appear in the other types.
    pub fn order_by<'o>(&mut self, others: impl Iterator<Item = &'o Type>) {
        let order: Type = others.flat_map(|other| other.0.iter().cloned()).collect();
        let position = |atom: &Atom| order.0.iter().position(|known| known == atom).unwrap_or(usize::MAX);
        self.0.sort_by_key(position);
    }

    pub fn keep(&self, keep: impl Fn(&Atom) -> bool) -> Type {
        Type(self.0.iter().filter(|atom| keep(atom)).cloned().collect())
    }

    pub fn without_null(&self) -> Type {
        self.keep(|atom| *atom != Atom::Null)
    }

    /// What is left once a condition proves the value truthy.
    pub fn truthy(&self) -> Type {
        self.keep(|atom| !matches!(atom, Atom::Null | Atom::False))
    }

    /// What is left once a condition proves the value falsy.
    pub fn falsy(&self) -> Type {
        self.keep(|atom| !atom.is_object() && !matches!(atom, Atom::True | Atom::Callable))
    }

    /// The members as Rector writes them, classes with a leading backslash, `true` and `false` joined to `bool`.
    pub fn members(&self) -> Vec<String> {
        let is_bool = self.0.contains(&Atom::True) && self.0.contains(&Atom::False);
        let mut members: Vec<String> = Vec::new();
        for atom in &self.0 {
            let member = match atom {
                Atom::True | Atom::False if is_bool => "bool",
                Atom::Null => "null",
                Atom::True => "true",
                Atom::False => "false",
                Atom::Int => "int",
                Atom::Float => "float",
                Atom::String => "string",
                Atom::Array => "array",
                Atom::Iterable => "iterable",
                Atom::Callable => "callable",
                Atom::Object => "object",
                Atom::Static => "static",
                Atom::Class(name) => {
                    members.push(format!("\\{name}"));
                    continue;
                }
            };
            if !members.iter().any(|known| known == member) {
                members.push(member.to_string());
            }
        }
        members
    }
}
