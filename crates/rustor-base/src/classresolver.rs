//! Project-wide class hierarchy - parents, interfaces, traits, members and
//! instantiations - keyed by fully qualified name, as a snapshot that does not
//! hold on to the AST. Port of `classresolver.Registry` of php-parser-in-go.
//!
//! A name declared more than once is marked ambiguous and lookups against it
//! fail, so callers stay on the safe side. Class names match case-insensitively,
//! as in PHP, while names returned keep their declared spelling.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, OnceLock};

use elsa::sync::FrozenMap;
use php_parser::ast::{Node, StmtClass, StmtClassMethod, StmtInterface, StmtTrait};
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use crate::classsignature::vendor::{Autoload, with_file};
use crate::classsignature::{self, Collector, Method};
use crate::rule::internal::docblock::{doc_comment, method_leading_token, parse};
use crate::rule::internal::docclass::ClassHierarchy;
use crate::rule::internal::methodreturn::{always_returns, collect_returns, is_written, type_text};
use crate::rule::internal::methodvoid::takes_void;
use crate::rule::internal::nodeutil::{has_modifier, identifier_name, text};
use crate::rule::internal::nodewalk::inspect;
use crate::rule::internal::propertywrite;

/// A method a descendant class declares, as [`Registry::descendant_overrides`]
/// reports it.
#[derive(Debug, Clone, Default)]
pub struct Override {
    /// The declaring class.
    pub class_fqn: String,
    pub method: Method,
    /// Whether the body returns a value or yields in its own scope.
    pub returns_value: bool,
    /// Whether the void rules type it, visibility aside, see [`takes_void`].
    pub takes_void: bool,
    /// The native return type with class names fully qualified, or the one every return gives it plainly: a
    /// string, an array, an int, a float or a class created with `new`.
    pub return_type: Option<String>,
}

#[derive(Debug, Default)]
struct ClassData {
    /// Fully qualified name as declared, without a leading separator.
    name: String,
    /// Fully qualified parent name, empty when none.
    parent: String,
    /// Fully qualified names implemented, or extended by an interface.
    interfaces: Vec<String>,
    is_interface: bool,
    /// Method name -> declared parameter names (with $), variadic methods left out.
    methods: HashMap<String, Vec<String>>,
    /// Method name -> declaration, variadic methods included.
    overrides: HashMap<String, Override>,
    /// Methods whose body reads its arguments via func_get_args() and friends.
    reads_arguments: HashSet<String>,
    /// Method name -> "public"/"protected"/"private".
    visibility: HashMap<String, &'static str>,
    /// Lowercased method name -> `@return` type as written, interfaces included.
    doc_returns: HashMap<String, String>,
    /// Fully qualified names of the traits used here.
    traits: Vec<String>,
    /// Lowercased names of the abstract methods a trait declares with a native return type.
    typed_abstract_methods: HashSet<String>,
    is_trait: bool,
    /// Lowercased names of the methods a trait declares.
    trait_methods: HashSet<String>,
    /// Property names declared here (without $), promotion included.
    properties: HashSet<String>,
    /// Property names a trait writes (without $).
    written_properties: HashSet<String>,
    /// Property name -> "public"/"protected"/"private".
    property_visibility: HashMap<String, &'static str>,
    /// Property name -> native type with class names fully qualified, see [`classsignature::Type::source`];
    /// untyped properties left out.
    property_types: HashMap<String, String>,
    /// Set when the name was declared more than once.
    ambiguous: bool,
}

/// Class hierarchy and signatures of every collected file, plus the names
/// instantiated with `new`. Collect each file, then share it read-only.
#[derive(Debug, Default)]
pub struct Registry {
    /// Keyed by lowercased name.
    classes: HashMap<String, ClassData>,
    /// Lowercased names.
    instantiated: HashSet<String>,
    /// Lowercased names.
    anonymous_parents: HashSet<String>,
    /// Anonymous classes, by the lowercased name they extend.
    anonymous_children: HashMap<String, Vec<ClassData>>,
    extended_names: OnceLock<HashSet<String>>,
    children_by_parent: OnceLock<HashMap<String, Vec<String>>>,
    users_by_trait: OnceLock<HashMap<String, Vec<String>>>,
    /// Reads the vendor classes the registry does not collect.
    signatures: Option<Arc<Collector>>,
    vendor: Option<Vendor>,
}

/// The classes Composer autoloads, read when a lookup first asks for one.
#[derive(Debug)]
struct Vendor {
    autoload: Autoload,
    /// Lowercased name -> its declaration, none when no autoloaded file declares it
    classes: FrozenMap<String, Box<Option<ClassData>>>,
}

impl Vendor {
    fn class(&self, fqn: &str) -> Option<&ClassData> {
        let key = key(fqn);
        if let Some(known) = self.classes.get(&key) {
            return known.as_ref();
        }
        let data = self.autoload.file(&key).and_then(|file| {
            let mut registry = Registry::new();
            with_file(&file, |root| registry.collect(root))?;
            registry.classes.remove(&key).filter(|data| !data.ambiguous)
        });
        self.classes.insert(key, Box::new(data)).as_ref()
    }
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Lets [`Registry::ancestor_doc_returns`] read the ancestors the project does not declare from the files
    /// Composer autoloads, on demand.
    pub fn autoload_vendor(&mut self, project_root: &Path) {
        self.vendor = Autoload::read(project_root).map(|autoload| Vendor {
            autoload,
            classes: FrozenMap::new(),
        });
    }

    /// Sets where [`Registry::vendor_declares_method`] looks classes up.
    pub fn set_signatures(&mut self, signatures: Arc<Collector>) {
        self.signatures = Some(signatures);
    }

    /// Whether a class outside the registry declares or inherits the method. None when it cannot be read whole.
    pub fn vendor_declares_method(&self, class_fqn: &str, method_name: &str) -> Option<bool> {
        self.signatures
            .as_ref()?
            .declares_or_inherits_method(class_fqn, method_name)
    }

    /// See [`Collector::interfaces_may_type_method`]; true without the signatures of the project.
    pub fn interfaces_may_type_method(&self, interface_fqns: &[&str], method_name: &str) -> bool {
        self.signatures
            .as_ref()
            .is_none_or(|signatures| signatures.interfaces_may_type_method(interface_fqns, method_name))
    }

    /// Whether the name is a trait, read from vendor too. None when no declaration of it is found.
    pub fn is_trait(&self, fqn: &str) -> Option<bool> {
        self.unambiguous(fqn)
            .or_else(|| self.vendor.as_ref()?.class(fqn))
            .map(|data| data.is_trait)
            .or_else(|| {
                let is_class = crate::rule::internal::nativeclass::exists(fqn.trim_start_matches('\\'))
                    || self
                        .signatures
                        .as_ref()
                        .is_some_and(|signatures| signatures.declares(fqn));
                is_class.then_some(false)
            })
    }

    /// Records every class, interface and trait declared under root, and every
    /// name instantiated with `new`. The names must be resolved already.
    /// Variadic methods get no parameter names, so calls to them never match.
    pub fn collect(&mut self, root: &Node<'_>) {
        self.collect_nodes(root, false);
    }

    /// Records only the trait declarations under root, leaving its classes and
    /// interfaces out - for traits of files that are never rewritten, such as
    /// vendor ones.
    pub fn collect_traits(&mut self, root: &Node<'_>) {
        self.collect_nodes(root, true);
    }

    /// Folds in a registry collected from other files, as if they were
    /// collected here. Lets each thread collect its own files first.
    pub fn merge(&mut self, other: Registry) {
        self.invalidate();
        for (fqn, data) in other.classes {
            match self.classes.get_mut(&fqn) {
                Some(existing) => existing.ambiguous = true,
                None => {
                    self.classes.insert(fqn, data);
                }
            }
        }
        self.instantiated.extend(other.instantiated);
        self.anonymous_parents.extend(other.anonymous_parents);
        for (parent, children) in other.anonymous_children {
            self.anonymous_children.entry(parent).or_default().extend(children);
        }
    }

    fn collect_nodes(&mut self, root: &Node<'_>, traits_only: bool) {
        inspect(root, &mut |node| {
            match node {
                Node::StmtClass(class) if !traits_only => self.collect_class(node, class),
                Node::StmtInterface(interface) if !traits_only => self.collect_interface(interface),
                Node::StmtTrait(declaration) => self.collect_trait(node, declaration),
                Node::ExprNew(new) => {
                    if let Some(instantiated) = new.class.as_ref().and_then(resolved_name) {
                        self.instantiated.insert(key(instantiated));
                    }
                }
                _ => {}
            }
            true
        });
    }

    fn collect_class(&mut self, class_node: &Node<'_>, node: &StmtClass<'_>) {
        let parent = node
            .extends
            .as_ref()
            .and_then(resolved_name)
            .unwrap_or_default()
            .to_string();

        let Some(class_fqn) = attributes_resolved_name(&node.attributes) else {
            // an anonymous class has no name to key it by, it is kept under what it extends
            if !parent.is_empty() {
                self.invalidate();
                self.anonymous_parents.insert(key(&parent));
                let data = class_data(ANONYMOUS_CLASS, parent.clone(), node);
                self.anonymous_children.entry(key(&parent)).or_default().push(data);
            }
            return;
        };

        if has_self_instantiation(class_node) {
            self.instantiated.insert(key(class_fqn));
        }

        let data = class_data(class_fqn, parent, node);
        self.add(class_fqn, data);
    }

