//! The types the flow pass tracks: a union of atoms, with the few docblock details a property `@var` may add.

use std::rc::Rc;

/// One member of a union. `bool` is `true` and `false` together.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Atom {
    Null,
    True,
    False,
    Int,
    /// `int<min, max>`, None for an open end.
    IntRange(Option<i64>, Option<i64>),
    Float,
    String,
    /// `class-string`, with the class of `class-string<T>`.
    ClassString(Option<Rc<str>>),
    /// None for any key and item.
    Array(Option<Rc<Items>>),
    Iterable(Option<Rc<Items>>),
    Callable,
    /// A `resource`, which PHPStan reads only from an `is_resource()` check.
    Resource,
    Object,
    Static,
    /// A fully qualified class name without the leading backslash.
    Class(Rc<str>),
    /// An object of every class, `A&B`, names as for `Class` in the declared order.
    Intersection(Rc<[Rc<str>]>),
}

/// The key and item types of an array or an iterable, None for mixed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Items {
    pub key: Option<Type>,
    pub value: Option<Type>,
    /// A `non-empty-array` or `non-empty-list`, PHPStan's intersection with an accessory type.
    pub non_empty: bool,
}

impl Atom {
    pub const ARRAY: Atom = Atom::Array(None);
    pub const ITERABLE: Atom = Atom::Iterable(None);

    pub fn class(name: &str) -> Atom {
        Atom::Class(Rc::from(name.trim_start_matches('\\')))
    }

    pub fn is_array(&self) -> bool {
        matches!(self, Atom::Array(_))
    }

    /// The atom without its docblock details: `int<1, 10>` is an int, `class-string` a string.
    pub fn base(&self) -> Atom {
        match self {
            Atom::IntRange(..) => Atom::Int,
            Atom::ClassString(_) => Atom::String,
            Atom::Array(_) => Atom::ARRAY,
            Atom::Iterable(_) => Atom::ITERABLE,
            atom => atom.clone(),
        }
    }

    /// Whether every value of this atom is one of other, by the details both carry.
    pub fn is_subtype_of(&self, other: &Atom) -> bool {
        match (self, other) {
            (Atom::IntRange(..), Atom::Int) | (Atom::ClassString(_), Atom::String | Atom::ClassString(None)) => true,
            (Atom::IntRange(low, high), Atom::IntRange(other_low, other_high)) => {
                other_low.is_none_or(|bound| low.is_some_and(|low| low >= bound))
                    && other_high.is_none_or(|bound| high.is_some_and(|high| high <= bound))
            }
            (Atom::Array(items), Atom::Array(other)) | (Atom::Iterable(items), Atom::Iterable(other)) => {
                Items::is_subtype(items.as_deref(), other.as_deref())
            }
            (Atom::Array(items), Atom::Iterable(other)) => Items::is_subtype(items.as_deref(), other.as_deref()),
            _ => self == other,
        }
    }

    pub fn is_object(&self) -> bool {
        matches!(
            self,
            Atom::Object | Atom::Static | Atom::Class(_) | Atom::Intersection(_)
        )
    }
}

/// The one native type every value of a type has, Unknown for a union of several or none proven.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Unknown,
    Bool,
    Int,
    Float,
    Array,
    String,
    Object,
}

