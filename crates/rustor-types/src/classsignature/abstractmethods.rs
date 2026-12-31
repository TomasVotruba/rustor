//! Lists the methods a class leaves abstract, inherited ones included.

use std::collections::{HashMap, HashSet};

use super::{Class, Collector, normalize, vendor};
use crate::nativeclass;

struct Found<'c> {
    name: &'c str,
    is_abstract: bool,
    /// Brought in by a trait
    from_trait: bool,
}

impl Collector {
    /// Whether the name is an interface, none when it is unknown or declared twice.
    pub fn is_interface(&self, class_fqn: &str) -> Option<bool> {
        self.whole_class(&normalize(class_fqn))
            .map(|declaration| declaration.is_interface)
    }

    /// The names of the abstract methods of the class or interface, sorted. It counts those inherited from its
    /// parents, traits and interfaces with no body on the way. None when any of them is unknown or declared twice,
    /// or a class adapts its traits.
    pub fn abstract_method_names(&self, class_fqn: &str) -> Option<Vec<&str>> {
        let mut methods: HashMap<&str, Found<'_>> = HashMap::new();
        let mut interfaces: Vec<&str> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let mut name = normalize(class_fqn);
        while !name.is_empty() {
            let declaration = self.whole_class(&name)?;
            if !seen.insert(name) {
                return None;
            }
            let from_trait = self.whole_trait_methods(declaration)?;
            let own = declaration.methods.iter().map(|(key, method)| {
                let found = Found {
                    name: &method.name,
                    is_abstract: method.is_abstract || declaration.is_interface,
                    from_trait: false,
                };
                (key.as_str(), found)
            });
            // the methods of the class itself win over the ones of its traits
            let traits = from_trait
                .into_iter()
                .filter(|(key, _)| !declaration.methods.contains_key(*key));
            for (key, found) in own.chain(traits) {
                match methods.get(key) {
                    // a body the parent has may stand for the abstract method of a trait
                    Some(below) if below.from_trait && below.is_abstract && !found.is_abstract => return None,
                    Some(_) => {}
                    None => {
                        methods.insert(key, found);
                    }
                }
            }
            interfaces.extend(declaration.interfaces.iter().map(String::as_str));
            name = declaration.parent.clone();
        }
        while let Some(interface) = interfaces.pop() {
            if !seen.insert(interface.to_string()) {
                continue;
            }
            let declaration = self.whole_class(interface)?;
            interfaces.extend(declaration.interfaces.iter().map(String::as_str));
            for (key, method) in &declaration.methods {
                methods.entry(key).or_insert(Found {
                    name: &method.name,
                    is_abstract: true,
                    from_trait: false,
                });
            }
        }
        let mut names: Vec<&str> = methods
            .values()
            .filter(|found| found.is_abstract)
            .map(|found| found.name)
            .collect();
        names.sort_unstable();
        Some(names)
    }

    /// The class or interface by lowercased name, read whole: not from a stub of a vendor class, which may leave
    /// methods out.
    fn whole_class(&self, key: &str) -> Option<&Class> {
        self.classes
            .get(key)
            .or_else(|| self.vendor.as_ref()?.class(key))
            .or_else(|| vendor::stub_class(key).filter(|_| nativeclass::exists(key)))
            .filter(|declaration| !declaration.ambiguous)
    }

    /// The methods the traits of the class bring in, through the traits they use too. None when one is unknown or
    /// adapted, or two of them declare a method.
    fn whole_trait_methods<'c>(&'c self, declaration: &'c Class) -> Option<HashMap<&'c str, Found<'c>>> {
        let mut found = HashMap::new();
        if !declaration.uses_traits {
            return Some(found);
        }
        if declaration.traits.is_empty() || declaration.adapts_traits {
            return None;
        }
        let mut seen = HashSet::new();
        let mut pending: Vec<&String> = declaration.traits.iter().collect();
        while let Some(trait_name) = pending.pop() {
            if !seen.insert(trait_name) {
                continue;
            }
            let (methods, used) = self.trait_declaration(trait_name)?;
            for (key, method) in methods {
                let method = Found {
                    name: &method.name,
                    is_abstract: method.is_abstract,
                    from_trait: true,
                };
                if found.insert(key.as_str(), method).is_some() {
                    return None;
                }
            }
            pending.extend(used);
        }
        Some(found)
    }
}

#[cfg(test)]
mod tests {
    use crate::classsignature::Collector;
    use crate::testing::with_root;

    const SOURCE: &str = "<?php
namespace App;
interface Sized extends \\Countable { public function size(): int; }
interface Named { public function name(): string; }
trait Rooted { abstract protected function root(): string; public function twice() {} }
abstract class Top implements Named { abstract protected function secret(): string; abstract function filled(); }
abstract class Middle extends Top implements Sized { use Rooted; function filled() {} function size(): int { return 1; } }
abstract class Plain { public function size() {} }
abstract class Reopened extends Plain { abstract public function size(); }
abstract class Lost extends Missing { abstract function name(); }
abstract class LostInterface implements MissingInterface {}
abstract class LostTrait { use MissingTrait; }
abstract class HasRoot { public function root(): string { return ''; } }
abstract class Unsure extends HasRoot { use Rooted; }
abstract class Adapted { use Rooted { twice as thrice; } }
class Named2 implements Named { public function NAME(): string { return ''; } }
";

    fn signatures() -> Collector {
        let mut collector = Collector::new();
        with_root(SOURCE, |_, root| collector.collect(root));
        collector
    }

    #[test]
    fn lists_abstract_methods() {
        let signatures = signatures();
        for (class_name, expected) in [
            ("Middle", Some(vec!["count", "name", "root", "secret"])),
            ("Top", Some(vec!["filled", "name", "secret"])),
            ("Sized", Some(vec!["count", "size"])),
            ("Plain", Some(vec![])),
            ("Reopened", Some(vec!["size"])),
            ("Named2", Some(vec![])),
            ("Lost", None),
            ("LostInterface", None),
            ("LostTrait", None),
            ("Unsure", None),
            ("Adapted", None),
            ("Rooted", None),
            ("Unknown", None),
        ] {
            let actual = signatures.abstract_method_names(&format!("App\\{class_name}"));
            assert_eq!(actual, expected, "{class_name}");
        }
    }

    #[test]
    fn tells_an_interface() {
        let signatures = signatures();
        assert_eq!(signatures.is_interface("App\\Sized"), Some(true));
        assert_eq!(signatures.is_interface("App\\Top"), Some(false));
        assert_eq!(signatures.is_interface("App\\Unknown"), None);
    }
}