    /// An interface declares no method bodies, so only the hierarchy is kept.
    fn collect_interface(&mut self, node: &StmtInterface<'_>) {
        let Some(interface_fqn) = attributes_resolved_name(&node.attributes) else {
            return;
        };
        let data = ClassData {
            is_interface: true,
            interfaces: resolved_list(node.extends.as_deref()),
            doc_returns: doc_returns(node.stmts.as_deref().unwrap_or_default()),
            ..ClassData::default()
        };
        self.add(interface_fqn, data);
    }

    /// A trait keeps its property names, the ones it writes and the traits it uses in turn.
    fn collect_trait(&mut self, trait_node: &Node<'_>, node: &StmtTrait<'_>) {
        let Some(trait_fqn) = attributes_resolved_name(&node.attributes) else {
            return;
        };
        let stmts = node.stmts.as_deref().unwrap_or_default();
        let data = ClassData {
            is_trait: true,
            trait_methods: stmts
                .iter()
                .filter_map(|stmt| match stmt {
                    Node::StmtClassMethod(method) => identifier_name(method.name.as_ref()).map(str::to_lowercase),
                    _ => None,
                })
                .collect(),
            traits: trait_fqns(stmts),
            doc_returns: doc_returns(stmts),
            properties: declared_properties(stmts).into_iter().map(|(name, _)| name).collect(),
            written_properties: propertywrite::collect(trait_node).counts.into_keys().collect(),
            typed_abstract_methods: stmts
                .iter()
                .filter_map(|stmt| match stmt {
                    Node::StmtClassMethod(method)
                        if method.return_type.is_some() && has_modifier(method, "abstract") =>
                    {
                        identifier_name(method.name.as_ref()).map(str::to_lowercase)
                    }
                    _ => None,
                })
                .collect(),
            ..ClassData::default()
        };
        self.add(trait_fqn, data);
    }

    fn add(&mut self, fqn: &str, mut data: ClassData) {
        self.invalidate();
        data.name = fqn.strip_prefix('\\').unwrap_or(fqn).to_string();
        let fqn = key(fqn);
        match self.classes.get_mut(&fqn) {
            Some(existing) => existing.ambiguous = true,
            None => {
                self.classes.insert(fqn, data);
            }
        }
    }

    fn invalidate(&mut self) {
        self.extended_names = OnceLock::new();
        self.children_by_parent = OnceLock::new();
        self.users_by_trait = OnceLock::new();
    }

    fn unambiguous(&self, fqn: &str) -> Option<&ClassData> {
        self.classes.get(&key(fqn)).filter(|data| !data.ambiguous)
    }

    /// Whether any collected class or trait uses a trait the registry does not
    /// hold. An ambiguous trait name counts as resolved.
    pub fn has_unresolved_trait_reference(&self) -> bool {
        self.classes
            .values()
            .flat_map(|data| &data.traits)
            .any(|trait_fqn| !self.classes.contains_key(&key(trait_fqn)))
    }

    /// Declared parameter count of the method, looked up from the class up the
    /// parent chain.
    pub fn lookup_method_parameter_count(&self, class_fqn: &str, method_name: &str) -> Option<usize> {
        self.lookup_method_parameter_names(class_fqn, method_name)
            .map(<[String]>::len)
    }

    /// Declared parameter names (with $) of the method, looked up from the class
    /// up the parent chain. None when a class in the chain is unknown or
    /// ambiguous, the method is not found, or it reads func_get_args().
    pub fn lookup_method_parameter_names(&self, class_fqn: &str, method_name: &str) -> Option<&[String]> {
        let mut seen = HashSet::new();
        let mut class_fqn = class_fqn;
        while !class_fqn.is_empty() && seen.insert(class_fqn) {
            let data = self.unambiguous(class_fqn)?;
            if let Some(parameter_names) = data.methods.get(method_name) {
                // a method reading func_get_args() takes more arguments than it declares
                if data.reads_arguments.contains(method_name) {
                    return None;
                }
                return Some(parameter_names);
            }
            class_fqn = &data.parent;
        }
        None
    }

    /// Whether a trait used by the class, directly or through another trait,
    /// declares the property (without $). Best effort: a trait outside the
    /// collected files is invisible.
    pub fn trait_declares_property(&self, class_fqn: &str, property_name: &str) -> bool {
        self.any_used_trait(class_fqn, &mut HashSet::new(), &|data| {
            data.properties.contains(property_name)
        })
    }

    /// Whether a trait used by the class, directly or through another trait,
    /// writes a property of the name (without $), as Rector's
    /// `PropertyManipulator::hasTraitWithSamePropertyOrWritten()` checks.
    pub fn trait_writes_property(&self, class_fqn: &str, property_name: &str) -> bool {
        self.any_used_trait(class_fqn, &mut HashSet::new(), &|data| {
            data.written_properties.contains(property_name)
        })
    }

    /// Whether a trait used by the class, directly or through another trait, declares the method, abstract or not.
    pub fn used_trait_declares_method(&self, class_fqn: &str, method_name: &str) -> bool {
        let method_name = method_name.to_lowercase();
        self.any_used_trait(class_fqn, &mut HashSet::new(), &|data| {
            data.trait_methods.contains(&method_name)
        })
    }

    /// Whether a trait used by the trait, directly or through another one, declares the method abstract with a
    /// native return type.
    pub fn used_trait_types_abstract_method(&self, trait_fqn: &str, method_name: &str) -> bool {
        let method_name = method_name.to_lowercase();
        self.any_used_trait(trait_fqn, &mut HashSet::new(), &|data| {
            data.typed_abstract_methods.contains(&method_name)
        })
    }

    /// Whether the class draws in a trait, directly or through another trait,
    /// that declares any property at all.
    pub fn uses_trait_declaring_property(&self, class_fqn: &str) -> bool {
        self.any_used_trait(class_fqn, &mut HashSet::new(), &|data| !data.properties.is_empty())
    }