impl Kind {
    /// Whether the kind is int or float.
    pub fn is_number(self) -> bool {
        self == Kind::Int || self == Kind::Float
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

impl Eq for Type {}

impl Items {
    /// Whether the items fit the other ones, None for any.
    fn is_subtype(items: Option<&Items>, other: Option<&Items>) -> bool {
        let Some(other) = other else {
            return true;
        };
        let fits = |known: &Option<Type>, other: &Option<Type>| match (known, other) {
            (_, None) => true,
            (None, Some(_)) => false,
            (Some(known), Some(other)) => known.is_subtype_of(other),
        };
        items.is_some_and(|items| {
            (items.non_empty || !other.non_empty) && fits(&items.key, &other.key) && fits(&items.value, &other.value)
        })
    }

    /// The items of both, any where either takes any.
    fn union(left: Option<&Items>, right: Option<&Items>) -> Option<Rc<Items>> {
        let (left, right) = left.zip(right)?;
        if left == right {
            return Some(Rc::new(left.clone()));
        }
        let join = |left: &Option<Type>, right: &Option<Type>| Some(left.as_ref()?.union(right.as_ref()?));
        Some(Rc::new(Items {
            key: join(&left.key, &right.key),
            value: join(&left.value, &right.value),
            non_empty: left.non_empty && right.non_empty,
        }))
    }

    /// `<V>`, or `<K, V>` with a key.
    fn generic(&self) -> String {
        let print = |known: &Option<Type>| {
            known
                .as_ref()
                .map_or("mixed".to_string(), |known| known.members().join("|"))
        };
        match &self.key {
            None => format!("<{}>", print(&self.value)),
            key => format!("<{}, {}>", print(key), print(&self.value)),
        }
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
        // any int holds the ranges of one
        if unique.contains(&Atom::Int) {
            unique.retain(|atom| !matches!(atom, Atom::IntRange(..)));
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

    /// Reads a declared type with fully qualified class names; None for `mixed` and other types the pass does not
    /// track.
    pub fn parse(source: &str) -> Option<Type> {
        Type::parse_doc(source, &|name| name.to_string())
    }

    /// Reads a docblock type, class names resolved by resolve: generic arrays and iterables, array shapes,
    /// `class-string` and int ranges besides the native types. None for `mixed` and any type the pass does not track.
    pub fn parse_doc(source: &str, resolve: &dyn Fn(&str) -> String) -> Option<Type> {
        let mut parser = Parser { rest: source, resolve };
        let parsed = parser.union()??;
        parser.rest.trim().is_empty().then_some(parsed)
    }

    pub fn atoms(&self) -> &[Atom] {
        &self.0
    }

    pub fn is_never(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether the type is known and only bool: `true`, `false` or both.
    pub fn is_bool(&self) -> bool {
        !self.is_never() && self.0.iter().all(|atom| matches!(atom, Atom::True | Atom::False))
    }

    /// Whether the type is known and only int, an `int<min, max>` included.
    pub fn is_int(&self) -> bool {
        !self.is_never() && self.0.iter().all(|atom| atom.base() == Atom::Int)
    }

    /// Whether the type is known and only string, a `class-string` included.
    pub fn is_string(&self) -> bool {
        !self.is_never() && self.0.iter().all(|atom| atom.base() == Atom::String)
    }

    /// The native type every value has, docblock details aside.
    pub fn kind(&self) -> Kind {
        if self.is_bool() {
            Kind::Bool
        } else if self.is_int() {
            Kind::Int
        } else if self.is_string() {
            Kind::String
        } else if self.is(&Atom::Float) {
            Kind::Float
        } else if self.is(&Atom::ARRAY) {
            Kind::Array
        } else if self.is_object() {
            Kind::Object
        } else {
            Kind::Unknown
        }
    }

    /// Whether the type is known and only objects.
    pub fn is_object(&self) -> bool {
        !self.is_never() && self.0.iter().all(Atom::is_object)
    }

    /// Whether the type is the atom alone, docblock details aside: a typed array is an array.
    pub fn is(&self, atom: &Atom) -> bool {
        matches!(self.0.as_slice(), [only] if only.base() == *atom || only == atom)
    }

    /// Whether every member is one of other's, by the details both carry.
    pub fn is_subtype_of(&self, other: &Type) -> bool {
        self.0
            .iter()
            .all(|atom| other.0.iter().any(|known| atom.is_subtype_of(known)))
    }

    /// The members of both, in the order PHPStan keeps: this type first, an array both have last, as one array of the
    /// items of both.
    pub fn union(&self, other: &Type) -> Type {
        let mut union: Type = self.0.iter().chain(&other.0).cloned().collect();
        let array = |known: &Type| {
            known.0.iter().find_map(|atom| match atom {
                Atom::Array(items) => Some(items.clone()),
                _ => None,
            })
        };
        if self != other
            && let Some((left, right)) = array(self).zip(array(other))
        {
            union.0.retain(|atom| !atom.is_array());
            union
                .0
                .push(Atom::Array(Items::union(left.as_deref(), right.as_deref())));
        }
        union
    }

    /// Orders the members by where they first appear in the other types.
    pub fn order_by<'o>(&mut self, others: impl Iterator<Item = &'o Type>) {
        let order: Type = others.flat_map(|other| other.0.iter().cloned()).collect();
        let position = |atom: &Atom| order.0.iter().position(|known| known == atom).unwrap_or(usize::MAX);
        self.0.sort_by_key(position);
    }

    /// The type with each class `replace` names swapped for the type it gives, items included; None where it gives
    /// none.
    pub fn replace_classes(&self, replace: &dyn Fn(&str) -> Option<Option<Type>>) -> Option<Type> {
        let mut replaced = Type::never();
        for atom in &self.0 {
            let swap = |known: &Option<Type>| match known {
                Some(known) => known.replace_classes(replace).map(Some),
                None => Some(None),
            };
            let next: Type = match atom {
                Atom::Class(name) => match replace(name) {
                    Some(swapped) => swapped?,
                    None => atom.clone().into(),
                },
                Atom::ClassString(Some(name)) if replace(name).is_some() => Atom::ClassString(None).into(),
                Atom::Array(Some(items)) => Atom::Array(Some(Rc::new(Items {
                    key: swap(&items.key)?,
                    value: swap(&items.value)?,
                    non_empty: items.non_empty,
                })))
                .into(),
                Atom::Iterable(Some(items)) => Atom::Iterable(Some(Rc::new(Items {
                    key: swap(&items.key)?,
                    value: swap(&items.value)?,
                    non_empty: false,
                })))
                .into(),
                atom => atom.clone().into(),
            };
            replaced = replaced.union(&next);
        }
        Some(replaced)
    }

    pub fn keep(&self, keep: impl Fn(&Atom) -> bool) -> Type {
        Type(self.0.iter().filter(|atom| keep(atom)).cloned().collect())
    }

    /// The type without docblock details.
    pub fn base(&self) -> Type {
        self.0.iter().map(Atom::base).collect()
    }

    /// Whether an array or an iterable of the union tells its items.
    pub fn has_items(&self) -> bool {
        self.0
            .iter()
            .any(|atom| matches!(atom, Atom::Array(Some(_)) | Atom::Iterable(Some(_))))
    }

    pub fn without_null(&self) -> Type {
        self.keep(|atom| *atom != Atom::Null)
    }

    /// What is left once a condition proves the value truthy. An int is any but zero, two ranges as in PHPStan.
    pub fn truthy(&self) -> Type {
        let mut truthy = Vec::new();
        for atom in &self.0 {
            match atom {
                Atom::Null | Atom::False => {}
                Atom::Int => truthy.extend([Atom::IntRange(None, Some(-1)), Atom::IntRange(Some(1), None)]),
                atom => truthy.push(atom.clone()),
            }
        }
        Type(truthy).non_empty()
    }

    /// The type with each array of known items proven to hold one at least.
    pub fn non_empty(&self) -> Type {
        let atoms = self.0.iter().map(|atom| match atom {
            Atom::Array(Some(items)) if !items.non_empty => Atom::Array(Some(Rc::new(Items {
                non_empty: true,
                ..(**items).clone()
            }))),
            atom => atom.clone(),
        });
        Type(atoms.collect())
    }

    /// The type without the proof that its arrays hold an item.
    pub fn maybe_empty(&self) -> Type {
        let atoms = self.0.iter().map(|atom| match atom {
            Atom::Array(Some(items)) if items.non_empty => Atom::Array(Some(Rc::new(Items {
                non_empty: false,
                ..(**items).clone()
            }))),
            atom => atom.clone(),
        });
        Type(atoms.collect())
    }

    /// The type as Rector's `getType` reads it: a non-empty array alone is an array of mixed.
    pub fn corrected(&self) -> Option<Type> {
        matches!(self.0.as_slice(), [Atom::Array(Some(items))] if items.non_empty).then(|| Atom::ARRAY.into())
    }

    /// What is left once `=== $value` fails: an int is split into the ranges around the value, as in PHPStan.
    pub fn without_int(&self, value: i64) -> Type {
        let mut left = Vec::new();
        for atom in &self.0 {
            let (low, high) = match atom {
                Atom::Int => (None, None),
                Atom::IntRange(low, high) => (*low, *high),
                atom => {
                    left.push(atom.clone());
                    continue;
                }
            };
            if low.is_some_and(|low| low > value) || high.is_some_and(|high| high < value) {
                left.push(atom.clone());
                continue;
            }
            if let Some(below) = value.checked_sub(1).filter(|below| low.is_none_or(|low| low <= *below)) {
                left.push(Atom::IntRange(low, Some(below)));
            }
            if let Some(above) = value
                .checked_add(1)
                .filter(|above| high.is_none_or(|high| high >= *above))
            {
                left.push(Atom::IntRange(Some(above), high));
            }
        }
        Type(left)
    }

    /// Whether the type is only ints, every one of them other than the value.
    pub fn excludes_int(&self, value: i64) -> bool {
        !self.is_never()
            && self.0.iter().all(|atom| match atom {
                Atom::IntRange(low, high) => {
                    low.is_some_and(|low| low > value) || high.is_some_and(|high| high < value)
                }
                _ => false,
            })
    }

    /// Whether the type is an int a condition proved truthy, no longer one int type to PHPStan.
    pub fn is_truthy_int(&self) -> bool {
        self.0 == [Atom::IntRange(None, Some(-1)), Atom::IntRange(Some(1), None)]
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
                Atom::Array(None) => "array",
                Atom::Iterable(None) => "iterable",
                Atom::Resource => "resource",
                Atom::IntRange(low, high) => {
                    let bound =
                        |bound: &Option<i64>, open: &str| bound.map_or(open.to_string(), |bound| bound.to_string());
                    members.push(format!("int<{}, {}>", bound(low, "min"), bound(high, "max")));
                    continue;
                }
                Atom::ClassString(class) => {
                    members.push(
                        class
                            .as_ref()
                            .map_or("class-string".to_string(), |class| format!("class-string<\\{class}>")),
                    );
                    continue;
                }
                Atom::Array(Some(items)) => {
                    let name = if items.non_empty { "non-empty-array" } else { "array" };
                    members.push(format!("{name}{}", items.generic()));
                    continue;
                }
                Atom::Iterable(Some(items)) => {
                    members.push(format!("iterable{}", items.generic()));
                    continue;
                }
                Atom::Callable => "callable",
                Atom::Object => "object",
                Atom::Static => "static",
                Atom::Class(name) => {
                    members.push(format!("\\{name}"));
                    continue;
                }
                Atom::Intersection(names) => {
                    let names: Vec<String> = names.iter().map(|name| format!("\\{name}")).collect();
                    members.push(names.join("&"));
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

/// Reads a type left to right; each step gives None for a type it cannot read, Some(None) for mixed.
struct Parser<'s, 'r> {
    rest: &'s str,
    resolve: &'r dyn Fn(&str) -> String,
}

impl<'s> Parser<'s, '_> {
    fn eat(&mut self, token: &str) -> bool {
        self.rest = self.rest.trim_start();
        match self.rest.strip_prefix(token) {
            Some(rest) => {
                self.rest = rest;
                true
            }
            None => false,
        }
    }

    /// A name, keyword or number.
    fn word(&mut self) -> &'s str {
        self.rest = self.rest.trim_start();
        let end = self
            .rest
            .find(|character: char| {
                !(character.is_alphanumeric() || "_\\-".contains(character) || !character.is_ascii())
            })
            .unwrap_or(self.rest.len());
        let (word, rest) = self.rest.split_at(end);
        self.rest = rest;
        word
    }

    /// Members joined by `|`; mixed when one is.
    fn union(&mut self) -> Option<Option<Type>> {
        let mut union: Option<Type> = None;
        let mut is_mixed = false;
        loop {
            let member = if self.eat("(") {
                let first = self.member()?;
                let intersection = self.intersection(first)?;
                if !self.eat(")") {
                    return None;
                }
                Some(intersection)
            } else {
                match self.member()? {
                    first if self.rest.trim_start().starts_with('&') => Some(self.intersection(first)?),
                    member => member,
                }
            };
            match member {
                Some(member) => {
                    union = Some(match union {
                        Some(known) => known.union(&member),
                        None => member,
                    });
                }
                None => is_mixed = true,
            }
            if !self.eat("|") {
                break;
            }
        }
        if self.rest.trim_start().starts_with(['&', '[', '(']) {
            return None;
        }
        Some(union.filter(|_| !is_mixed))
    }

    /// Classes joined by `&` after the first one; None for any other member.
    fn intersection(&mut self, first: Option<Type>) -> Option<Type> {
        let class = |member: Option<Type>| match member.as_ref().map(Type::atoms) {
            Some([Atom::Class(name)]) => Some(name.clone()),
            _ => None,
        };
        let mut names = vec![class(first)?];
        while self.eat("&") {
            let next = class(self.member()?)?;
            if !names.contains(&next) {
                names.push(next);
            }
        }
        if names.len() < 2 {
            return None;
        }
        Some(Atom::Intersection(names.into()).into())
    }

    fn member(&mut self) -> Option<Option<Type>> {
        if self.eat("?") {
            let member = self.member()??;
            return Some(Some(member.union(&Atom::Null.into())));
        }
        let word = self.word();
        let lowered = word.to_ascii_lowercase();
        let atom = match lowered.as_str() {
            "mixed" => return Some(None),
            "null" => Atom::Null,
            "true" => Atom::True,
            "false" => Atom::False,
            "bool" | "boolean" => return Some(Some(Type::bool())),
            "array-key" => return Some(Some(Type::from(Atom::Int).union(&Atom::String.into()))),
            "int" | "integer" if self.eat("<") => self.int_range()?,
            "int" | "integer" => Atom::Int,
            "float" | "double" => Atom::Float,
            "string" => Atom::String,
            "class-string" if self.eat("<") => {
                let class = self.word();
                if !self.eat(">") || !is_class_name(class) {
                    return None;
                }
                Atom::ClassString(Some(Rc::from((self.resolve)(class).trim_start_matches('\\'))))
            }
            "class-string" => Atom::ClassString(None),
            "array" | "non-empty-array" if self.eat("<") => Atom::Array(Some(Rc::new(Items {
                non_empty: lowered == "non-empty-array",
                ..self.items()?
            }))),
            "array" if self.eat("{") => Atom::Array(Some(Rc::new(self.shape()?))),
            "array" | "non-empty-array" => Atom::ARRAY,
            "list" | "non-empty-list" if self.eat("<") => {
                let items = self.items()?;
                if items.key.is_some() {
                    return None;
                }
                Atom::Array(Some(Rc::new(Items {
                    key: Some(Atom::Int.into()),
                    value: items.value,
                    non_empty: lowered == "non-empty-list",
                })))
            }
            "list" | "non-empty-list" => Atom::Array(Some(Rc::new(Items {
                key: Some(Atom::Int.into()),
                value: None,
                non_empty: false,
            }))),
            "iterable" if self.eat("<") => Atom::Iterable(Some(Rc::new(self.items()?))),
            "iterable" => Atom::ITERABLE,
            "callable" => Atom::Callable,
            "object" => Atom::Object,
            "static" => Atom::Static,
            "void" | "never" | "self" | "parent" | "resource" => return None,
            _ if is_class_name(word) && !self.rest.trim_start().starts_with(['<', '{', ':', '(']) => {
                Atom::class(&(self.resolve)(word))
            }
            _ => return None,
        };
        let mut member: Type = atom.into();
        // `T[]`, `T[][]`: an array of T
        while self.eat("[]") {
            member = Atom::Array(Some(Rc::new(Items {
                key: None,
                value: Some(member),
                non_empty: false,
            })))
            .into();
        }
        Some(Some(member))
    }

    /// `int<min, max>` after the `<`.
    fn int_range(&mut self) -> Option<Atom> {
        let low = self.bound("min")?;
        let high = if self.eat(",") { self.bound("max")? } else { return None };
        if !self.eat(">") {
            return None;
        }
        Some(match (low, high) {
            (None, None) => Atom::Int,
            (low, high) => Atom::IntRange(low, high),
        })
    }

    /// An int, None for the open end.
    fn bound(&mut self, open: &str) -> Option<Option<i64>> {
        let negative = self.eat("-");
        let word = self.word();
        if word == open && !negative {
            return Some(None);
        }
        let value: i64 = word.parse().ok()?;
        Some(Some(if negative { -value } else { value }))
    }

    /// `<V>` or `<K, V>` after the `<`.
    fn items(&mut self) -> Option<Items> {
        let first = self.union()?;
        let items = if self.eat(",") {
            Items {
                key: first,
                value: self.union()?,
                non_empty: false,
            }
        } else {
            Items {
                key: None,
                value: first,
                non_empty: false,
            }
        };
        self.eat(">").then_some(items)
    }

    /// `{0: A, name?: B, C}` after the `{`, read as the union of its keys and of its values.
    fn shape(&mut self) -> Option<Items> {
        let mut key: Option<Type> = None;
        let mut value: Option<Option<Type>> = None;
        loop {
            let before = self.rest;
            let word = self.word();
            let is_key = !word.is_empty() && (self.eat("?:") || self.eat(":"));
            let entry_key: Type = if is_key {
                match word.parse::<i64>() {
                    Ok(_) => Atom::Int.into(),
                    Err(_) if is_class_name(word) => Atom::String.into(),
                    Err(_) => return None,
                }
            } else {
                self.rest = before;
                Atom::Int.into()
            };
            let entry = self.union()?;
            key = Some(match key {
                Some(known) => known.union(&entry_key),
                None => entry_key,
            });
            value = Some(match (value, entry) {
                (None, entry) => entry,
                (Some(Some(known)), Some(entry)) => Some(known.union(&entry)),
                _ => None,
            });
            if !self.eat(",") {
                break;
            }
            if self.rest.trim_start().starts_with('}') {
                break;
            }
        }
        self.eat("}").then_some(Items {
            key,
            value: value?,
            non_empty: false,
        })
    }
}

/// A class name as written: segments of letters, digits and `_`, joined by `\`.
fn is_class_name(name: &str) -> bool {
    let name = name.strip_prefix('\\').unwrap_or(name);
    !name.is_empty()
        && name.split('\\').all(|segment| {
            segment
                .chars()
                .next()
                .is_some_and(|first| first.is_alphabetic() || first == '_' || !first.is_ascii())
                && segment
                    .chars()
                    .all(|character| character.is_alphanumeric() || character == '_' || !character.is_ascii())
        })
}
