//! Reads the parent, the traits and the declaring class of a collected class.

use std::collections::HashSet;

use super::{Collector, Method, builtin_method, normalize};

impl Collector {
    /// Whether the class uses a trait, none when it is unknown or declared twice.
    pub fn uses_traits(&self, class_fqn: &str) -> Option<bool> {
        let declaration = self.classes.get(&normalize(class_fqn))?;
        (!declaration.ambiguous).then_some(declaration.uses_traits)
    }

    /// The lowercased parent of the class, empty when it has none; none when it is unknown or declared twice.
    pub fn parent(&self, class_fqn: &str) -> Option<&str> {
        let declaration = self.classes.get(&normalize(class_fqn))?;
        (!declaration.ambiguous).then_some(declaration.parent.as_str())
    }

    /// The lowercased class declaring the method, walking up from the class itself; empty when no class on the way
    /// declares it. None when a class on the way is unknown, declared twice, an interface or uses a trait.
    pub fn declaring_class(&self, class_fqn: &str, method_name: &str) -> Option<String> {
        let method_key = method_name.to_lowercase();
        let mut seen = HashSet::new();
        let mut name = normalize(class_fqn);
        while !name.is_empty() {
            if !seen.insert(name.clone()) {
                return None;
            }
            let declaration = self.classes.get(&name)?;
            if declaration.ambiguous || declaration.is_interface || declaration.uses_traits {
                return None;
            }
            if declaration.methods.contains_key(&method_key) {
                return Some(name);
            }
            name = declaration.parent.clone();
        }
        Some(String::new())
    }

    /// Like [`Collector::declaring_class`], stopping at stop_fqn, which counts as declaring the method; none when no
    /// class on the way declares it.
    pub fn declaring_class_up_to(&self, class_fqn: &str, method_name: &str, stop_fqn: &str) -> Option<String> {
        let method_key = method_name.to_lowercase();
        let stop = normalize(stop_fqn);
        let mut seen = HashSet::new();
        let mut name = normalize(class_fqn);
        while !name.is_empty() {
            if name == stop {
                return Some(stop);
            }
            if !seen.insert(name.clone()) {
                return None;
            }
            let declaration = self.classes.get(&name)?;
            if declaration.ambiguous || declaration.is_interface || declaration.uses_traits {
                return None;
            }
            if declaration.methods.contains_key(&method_key) {
                return Some(name);
            }
            name = declaration.parent.clone();
        }
        None
    }

    /// The method a call on an instance of the class or interface reaches: its own declaration, else one of a trait
    /// it uses, else the first one walking up its parents. None when a class or trait on the way is unknown or
    /// declared twice, when two traits declare it, or when nothing declares it.
    pub fn reachable_method(&self, class_fqn: &str, method_name: &str) -> Option<&Method> {
        let method_key = method_name.to_lowercase();
        let mut seen = HashSet::new();
        let mut name = normalize(class_fqn);
        while !name.is_empty() {
            if !seen.insert(name.clone()) {
                return None;
            }
            let Some(declaration) = self.classes.get(&name) else {
                return builtin_method(&name, &method_key);
            };
            if declaration.ambiguous {
                return None;
            }
            if let Some(method) = declaration.methods.get(&method_key) {
                return Some(method);
            }
            if declaration.is_interface {
                return None;
            }
            let mut found = None;
            for trait_name in &declaration.traits {
                if let Some(method) = self.trait_methods.get(trait_name)?.as_ref()?.get(&method_key) {
                    if found.is_some() {
                        return None;
                    }
                    found = Some(method);
                }
            }
            if found.is_some() {
                return found;
            }
            name = declaration.parent.clone();
        }
        None
    }
}