    fn any_used_trait<'s>(
        &'s self,
        fqn: &str,
        seen: &mut HashSet<&'s str>,
        matches: &dyn Fn(&ClassData) -> bool,
    ) -> bool {
        let Some(data) = self.unambiguous(fqn) else {
            return false;
        };
        for trait_fqn in &data.traits {
            if !seen.insert(trait_fqn) {
                continue;
            }
            if self.unambiguous(trait_fqn).is_some_and(matches) || self.any_used_trait(trait_fqn, seen, matches) {
                return true;
            }
        }
        false
    }

    /// Whether the class draws in a trait, directly or through another trait,
    /// whose declaration was not collected. An unknown or ambiguous class is
    /// unresolved too.
    pub fn uses_unresolved_trait(&self, class_fqn: &str) -> bool {
        self.uses_unresolved_trait_seen(class_fqn, &mut HashSet::new())
    }

    fn uses_unresolved_trait_seen<'s>(&'s self, fqn: &str, seen: &mut HashSet<&'s str>) -> bool {
        let Some(data) = self.unambiguous(fqn) else {
            return true;
        };
        data.traits
            .iter()
            .any(|trait_fqn| seen.insert(trait_fqn) && self.uses_unresolved_trait_seen(trait_fqn, seen))
    }

    /// Walks up from `start_fqn` - the parent of the class in question - and
    /// reports `(found, resolvable)`: found once an ancestor declares the method
    /// protected or public, not resolvable when a class in the chain is unknown
    /// or ambiguous.
    pub fn inherits_visible_method(&self, start_fqn: &str, method_name: &str) -> (bool, bool) {
        self.inherits_visible(start_fqn, |data| data.visibility.get(method_name).copied())
    }

    /// Whether a collected ancestor of the class declares the method protected
    /// or public, so the class overrides it.
    pub fn overrides_inherited_method(&self, class_fqn: &str, method_name: &str) -> bool {
        self.unambiguous(class_fqn)
            .is_some_and(|data| self.inherits_visible_method(&data.parent, method_name).0)
    }

    /// The nearest collected ancestor's declaration of the method, walking up from `start_fqn` - the parent of the
    /// class in question. None when no collected parent declares it or a class in the chain is unknown or ambiguous.
    pub fn inherited_override(&self, start_fqn: &str, method_name: &str) -> Option<&Override> {
        let mut seen: HashSet<String> = HashSet::new();
        let mut current = start_fqn.to_string();
        while !current.is_empty() && seen.insert(key(&current)) {
            let data = self.unambiguous(&current)?;
            if let Some(method) = data.overrides.get(method_name) {
                return Some(method);
            }
            current.clone_from(&data.parent);
        }
        None
    }

    /// The native type, as [`classsignature::Type::source`] renders it, of the property (without $) the class
    /// declares or inherits from the nearest collected ancestor. None when untyped, private to an ancestor,
    /// drawn in by a trait, or a class in the chain is unknown or ambiguous.
    pub fn property_type(&self, class_fqn: &str, property_name: &str) -> Option<&str> {
        let mut seen: HashSet<String> = HashSet::new();
        let mut current = class_fqn;
        while !current.is_empty() && seen.insert(key(current)) {
            let data = self.unambiguous(current)?;
            if self.trait_declares_property(current, property_name) {
                return None;
            }
            if data.properties.contains(property_name) {
                if current != class_fqn && data.property_visibility.get(property_name) == Some(&"private") {
                    return None;
                }
                return data.property_types.get(property_name).map(String::as_str);
            }
            current = &data.parent;
        }
        None
    }

    /// [`Registry::inherits_visible_method`] for a property (without $).
    pub fn inherits_visible_property(&self, start_fqn: &str, property_name: &str) -> (bool, bool) {
        self.inherits_visible(start_fqn, |data| data.property_visibility.get(property_name).copied())
    }

    fn inherits_visible(
        &self,
        start_fqn: &str,
        visibility_of: impl Fn(&ClassData) -> Option<&'static str>,
    ) -> (bool, bool) {
        let mut seen = HashSet::new();
        let mut start_fqn = start_fqn;
        while !start_fqn.is_empty() && seen.insert(start_fqn) {
            let Some(data) = self.unambiguous(start_fqn) else {
                return (false, false);
            };
            if matches!(visibility_of(data), Some("protected" | "public")) {
                return (true, true);
            }
            start_fqn = &data.parent;
        }
        (false, true)
    }

    /// Whether the class or a collected ancestor draws the method in from a trait.
    pub fn ancestor_draws_trait_method(&self, start_fqn: &str, method_name: &str) -> bool {
        let method_key = method_name.to_lowercase();
        let mut seen = HashSet::new();
        let mut current = start_fqn;
        while !current.is_empty() && seen.insert(key(current)) {
            let Some(data) = self.unambiguous(current) else {
                return false;
            };
            if self.draws_trait_method(data, &method_key, None) {
                return true;
            }
            current = &data.parent;
        }
        false
    }

    /// Whether at least one collected class extends the class, an anonymous one
    /// included, so it is no leaf of the hierarchy.
    pub fn is_extended(&self, class_fqn: &str) -> bool {
        self.extended_class_names().contains(&key(class_fqn))
    }

    /// Lowercased names at least one collected class extends, anonymous classes
    /// included. Memoized until the next collect.
    pub fn extended_class_names(&self) -> &HashSet<String> {
        self.extended_names.get_or_init(|| {
            let mut extended: HashSet<String> = self
                .classes
                .values()
                // an interface extending interfaces says nothing about a class having a child
                .filter(|data| !data.is_interface && !data.parent.is_empty())
                .map(|data| key(&data.parent))
                .collect();
            extended.extend(self.anonymous_parents.iter().cloned());
            extended
        })
    }

    /// `(declared, resolvable)`: whether a collected class below the class
    /// declares the method with recorded parameters, so variadic overrides are
    /// missed. Not resolvable when the class or a descendant is unknown or
    /// ambiguous, or an anonymous class extends one of them.
    pub fn descendant_declares_method(&self, class_fqn: &str, method_name: &str) -> (bool, bool) {
        let mut declared = false;
        let resolvable = self.walk_descendants(class_fqn, |child| {
            declared = child.methods.contains_key(method_name);
            declared
        });
        match resolvable {
            Some(()) => (declared, true),
            None => (false, false),
        }
    }

    /// Whether an anonymous class extends the class directly.
    pub fn is_extended_anonymously(&self, class_fqn: &str) -> bool {
        self.anonymous_children.contains_key(&key(class_fqn))
    }

    /// Every collected class below the class declaring the method, or None when
    /// unresolvable under the same conditions as
    /// [`Registry::descendant_declares_method`].
    /// Also None when a descendant draws the method in from a trait, which records no declaration.
    pub fn descendant_overrides(&self, class_fqn: &str, method_name: &str) -> Option<Vec<&Override>> {
        self.descendant_overrides_besides(class_fqn, method_name, None)
    }

    /// [`Registry::descendant_overrides`], where drawing the method in from `own_trait_key` again is no override.
    fn descendant_overrides_besides(
        &self,
        class_fqn: &str,
        method_name: &str,
        own_trait_key: Option<&str>,
    ) -> Option<Vec<&Override>> {
        let mut overrides = Vec::new();
        let mut from_trait = false;
        let method_key = method_name.to_lowercase();
        self.walk_descendants(class_fqn, |child| {
            if let Some(method) = child.overrides.get(method_name) {
                overrides.push(method);
            } else if self.draws_trait_method(child, &method_key, own_trait_key) {
                from_trait = true;
            }
            from_trait
        })?;
        (!from_trait).then_some(overrides)
    }

    /// Whether a trait the class or trait uses, directly or through another trait, declares the lowercased method.
    fn draws_trait_method(&self, data: &ClassData, method_key: &str, own_trait_key: Option<&str>) -> bool {
        let mut seen = HashSet::new();
        let mut pending: Vec<&str> = data.traits.iter().map(String::as_str).collect();
        while let Some(trait_fqn) = pending.pop() {
            if !seen.insert(trait_fqn) || own_trait_key == Some(key(trait_fqn).as_str()) {
                continue;
            }
            if let Some(used) = self.unambiguous(trait_fqn) {
                if used.trait_methods.contains(method_key) {
                    return true;
                }
                pending.extend(used.traits.iter().map(String::as_str));
            }
        }
        false
    }

    /// Whether a subclass of a class using the trait, directly or through another trait, overrides the method.
    pub fn overridden_below_trait_users(&self, trait_fqn: &str, method_name: &str) -> bool {
        let trait_key = key(trait_fqn);
        self.trait_users().get(&trait_key).is_some_and(|users| {
            users.iter().any(|user| {
                self.descendant_overrides_besides(user, method_name, Some(&trait_key))
                    .is_none_or(|overrides| !overrides.is_empty())
            })
        })
    }

    /// Lowercased names of collected classes indexed by each lowercased trait they use, directly or through
    /// another trait.
    fn trait_users(&self) -> &HashMap<String, Vec<String>> {
        self.users_by_trait.get_or_init(|| {
            let mut users: HashMap<String, Vec<String>> = HashMap::new();
            for (class_key, data) in &self.classes {
                if data.is_trait || data.is_interface {
                    continue;
                }
                let mut seen = HashSet::new();
                let mut pending: Vec<&str> = data.traits.iter().map(String::as_str).collect();
                while let Some(trait_fqn) = pending.pop() {
                    let trait_key = key(trait_fqn);
                    if !seen.insert(trait_key.clone()) {
                        continue;
                    }
                    users.entry(trait_key).or_default().push(class_key.clone());
                    if let Some(used) = self.unambiguous(trait_fqn) {
                        pending.extend(used.traits.iter().map(String::as_str));
                    }
                }
            }
            users
        })
    }

    /// Visits every descendant of the class until visit returns true. None when
    /// the hierarchy below is not provable.
    fn walk_descendants<'s>(&'s self, class_fqn: &str, mut visit: impl FnMut(&'s ClassData) -> bool) -> Option<()> {
        self.unambiguous(class_fqn)?;
        let children = self.child_names();

        let class_fqn = key(class_fqn);
        let mut seen: HashSet<&str> = HashSet::from([class_fqn.as_str()]);
        let mut pending = vec![class_fqn.as_str()];
        while let Some(current_fqn) = pending.pop() {
            for child in self.anonymous_children.get(current_fqn).into_iter().flatten() {
                if visit(child) {
                    return Some(());
                }
            }
            for child_fqn in children.get(current_fqn).into_iter().flatten() {
                if !seen.insert(child_fqn) {
                    continue;
                }
                let child = self.unambiguous(child_fqn)?;
                if visit(child) {
                    return Some(());
                }
                pending.push(child_fqn);
            }
        }
        Some(())
    }

    /// Lowercased names of collected classes indexed by their lowercased parent, memoized alongside
    /// [`Registry::extended_class_names`].
    fn child_names(&self) -> &HashMap<String, Vec<String>> {
        self.children_by_parent.get_or_init(|| {
            let mut children: HashMap<String, Vec<String>> = HashMap::new();
            for (class_fqn, data) in &self.classes {
                if !data.parent.is_empty() {
                    children.entry(key(&data.parent)).or_default().push(class_fqn.clone());
                }
            }
            children
        })
    }

    /// Whether the class is the ancestor itself, extends it or implements it,
    /// through any number of collected or vendor declarations and PHP's own classes. A lower bound: false only
    /// means "not provable from the collected files".
    pub fn is_subtype_of(&self, class_fqn: &str, ancestor_fqn: &str) -> bool {
        if class_fqn.is_empty() || ancestor_fqn.is_empty() {
            return false;
        }
        self.is_subtype_of_seen(class_fqn, ancestor_fqn, &mut HashSet::new())
    }

    fn is_subtype_of_seen<'s>(&'s self, class_fqn: &'s str, ancestor_fqn: &str, seen: &mut HashSet<&'s str>) -> bool {
        if class_fqn.eq_ignore_ascii_case(ancestor_fqn) {
            return true;
        }
        if !seen.insert(class_fqn) {
            return false;
        }
        let Some(data) = self.unambiguous(class_fqn) else {
            // a vendor class, one of the known vendor stubs or one of PHP's own classes
            return match self.signatures() {
                Some(signatures) => signatures.is_subtype_of(class_fqn, ancestor_fqn),
                None => Collector::new().is_subtype_of(class_fqn, ancestor_fqn),
            };
        };
        if !data.parent.is_empty() && self.is_subtype_of_seen(&data.parent, ancestor_fqn, seen) {
            return true;
        }
        data.interfaces
            .iter()
            .any(|interface_fqn| self.is_subtype_of_seen(interface_fqn, ancestor_fqn, seen))
    }

    /// The parents of the class, nearest first, through collected declarations,
    /// then vendor ones. The last one may be a class neither holds. Vendor
    /// parents come lowercased.
    pub fn ancestor_names(&self, class_fqn: &str) -> Vec<String> {
        let mut parents: Vec<String> = self.parent_names(class_fqn).into_iter().map(str::to_string).collect();
        let Some(signatures) = self.signatures.as_deref() else {
            return parents;
        };
        let mut current = parents.last().cloned().unwrap_or_else(|| class_fqn.to_string());
        while let Some(parent) = signatures.parent(&current)
            && !parent.is_empty()
            && !parents.iter().any(|known| known.eq_ignore_ascii_case(parent))
        {
            parents.push(parent.to_string());
            current = parent.to_string();
        }
        parents
    }

    /// The parents of the class, nearest first, through collected declarations.
    /// The last one may be a class the registry does not hold.
    pub fn parent_names(&self, class_fqn: &str) -> Vec<&str> {
        let mut parents: Vec<&str> = Vec::new();
        let mut current = self.unambiguous(class_fqn);
        while let Some(data) = current
            && !data.parent.is_empty()
            && !parents.contains(&data.parent.as_str())
        {
            parents.push(&data.parent);
            current = self.unambiguous(&data.parent);
        }
        parents
    }

    /// The `@return` types the ancestors of the class - parents, interfaces and traits,
    /// through any number of declarations, collected or autoloaded - document for the method.
    /// Unknown or ambiguous ancestors are skipped.
    pub fn ancestor_doc_returns(&self, class_fqn: &str, method_name: &str) -> Vec<&str> {
        let method_name = method_name.to_lowercase();
        let mut doc_returns = Vec::new();
        let mut seen = HashSet::new();
        let mut pending = match self.unambiguous(class_fqn) {
            Some(data) => ancestors_of(data),
            None => Vec::new(),
        };
        while let Some(fqn) = pending.pop() {
            if !seen.insert(fqn) {
                continue;
            }
            let data = match self.classes.get(&key(fqn)) {
                Some(data) => (!data.ambiguous).then_some(data),
                None => self.vendor.as_ref().and_then(|vendor| vendor.class(fqn)),
            };
            let Some(data) = data else {
                continue;
            };
            if let Some(doc_return) = data.doc_returns.get(&method_name) {
                doc_returns.push(doc_return.as_str());
            }
            pending.extend(ancestors_of(data));
        }
        doc_returns
    }

    /// Every interface the class implements, directly, through a parent class
    /// or through interface inheritance, sorted. Each keeps the spelling it is
    /// first named with.
    pub fn interfaces_of(&self, class_fqn: &str) -> Vec<String> {
        let mut interfaces = HashMap::new();
        self.collect_interfaces(class_fqn, &mut interfaces, &mut HashSet::new());
        let mut result: Vec<String> = interfaces.into_values().map(str::to_string).collect();
        result.sort();
        result
    }

    fn collect_interfaces<'s>(
        &'s self,
        fqn: &'s str,
        interfaces: &mut HashMap<String, &'s str>,
        seen: &mut HashSet<String>,
    ) {
        if fqn.is_empty() || !seen.insert(key(fqn)) {
            return;
        }
        let Some(data) = self.unambiguous(fqn) else {
            return;
        };
        for interface_fqn in &data.interfaces {
            interfaces.entry(key(interface_fqn)).or_insert(interface_fqn);
            // pull in the interfaces it extends
            self.collect_interfaces(interface_fqn, interfaces, seen);
        }
        // inherit the parent class's interfaces
        self.collect_interfaces(&data.parent, interfaces, seen);
    }

    /// Whether the name was collected as an interface declaration.
    pub fn is_interface(&self, interface_fqn: &str) -> bool {
        self.unambiguous(interface_fqn).is_some_and(|data| data.is_interface)
    }

    /// Whether the name was declared exactly once.
    pub fn is_unique(&self, class_fqn: &str) -> bool {
        self.unambiguous(class_fqn).is_some()
    }

    /// The name of a class declared exactly once, spelled as declared; a vendor class is read from its file.
    pub fn declared_name(&self, class_fqn: &str) -> Option<&str> {
        if let Some(data) = self.classes.get(&key(class_fqn)) {
            return (!data.ambiguous).then_some(data.name.as_str());
        }
        self.signatures.as_ref()?.declared_name(class_fqn)
    }

    /// Whether the class is the target of a `new` anywhere in the collected
    /// files; `new self` and `new static` count for the enclosing class.
    pub fn is_instantiated(&self, class_fqn: &str) -> bool {
        self.instantiated.contains(&key(class_fqn))
    }
}

/// The map key of a class name: PHP matches class names case-insensitively.
fn key(fqn: &str) -> String {
    fqn.to_ascii_lowercase()
}

fn ancestors_of(data: &ClassData) -> Vec<&str> {
    let mut ancestors: Vec<&str> = data.interfaces.iter().chain(&data.traits).map(String::as_str).collect();
    if !data.parent.is_empty() {
        ancestors.push(&data.parent);
    }
    ancestors
}

/// Lowercased method name -> `@return` type, for the methods documenting one.
fn doc_returns(stmts: &[Node<'_>]) -> HashMap<String, String> {
    let mut doc_returns = HashMap::new();
    for stmt in stmts {
        let Node::StmtClassMethod(method) = stmt else {
            continue;
        };
        let Some(method_name) = identifier_name(method.name.as_ref()) else {
            continue;
        };
        if let Some((_, comment)) = doc_comment(method_leading_token(method))
            && let Some(return_tag) = parse(comment).return_tag
        {
            doc_returns.insert(method_name.to_lowercase(), return_tag.r#type);
        }
    }
    doc_returns
}

/// The name an anonymous class's overrides carry.
pub const ANONYMOUS_CLASS: &str = "class@anonymous";

/// What the registry keeps of a class, named class_fqn.
fn class_data(class_fqn: &str, parent: String, node: &StmtClass<'_>) -> ClassData {
    let stmts = node.stmts.as_deref().unwrap_or_default();
    let mut data = ClassData {
        parent,

        interfaces: resolved_list(node.implements.as_deref()),
        traits: trait_fqns(stmts),
        properties: declared_properties(stmts).into_iter().map(|(name, _)| name).collect(),
        property_visibility: declared_properties(stmts).into_iter().collect(),
        property_types: property_types(stmts),
        doc_returns: doc_returns(stmts),
        ..ClassData::default()
    };

    for stmt in stmts {
        let Node::StmtClassMethod(method) = stmt else {
            continue;
        };
        let Some(method_name) = identifier_name(method.name.as_ref()) else {
            continue;
        };

        // visibility and the declaration are kept for variadic methods too
        data.visibility.insert(
            method_name.to_string(),
            modifiers_visibility(method.modifiers.as_deref()),
        );
        data.overrides.insert(
            method_name.to_string(),
            override_of(class_fqn, method_name, node, method),
        );

        // a variadic swallows any argument count, so it is left unrecorded
        if is_variadic(method.params.as_deref()) {
            continue;
        }
        data.methods
            .insert(method_name.to_string(), parameter_names(method.params.as_deref()));
        if reads_arguments(method) {
            data.reads_arguments.insert(method_name.to_string());
        }
    }

    data
}

fn override_of(class_fqn: &str, method_name: &str, class: &StmtClass<'_>, node: &StmtClassMethod<'_>) -> Override {
    let method = classsignature::method(node).unwrap_or_else(|| Method {
        name: method_name.to_string(),
        visibility: modifiers_visibility(node.modifiers.as_deref()).to_string(),
        ..Method::default()
    });
    Override {
        class_fqn: class_fqn.to_string(),
        returns_value: returns_value(node),
        takes_void: takes_void(class, node),
        return_type: if method.return_type.text.is_empty() {
            plain_return_type(node)
        } else {
            Some(method.return_type.source.clone()).filter(|source| !source.is_empty())
        },
        method,
    }
}

/// The type every return of the method gives plainly, when the body cannot fall off its end.
fn plain_return_type(method: &StmtClassMethod<'_>) -> Option<String> {
    let body = method.stmt.as_ref()?;
    if !always_returns(body) {
        return None;
    }
    let mut type_name = None;
    for statement in collect_returns(body) {
        let expr = statement.expr.as_ref()?;
        let plain = plain_type(expr).or_else(|| plain_parameter_type(method, body, expr))?;
        if type_name.is_some_and(|type_name| type_name != plain) {
            return None;
        }
        type_name = Some(plain);
    }
    type_name.map(str::to_string)
}

/// The scalar or array type of the parameter the expression reads, when the body neither writes the parameter nor
/// hands it to a call.
fn plain_parameter_type(method: &StmtClassMethod<'_>, body: &Node<'_>, expr: &Node<'_>) -> Option<&'static str> {
    let Node::ExprVariable(variable) = expr else {
        return None;
    };
    let name = identifier_name(variable.name.as_ref())?;
    let parameter = method.params.iter().flatten().find_map(|parameter| match parameter {
        Node::Parameter(parameter)
            if matches!(&parameter.var, Some(Node::ExprVariable(own)) if identifier_name(own.name.as_ref()) == Some(name)) =>
        {
            Some(parameter)
        }
        _ => None,
    })?;
    if parameter.ampersand_tkn.is_some() || parameter.variadic_tkn.is_some() {
        return None;
    }
    let declared = type_text(parameter.r#type.as_ref()?)?.to_ascii_lowercase();
    let plain = ["string", "array", "int", "float", "bool"]
        .into_iter()
        .find(|plain| *plain == declared)?;
    let mut passed = false;
    inspect(body, &mut |node| {
        if let Node::Argument(argument) = node
            && matches!(&argument.expr, Some(Node::ExprVariable(own)) if identifier_name(own.name.as_ref()) == Some(name))
        {
            passed = true;
        }
        !passed
    });
    (!passed && !is_written(body, name)).then_some(plain)
}

/// The type an expression plainly has: a string, an array, an int, a float, a class created with `new`, or the one
/// every branch of a full ternary or arm of a match has.
fn plain_type<'a>(expr: &Node<'a>) -> Option<&'a str> {
    let branches: Vec<&Node<'a>> = match expr {
        Node::ScalarString(_) | Node::ScalarEncapsed(_) | Node::ExprBinaryConcat(_) | Node::ExprCastString(_) => {
            return Some("string");
        }
        Node::ExprArray(_) => return Some("array"),
        Node::ScalarLnumber(_) => return Some("int"),
        Node::ScalarDnumber(_) => return Some("float"),
        Node::ExprNew(new) => {
            return match new.class.as_ref().and_then(resolved_name) {
                Some(name) if !["self", "static", "parent"].contains(&name.to_lowercase().as_str()) => Some(name),
                _ => None,
            };
        }
        Node::ExprBrackets(brackets) => return plain_type(brackets.expr.as_ref()?),
        Node::ExprVariable(variable) if identifier_name(variable.name.as_ref()) == Some("$this") => {
            return Some("static");
        }
        Node::ExprCastBool(_)
        | Node::ExprBooleanNot(_)
        | Node::ExprBinaryIdentical(_)
        | Node::ExprBinaryNotIdentical(_)
        | Node::ExprBinaryEqual(_)
        | Node::ExprBinaryNotEqual(_)
        | Node::ExprBinarySmaller(_)
        | Node::ExprBinarySmallerOrEqual(_)
        | Node::ExprBinaryGreater(_)
        | Node::ExprBinaryGreaterOrEqual(_)
        | Node::ExprBinaryBooleanAnd(_)
        | Node::ExprBinaryBooleanOr(_)
        | Node::ExprInstanceOf(_)
        | Node::ExprIsset(_)
        | Node::ExprEmpty(_) => return Some("bool"),
        Node::ExprCastInt(_) => return Some("int"),
        Node::ExprCastDouble(_) => return Some("float"),
        Node::ExprCastArray(_) => return Some("array"),
        Node::ExprConstFetch(fetch) => {
            let name = resolved_name(fetch.r#const.as_ref()?)?;
            let short = name.rsplit('\\').next().unwrap_or(name);
            if short.eq_ignore_ascii_case("true") || short.eq_ignore_ascii_case("false") {
                return Some("bool");
            }
            return crate::rule::internal::nativefunction::constant_type(name);
        }
        Node::ExprFunctionCall(_) => {
            return crate::rule::internal::nativefunction::return_type(expr)
                .filter(|type_name| ["string", "array", "int", "float"].contains(type_name));
        }
        Node::ExprTernary(ternary) => vec![ternary.if_true.as_ref()?, ternary.if_false.as_ref()?],
        Node::ExprMatch(node) => {
            let mut arms = Vec::new();
            for arm in node.arms.iter().flatten() {
                let Node::MatchArm(arm) = arm else {
                    return None;
                };
                arms.push(arm.return_expr.as_ref()?);
            }
            arms
        }
        _ => return None,
    };
    let mut found = None;
    for branch in branches {
        let plain = plain_type(branch)?;
        if found.is_some_and(|found| found != plain) {
            return None;
        }
        found = Some(plain);
    }
    found
}

/// Whether the method body returns a value or yields, in its own scope.
fn returns_value(method: &StmtClassMethod<'_>) -> bool {
    let Some(body) = &method.stmt else {
        return false;
    };
    if collect_returns(body).iter().any(|statement| statement.expr.is_some()) {
        return true;
    }
    let mut found = false;
    inspect(body, &mut |node| {
        match node {
            Node::ExprYield(_) | Node::ExprYieldFrom(_) => found = true,
            Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => {
                return false;
            }
            _ => {}
        }
        !found
    });
    found
}

/// Fully qualified names of the traits pulled in by `use` statements.
fn trait_fqns(stmts: &[Node<'_>]) -> Vec<String> {
    stmts
        .iter()
        .filter_map(|stmt| match stmt {
            Node::StmtTraitUse(trait_use) => Some(resolved_list(trait_use.traits.as_deref())),
            _ => None,
        })
        .flatten()
        .collect()
}

/// Resolved names of the name nodes, dropping the unresolved ones.
fn resolved_list(name_nodes: Option<&[Node<'_>]>) -> Vec<String> {
    name_nodes
        .unwrap_or_default()
        .iter()
        .filter_map(resolved_name)
        .map(str::to_string)
        .collect()
}

/// Every declared property (without $) with its visibility: plain declarations
/// and constructor-promoted parameters.
fn declared_properties(stmts: &[Node<'_>]) -> Vec<(String, &'static str)> {
    let mut properties = Vec::new();
    for stmt in stmts {
        match stmt {
            Node::StmtPropertyList(list) => {
                let visibility = modifiers_visibility(list.modifiers.as_deref());
                for property in list.props.iter().flatten() {
                    if let Node::StmtProperty(property) = property
                        && let Some(name) = property_variable_name(property.var.as_ref())
                    {
                        properties.push((name, visibility));
                    }
                }
            }
            Node::StmtClassMethod(method) => {
                if !identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("__construct")) {
                    continue;
                }
                for parameter in method.params.iter().flatten() {
                    let Node::Parameter(promoted) = parameter else {
                        continue;
                    };
                    let modifiers = promoted.modifiers.as_deref().unwrap_or_default();
                    // a parameter with no modifier promotes nothing
                    if modifiers.is_empty() {
                        continue;
                    }
                    if let Some(name) = property_variable_name(promoted.var.as_ref()) {
                        properties.push((name, modifiers_visibility(Some(modifiers))));
                    }
                }
            }
            _ => {}
        }
    }
    properties
}

/// Property name (without $) -> native type source of the typed properties declared, promotion included.
fn property_types(stmts: &[Node<'_>]) -> HashMap<String, String> {
    let mut types = HashMap::new();
    let mut add = |var: Option<&Node<'_>>, type_node: Option<&Node<'_>>| {
        let source = classsignature::type_of(type_node).source;
        if let Some(name) = property_variable_name(var)
            && !source.is_empty()
        {
            types.insert(name, source);
        }
    };
    for stmt in stmts {
        match stmt {
            Node::StmtPropertyList(list) => {
                for property in list.props.iter().flatten() {
                    if let Node::StmtProperty(property) = property {
                        add(property.var.as_ref(), list.r#type.as_ref());
                    }
                }
            }
            Node::StmtClassMethod(method)
                if identifier_name(method.name.as_ref())
                    .is_some_and(|name| name.eq_ignore_ascii_case("__construct")) =>
            {
                for parameter in method.params.iter().flatten() {
                    if let Node::Parameter(promoted) = parameter
                        && promoted
                            .modifiers
                            .as_ref()
                            .is_some_and(|modifiers| !modifiers.is_empty())
                    {
                        add(promoted.var.as_ref(), promoted.r#type.as_ref());
                    }
                }
            }
            _ => {}
        }
    }
    types
}

/// Visibility a modifier list declares, "public" when none is present.
fn modifiers_visibility(modifiers: Option<&[Node<'_>]>) -> &'static str {
    for modifier in modifiers.unwrap_or_default() {
        let Some(value) = identifier_name(Some(modifier)) else {
            continue;
        };
        for visibility in ["public", "protected", "private"] {
            if value.eq_ignore_ascii_case(visibility) {
                return visibility;
            }
        }
    }
    "public"
}

/// A property variable's name without its $.
fn property_variable_name(node: Option<&Node<'_>>) -> Option<String> {
    let Some(Node::ExprVariable(variable)) = node else {
        return None;
    };
    let name = identifier_name(variable.name.as_ref())?;
    Some(name.strip_prefix('$').unwrap_or(name).to_string())
}

/// Whether the class body instantiates itself with `new self` or `new static`.
/// Nested classes count too, which only makes the answer more conservative.
fn has_self_instantiation(class_node: &Node<'_>) -> bool {
    let mut found = false;
    inspect(class_node, &mut |node| {
        if let Node::ExprNew(new) = node {
            found |= match new.class.as_ref() {
                // `static` is an identifier the namespace resolver leaves untouched
                Some(Node::Identifier(identifier)) => {
                    let value = text(identifier.value);
                    value.eq_ignore_ascii_case("self") || value.eq_ignore_ascii_case("static")
                }
                Some(class) => matches!(resolved_name(class), Some("self" | "static")),
                None => false,
            };
        }
        !found
    });
    found
}

/// Whether the method body calls func_get_args(), func_get_arg() or
/// func_num_args(), nested closures included.
fn reads_arguments(method: &StmtClassMethod<'_>) -> bool {
    let Some(stmt) = &method.stmt else {
        return false;
    };
    let mut found = false;
    inspect(stmt, &mut |node| {
        if let Node::ExprFunctionCall(call) = node {
            let parts = match call.function.as_ref() {
                Some(Node::Name(name)) => name.parts.as_deref(),
                Some(Node::NameFullyQualified(name)) => name.parts.as_deref(),
                _ => None,
            };
            if let Some([Node::NamePart(part)]) = parts {
                found |= matches!(
                    text(part.value).to_lowercase().as_str(),
                    "func_get_args" | "func_get_arg" | "func_num_args"
                );
            }
        }
        !found
    });
    found
}

/// Variable name (with $) of each parameter in declared order, empty when
/// unresolvable, so the count always matches.
fn parameter_names(parameters: Option<&[Node<'_>]>) -> Vec<String> {
    parameters
        .unwrap_or_default()
        .iter()
        .map(|parameter| match parameter {
            Node::Parameter(parameter) => match parameter.var.as_ref() {
                Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()).unwrap_or_default(),
                _ => "",
            },
            _ => "",
        })
        .map(str::to_string)
        .collect()
}

fn is_variadic(parameters: Option<&[Node<'_>]>) -> bool {
    parameters
        .unwrap_or_default()
        .iter()
        .any(|parameter| matches!(parameter, Node::Parameter(parameter) if parameter.variadic_tkn.is_some()))
}

impl ClassHierarchy for Registry {
    fn is_unique(&self, class_fqn: &str) -> bool {
        Registry::is_unique(self, class_fqn)
    }

    fn is_subtype_of(&self, class_fqn: &str, ancestor_fqn: &str) -> bool {
        Registry::is_subtype_of(self, class_fqn, ancestor_fqn)
    }

    fn signatures(&self) -> Option<&Collector> {
        self.signatures.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::visitor::nsresolver::resolve_names;
    use php_parser::{Config, parse};

    use super::Registry;

    fn collect_into(registry: &mut Registry, source: &str, traits_only: bool) {
        let arena = Arena::new();
        let config = Config {
            version: Some(Version::new(8, 3)),
        };
        let result = parse(&arena, source.as_bytes(), config).expect("supported version");
        assert!(result.errors.is_empty(), "parse errors: {:?}", result.errors);
        let mut root = result.root.expect("root node");
        resolve_names(&arena, &mut root);
        if traits_only {
            registry.collect_traits(&root);
        } else {
            registry.collect(&root);
        }
    }

    fn registry(source: &str) -> Registry {
        let mut registry = Registry::new();
        collect_into(&mut registry, source, false);
        registry
    }

    #[test]
    fn property_type_reads_the_nearest_declaration() {
        let registry = registry(
            "<?php\nnamespace App;\nclass Base {\n    protected ?\\stdClass $item = null;\n    private ?\\stdClass $hidden = null;\n    public function __construct(public readonly int|null $count = null) {}\n}\nclass Child extends Base {\n    private ?Child $own = null;\n}",
        );
        assert_eq!(registry.property_type("App\\Child", "item"), Some("?\\stdClass"));
        assert_eq!(registry.property_type("App\\Child", "own"), Some("?\\App\\Child"));
        assert_eq!(registry.property_type("App\\Child", "count"), Some("int|null"));
        assert_eq!(registry.property_type("App\\Child", "hidden"), None);
        assert_eq!(registry.property_type("App\\Child", "missing"), None);
    }

    #[test]
    fn ancestor_doc_returns_reads_parents_and_interfaces() {
        let registry = registry(
            "<?php\ninterface Listing\n{\n    /** @return string[] */\n    public function names(): array;\n}\n\nabstract class Base implements Listing\n{\n    /** @return array<int, int> */\n    public function names(): array { return []; }\n}\n\nclass Child extends Base\n{\n    /** @return array */\n    public function NAMES(): array { return []; }\n}",
        );
        let mut doc_returns = registry.ancestor_doc_returns("Child", "names");
        doc_returns.sort_unstable();
        assert_eq!(doc_returns, ["array<int,", "string[]"]);
        assert!(registry.ancestor_doc_returns("Listing", "names").is_empty());
        assert!(registry.ancestor_doc_returns("Unknown", "names").is_empty());
    }

    #[test]
    fn own_method() {
        let registry = registry("<?php\nclass Calculator\n{\n    private function sum($first, $second) {}\n}");
        assert_eq!(registry.lookup_method_parameter_count("Calculator", "sum"), Some(2));
    }

    #[test]
    fn inherited_method() {
        let registry = registry(
            "<?php\nclass Base\n{\n    protected function change($reservation) {}\n}\n\nclass Child extends Base {}",
        );
        assert_eq!(registry.lookup_method_parameter_count("Child", "change"), Some(1));
    }

    #[test]
    fn ambiguous_name() {
        let registry = registry(
            r#"<?php
class Ledger
{
    private function record($entity, $data) {}
}

class Ledger
{
    private function record($row) {}
}"#,
        );
        assert_eq!(registry.lookup_method_parameter_count("Ledger", "record"), None);
    }

    #[test]
    fn unknown_method() {
        let registry = registry("<?php\nclass Calculator\n{\n    private function sum($first) {}\n}");
        assert_eq!(registry.lookup_method_parameter_count("Calculator", "missing"), None);
        assert_eq!(registry.lookup_method_parameter_count("Unknown", "sum"), None);
    }

    #[test]
    fn namespaced_inheritance() {
        let mut registry = Registry::new();
        collect_into(
            &mut registry,
            "<?php\nnamespace App\\Base;\n\nclass Controller\n{\n    protected function handle($request) {}\n}",
            false,
        );
        collect_into(
            &mut registry,
            "<?php\nnamespace App\\Web;\n\nuse App\\Base\\Controller;\n\nclass RoomController extends Controller {}",
            false,
        );
        assert_eq!(
            registry.lookup_method_parameter_count(r"App\Web\RoomController", "handle"),
            Some(1)
        );
    }

    #[test]
    fn inherits_visible_method_protected() {
        let registry =
            registry("<?php\nclass Base\n{\n    protected function run() {}\n}\n\nclass Child extends Base {}");
        assert_eq!(registry.inherits_visible_method("Child", "run"), (true, true));
    }

    #[test]
    fn inherits_visible_method_private_imposes_no_constraint() {
        let registry =
            registry("<?php\nclass Base\n{\n    private function run() {}\n}\n\nclass Child extends Base {}");
        assert_eq!(registry.inherits_visible_method("Child", "run"), (false, true));
    }

    #[test]
    fn inherits_visible_method_unknown_ancestor() {
        let registry = registry("<?php\nclass Child extends \\Vendor\\Base {}");
        assert!(!registry.inherits_visible_method(r"Vendor\Base", "run").1);
    }

    #[test]
    fn inherits_visible_property_protected() {
        let registry = registry("<?php\nclass Base\n{\n    protected $value;\n}\n\nclass Child extends Base {}");
        assert_eq!(registry.inherits_visible_property("Child", "value"), (true, true));
    }

    #[test]
    fn inherits_visible_property_private_imposes_no_constraint() {
        let registry = registry("<?php\nclass Base\n{\n    private $value;\n}\n\nclass Child extends Base {}");
        assert_eq!(registry.inherits_visible_property("Child", "value"), (false, true));
    }

    #[test]
    fn inherits_visible_property_unknown_ancestor() {
        let registry = registry("<?php\nclass Child extends \\Vendor\\Base {}");
        assert!(!registry.inherits_visible_property(r"Vendor\Base", "value").1);
    }

    #[test]
    fn inherits_visible_property_promoted() {
        let registry = registry(
            "<?php\nclass Base\n{\n    public function __construct(protected string $value) {}\n}\n\nclass Child extends Base {}",
        );
        assert_eq!(registry.inherits_visible_property("Child", "value"), (true, true));
    }

    #[test]
    fn descendant_declares_method_direct_child() {
        let registry = registry(
            r#"<?php
class Base
{
    protected function setFilters($name) {}
}

class Child extends Base
{
    protected function setFilters($name) {}
}"#,
        );
        assert_eq!(registry.descendant_declares_method("Base", "setFilters"), (true, true));
    }

    #[test]
    fn descendant_overrides_unresolvable_when_trait_draws_method() {
        let registry = registry(
            "<?php\ntrait Formats\n{\n    public function handle() {}\n}\nclass Base\n{\n    public function handle() {}\n}\nclass Child extends Base\n{\n    use Formats;\n}",
        );
        assert!(registry.descendant_overrides("Base", "handle").is_none());
    }

    #[test]
    fn overridden_below_trait_users() {
        let registry = registry(
            "<?php\ntrait Formats\n{\n    public function handle() {}\n    public function other() {}\n}\nclass Base\n{\n    use Formats;\n}\nclass Child extends Base\n{\n    use Formats;\n    public function handle() {}\n}",
        );
        assert!(registry.overridden_below_trait_users("Formats", "handle"));
        assert!(!registry.overridden_below_trait_users("Formats", "other"));
    }

    #[test]
    fn override_return_types() {
        let registry = registry(
            r#"<?php
class Base
{
    public function name() {}
    public function label() {}
    public function make() {}
    public function code() {}
    public function items(array $items) {}
    public function sorted(array $items) {}
    public function replaced(array $items) {}
}
class Child extends Base
{
    public function name() { return 'a' . 'b'; }
    public function label() { if (true) { return 'a'; } return 1; }
    public function make() { return new \Child(); }
    public function code(): int { return 1; }
    public function items(array $items) { foreach ($items as $key => $item) { $items[$key] = 1; } return $items; }
    public function sorted(array $items) { sort($items); return $items; }
    public function replaced(array $items) { $items = $this->load(); return $items; }
}"#,
        );
        let return_type = |method: &str| {
            registry.descendant_overrides("Base", method).expect("resolvable")[0]
                .return_type
                .clone()
        };
        assert_eq!(return_type("name").as_deref(), Some("string"));
        assert_eq!(return_type("label"), None);
        assert_eq!(return_type("make").as_deref(), Some("Child"));
        assert_eq!(return_type("code").as_deref(), Some("int"));
        assert_eq!(return_type("items").as_deref(), Some("array"));
        assert_eq!(return_type("sorted"), None);
        assert_eq!(return_type("replaced"), None);
    }

    #[test]
    fn descendant_declares_method_grandchild() {
        let registry = registry(
            r#"<?php
class Base
{
    protected function setFilters($name) {}
}

class Middle extends Base {}

class Leaf extends Middle
{
    protected function setFilters($name) {}
}"#,
        );
        assert_eq!(registry.descendant_declares_method("Base", "setFilters"), (true, true));
    }

    #[test]
    fn descendant_declares_method_unrelated_name() {
        let registry = registry(
            r#"<?php
class Base
{
    protected function setFilters($name) {}
}

class Child extends Base
{
    protected function other($name) {}
}"#,
        );
        assert_eq!(registry.descendant_declares_method("Base", "setFilters"), (false, true));
    }

    #[test]
    fn descendant_declares_method_unknown_class() {
        let registry = registry("<?php\nclass Base\n{\n    protected function setFilters($name) {}\n}");
        assert_eq!(
            registry.descendant_declares_method("Missing", "setFilters"),
            (false, false)
        );
    }

    #[test]
    fn descendant_declares_method_anonymous_child() {
        let registry = registry(
            "<?php\nclass Base\n{\n    protected function setFilters($name) {}\n}\n\n$extension = new class extends Base {};\n$other = new class extends Base {\n    protected function setFilters($name) {}\n};",
        );
        assert_eq!(registry.descendant_declares_method("Base", "setFilters"), (true, true));
        assert_eq!(registry.descendant_declares_method("Base", "other"), (false, true));
    }

    #[test]
    fn descendant_declares_method_cyclic_extends() {
        let registry = registry("<?php\nclass First extends Second {}\n\nclass Second extends First {}");
        assert_eq!(
            registry.descendant_declares_method("First", "setFilters"),
            (false, true)
        );
    }

    #[test]
    fn descendant_overrides_direct_child() {
        let registry = registry(
            r#"<?php
class Base
{
    protected function setFilters($name) {}
}

class Child extends Base
{
    protected function setFilters($name) {}
}"#,
        );
        let overrides = registry.descendant_overrides("Base", "setFilters").expect("resolvable");
        assert_eq!(overrides.len(), 1);
        assert_eq!(overrides[0].class_fqn, "Child");
        assert_eq!(overrides[0].method.visibility, "protected");
        assert!(!overrides[0].returns_value);
    }

    #[test]
    fn descendant_overrides_unrelated_name() {
        let registry = registry(
            r#"<?php
class Base
{
    protected function setFilters($name) {}
}

class Child extends Base
{
    protected function other($name) {}
}"#,
        );
        let overrides = registry.descendant_overrides("Base", "setFilters").expect("resolvable");
        assert!(overrides.is_empty());
    }

    #[test]
    fn descendant_overrides_variadic() {
        // a variadic override is unrecorded in the parameter map, so
        // descendant_declares_method misses it; descendant_overrides keeps it
        let registry = registry(
            r#"<?php
class Base
{
    protected function setFilters($name) {}
}

class Child extends Base
{
    protected function setFilters(...$names) {}
}"#,
        );
        let overrides = registry.descendant_overrides("Base", "setFilters").expect("resolvable");
        assert_eq!(overrides.len(), 1);
    }

    #[test]
    fn descendant_overrides_read_casts_checks_and_constants() {
        let registry = registry(
            "<?php\nclass Base\n{\n    protected function unique($e) { return false; }\n    protected function algorithm() { return PASSWORD_ARGON2I; }\n    protected function count() { return 1; }\n}\n\nclass Cast extends Base\n{\n    protected function unique($e) { return (bool) preg_match('/a/', $e); }\n    protected function algorithm() { return PASSWORD_ARGON2ID; }\n    protected function count() { return (int) '1'; }\n}\n\nclass Check extends Base\n{\n    protected function unique($e) { return '23505' === $e; }\n}",
        );
        let return_types = |method: &str| -> Vec<Option<String>> {
            let mut found: Vec<Option<String>> = registry
                .descendant_overrides("Base", method)
                .unwrap()
                .iter()
                .map(|found| found.return_type.clone())
                .collect();
            found.sort();
            found
        };
        assert_eq!(
            return_types("unique"),
            [Some("bool".to_string()), Some("bool".to_string())]
        );
        assert_eq!(return_types("algorithm"), [Some("string".to_string())]);
        assert_eq!(return_types("count"), [Some("int".to_string())]);
    }

    #[test]
    fn descendant_overrides_unknown_class() {
        let registry = registry("<?php\nclass Base\n{\n    protected function setFilters($name) {}\n}");
        assert!(registry.descendant_overrides("Missing", "setFilters").is_none());
    }

    #[test]
    fn descendant_overrides_anonymous_child() {
        let registry = registry(
            "<?php\nclass Base\n{\n    public function setFilters($name)\n    {\n        return $this;\n    }\n}\n\n$extension = new class extends Base {\n    public function setFilters($name)\n    {\n        return $this;\n    }\n};",
        );
        let overrides = registry.descendant_overrides("Base", "setFilters").unwrap();
        assert_eq!(overrides.len(), 1);
        assert_eq!(overrides[0].class_fqn, super::ANONYMOUS_CLASS);
        assert_eq!(overrides[0].return_type.as_deref(), Some("static"));
    }

    #[test]
    fn descendant_overrides_returns_value() {
        let registry = registry(
            r#"<?php
class Base
{
    public function run() {}
    public function items() {}
    public function nested() {}
}

class Child extends Base
{
    public function run() { if (true) { return 1; } }
    public function items() { yield 1; }
    public function nested() { $callback = function () { yield 1; return 1; }; return; }
}"#,
        );
        let returns_value =
            |method: &str| registry.descendant_overrides("Base", method).expect("resolvable")[0].returns_value;
        assert!(returns_value("run"));
        assert!(returns_value("items"));
        assert!(!returns_value("nested"));
    }

    #[test]
    fn is_subtype_of() {
        let registry = registry(
            r#"<?php
namespace App;

use Symfony\Component\Console\Command\Command;
use Symfony\Contracts\EventDispatcher\EventSubscriberInterface;

abstract class BaseCommand extends Command {}

class ImportCommand extends BaseCommand {}

interface AuditableInterface extends LoggableInterface {}

class Lead implements AuditableInterface {}

class Listener implements EventSubscriberInterface {}

class Plain {}"#,
        );

        let cases = [
            (r"App\ImportCommand", r"Symfony\Component\Console\Command\Command", true),
            (r"App\BaseCommand", r"Symfony\Component\Console\Command\Command", true),
            (r"App\ImportCommand", r"App\BaseCommand", true),
            (r"App\ImportCommand", r"App\ImportCommand", true),
            (r"App\Plain", r"Symfony\Component\Console\Command\Command", false),
            (
                r"App\Listener",
                r"Symfony\Contracts\EventDispatcher\EventSubscriberInterface",
                true,
            ),
            (r"App\Lead", r"App\AuditableInterface", true),
            (r"App\Lead", r"App\LoggableInterface", true),
            (r"App\Lead", r"App\ImportCommand", false),
            (r"App\Unknown", r"App\BaseCommand", false),
            ("", r"App\BaseCommand", false),
        ];
        for (class_fqn, ancestor_fqn, expected) in cases {
            assert_eq!(
                registry.is_subtype_of(class_fqn, ancestor_fqn),
                expected,
                "is_subtype_of({class_fqn:?}, {ancestor_fqn:?})"
            );
        }
    }

    #[test]
    fn is_subtype_of_builtin_classes() {
        let registry = registry("<?php\nnamespace App;\nclass Failure extends \\RuntimeException {}");
        assert!(registry.is_subtype_of("RuntimeException", "Throwable"));
        assert!(registry.is_subtype_of(r"App\Failure", "Throwable"));
        assert!(registry.is_subtype_of("BackedEnum", "UnitEnum"));
        assert!(registry.is_subtype_of("ArrayObject", "IteratorAggregate"));
        assert!(!registry.is_subtype_of(r"App\Failure", "Error"));
    }

    #[test]
    fn is_subtype_of_stops_at_ambiguous_name() {
        let registry = registry(
            "<?php\nclass Base extends \\Vendor\\Root {}\nclass Base extends \\Vendor\\Root {}\nclass Child extends Base {}",
        );
        assert!(!registry.is_subtype_of("Child", r"Vendor\Root"));
        assert!(registry.is_subtype_of("Child", "Base"));
    }

    #[test]
    fn interface_is_no_extended_class() {
        let registry = registry(
            "<?php\ninterface ChildInterface extends ParentInterface {}\nclass Service implements ChildInterface {}",
        );
        assert!(!registry.is_extended("ParentInterface"));
    }

    #[test]
    fn uses_trait_declaring_property() {
        let registry = registry(
            "<?php\ntrait HasCache\n{\n    private array $cache = [];\n}\nclass Service\n{\n    use HasCache;\n}",
        );
        assert!(registry.uses_trait_declaring_property("Service"));
    }

    #[test]
    fn uses_trait_declaring_property_nested() {
        let registry = registry(
            r#"<?php
trait HasCache
{
    private array $cache = [];
}
trait Cacheable
{
    use HasCache;
}
class Service
{
    use Cacheable;
}"#,
        );
        assert!(registry.uses_trait_declaring_property("Service"));
    }

    #[test]
    fn uses_trait_declaring_property_no_property() {
        let registry = registry(
            "<?php\ntrait Greets\n{\n    public function greet(): string { return 'hi'; }\n}\nclass Service\n{\n    use Greets;\n}",
        );
        assert!(!registry.uses_trait_declaring_property("Service"));
    }

    #[test]
    fn has_unresolved_trait_reference() {
        let registry = registry("<?php\nclass Service\n{\n    use HasCache;\n}");
        assert!(registry.has_unresolved_trait_reference());
    }

    #[test]
    fn parent_names_end_at_unknown_class() {
        let registry = registry(
            "<?php\nnamespace App;\nuse Vendor\\TestCase;\nclass BaseTest extends TestCase {}\nclass ChildTest extends BaseTest {}",
        );
        assert_eq!(
            registry.parent_names("App\\ChildTest"),
            ["App\\BaseTest", "Vendor\\TestCase"]
        );
        assert!(registry.parent_names("Vendor\\TestCase").is_empty());
    }

    #[test]
    fn has_unresolved_trait_reference_resolved() {
        let registry = registry(
            "<?php\ntrait HasCache\n{\n    private array $cache = [];\n}\nclass Service\n{\n    use HasCache;\n}",
        );
        assert!(!registry.has_unresolved_trait_reference());
    }

    #[test]
    fn collect_traits_resolves_reference() {
        let mut registry = Registry::new();
        collect_into(&mut registry, "<?php\nclass Service\n{\n    use HasCache;\n}", false);
        assert!(registry.has_unresolved_trait_reference());

        collect_into(
            &mut registry,
            "<?php\ntrait HasCache\n{\n    private array $cache = [];\n}",
            true,
        );
        assert!(!registry.has_unresolved_trait_reference());
        assert!(registry.uses_trait_declaring_property("Service"));
    }

    #[test]
    fn collect_traits_skips_classes() {
        let mut registry = Registry::new();
        collect_into(
            &mut registry,
            "<?php\ntrait HasCache\n{\n    private array $cache = [];\n}\nclass VendorClass\n{\n    public function handle($request) {}\n}",
            true,
        );
        assert!(
            registry
                .lookup_method_parameter_names("VendorClass", "handle")
                .is_none()
        );
    }

    #[test]
    fn method_reading_func_get_args() {
        let registry = registry(
            r#"<?php
class Logger
{
    private function log($message) { return implode(',', func_get_args()); }
    private function count($message) { return \func_num_args(); }
    private function second($message) { return FUNC_GET_ARG(1); }
    private function nested($message) { return function () { return func_get_args(); }; }
    private function plain($message) { return $message; }
}

class ChildLogger extends Logger {}"#,
        );
        for method_name in ["log", "count", "second", "nested"] {
            assert!(
                registry.lookup_method_parameter_names("Logger", method_name).is_none(),
                "{method_name}() reads its arguments"
            );
        }
        assert!(registry.lookup_method_parameter_names("ChildLogger", "log").is_none());
        assert_eq!(
            registry.lookup_method_parameter_names("Logger", "plain"),
            Some(&["$message".to_string()][..])
        );
    }

    #[test]
    fn descendant_declares_method_reading_func_get_args() {
        let registry = registry(
            r#"<?php
class Base
{
    protected function log($message) {}
}

class Child extends Base
{
    protected function log($message) { return func_get_args(); }
}"#,
        );
        assert_eq!(registry.descendant_declares_method("Base", "log"), (true, true));
    }

    #[test]
    fn trait_writes_property() {
        let registry = registry(
            r#"<?php
trait Naming
{
    public function rename()
    {
        $this->name = 'other';
    }
}
trait Named
{
    use Naming;
}
class Person
{
    use Named;
}"#,
        );
        assert!(registry.trait_writes_property("Person", "name"));
        assert!(!registry.trait_writes_property("Person", "other"));
    }

    #[test]
    fn trait_declares_property_and_unresolved_trait() {
        let registry = registry(
            r#"<?php
trait HasCache
{
    private array $cache = [];
}
trait Cacheable
{
    use HasCache;
}
class Service
{
    use Cacheable;
}
class Vendored
{
    use \Vendor\Unknown;
}"#,
        );
        assert!(registry.trait_declares_property("Service", "cache"));
        assert!(!registry.trait_declares_property("Service", "other"));
        assert!(!registry.uses_unresolved_trait("Service"));
        assert!(registry.uses_unresolved_trait("Vendored"));
        assert!(registry.uses_unresolved_trait("Missing"));
    }

    #[test]
    fn interfaces_uniqueness_and_instantiation() {
        let registry = registry(
            r#"<?php
namespace App;
interface Base {}
interface Child extends Base {}
class Parental implements Child {}
class Service extends Parental implements \Countable
{
    public static function create() { return new static(); }
}
class Twice {}
class Twice {}
$parental = new Parental();"#,
        );
        assert_eq!(
            registry.interfaces_of(r"App\Service"),
            [r"App\Base", r"App\Child", "Countable"]
        );
        assert!(registry.is_interface(r"App\Child"));
        assert!(!registry.is_interface(r"App\Service"));
        assert!(!registry.is_interface("Countable"));
        assert!(registry.is_unique(r"App\Service"));
        assert!(!registry.is_unique(r"App\Twice"));
        assert!(!registry.is_unique(r"App\Missing"));
        assert!(registry.is_instantiated(r"App\Parental"));
        assert!(registry.is_instantiated(r"App\Service"));
        assert!(!registry.is_instantiated(r"App\Twice"));
    }

    #[test]
    fn merge_matches_collecting_in_one_registry() {
        let mut first = registry("<?php\nclass Base {}\nclass Twice {}");
        let second = registry("<?php\nclass Child extends Base {}\nclass Twice {}\n$base = new Base();");
        first.merge(second);
        assert!(first.is_extended("Base"));
        assert!(first.is_unique("Child"));
        assert!(!first.is_unique("Twice"));
        assert!(first.is_instantiated("Base"));
    }

    #[test]
    fn class_names_match_case_insensitively() {
        let mut registry = Registry::new();
        collect_into(
            &mut registry,
            r#"<?php
namespace App;

interface Listing {}
class Base implements \Countable, LISTING
{
    protected $value;
    protected function run($first) {}
}"#,
            false,
        );
        collect_into(
            &mut registry,
            "<?php\nnamespace App;\n\nclass Child extends base implements \\countable {}\n$child = new CHILD();\n$base = new class extends BASE {};",
            false,
        );

        assert!(registry.is_subtype_of(r"app\child", r"APP\BASE"));
        assert!(registry.is_subtype_of(r"App\Child", "countable"));
        assert!(registry.is_subtype_of(r"App\Child", r"App\Listing"));
        assert!(registry.is_unique(r"APP\CHILD"));
        assert!(registry.is_interface(r"app\listing"));
        assert!(registry.is_instantiated(r"App\Child"));
        assert!(registry.is_extended(r"App\Base"));
        assert!(!registry.is_extended(r"App\Child"));
        assert_eq!(registry.lookup_method_parameter_count(r"app\child", "run"), Some(1));
        assert_eq!(registry.inherits_visible_method(r"App\base", "run"), (true, true));
        assert_eq!(registry.inherits_visible_property(r"App\base", "value"), (true, true));
        // neither Child nor the anonymous class extending Base, found by its lowercased name, overrides run()
        assert!(registry.descendant_overrides(r"app\base", "run").unwrap().is_empty());
        assert_eq!(registry.descendant_declares_method(r"APP\BASE", "run"), (false, true));
        // each interface once, spelled as first written walking up from the class
        assert_eq!(registry.interfaces_of(r"app\child"), [r"App\LISTING", "countable"]);
    }

    #[test]
    fn registry_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<Registry>();
    }
}
