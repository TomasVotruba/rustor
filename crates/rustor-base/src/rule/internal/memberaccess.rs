//! Records, per class and trait, the member names its body reaches on itself -
//! `$this->name`, `$this->name()`, `self::`/`static::` members - plus the
//! members it declares, so the privatize rules can tell whether an ancestor or
//! a used trait touches a member by name. Collection is project-wide.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;

use elsa::sync::FrozenMap;
use php_parser::ast::Node;
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use super::nodeutil::{identifier_name, text};
use super::nodewalk::inspect;
use crate::classsignature::vendor::{Autoload, with_file};

/// Tells a property name from a method or a constant name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Property,
    Method,
    Constant,
}

/// A property name (no leading `$`), a lowercased method name or a constant
/// name.
type Member = (Kind, String);

/// What one class or trait body declares and reaches on itself.
#[derive(Debug, Default)]
struct ClassMembers {
    parent: String,
    traits: std::vec::Vec<String>,
    declared: HashSet<Member>,
    accessed: HashSet<Member>,
    /// The properties reached on another object than `$this`, e.g. `$child->name`.
    object_properties: HashSet<String>,
    /// The kinds reached by a computed name, so any member of them: a property by `$this->{$expr}`, a method by
    /// `$this->$name()`.
    computed: HashSet<Kind>,
    ambiguous: bool,
    /// Lowercased method names called as `parent::name()` or `ClassName::name()`.
    static_called: HashSet<String>,
}

impl ClassMembers {
    fn declares(&self, kind: Kind, member_name: &str) -> bool {
        self.declared.contains(&new_member(kind, member_name))
    }

    fn reaches(&self, kind: Kind, member_name: &str) -> bool {
        self.computed.contains(&kind) || self.accessed.contains(&new_member(kind, member_name))
    }

    /// Like [`Self::reaches`], also on any object, which may be one of a child class.
    fn reaches_on_any_object(&self, kind: Kind, member_name: &str) -> bool {
        self.reaches(kind, member_name) || kind == Kind::Property && self.object_properties.contains(member_name)
    }
}

/// Gathers class and trait members across one or more files.
#[derive(Debug, Default)]
pub struct Collector {
    classes: HashMap<String, ClassMembers>,
    vendor: Option<Vendor>,
}

/// The classes and traits Composer autoloads, read when a lookup first asks for one.
#[derive(Debug)]
struct Vendor {
    autoload: Autoload,
    /// Lowercased name -> its members, none when no autoloaded file declares it
    classes: FrozenMap<String, Box<Option<ClassMembers>>>,
}

impl Vendor {
    fn class(&self, class_fqn: &str) -> Option<&ClassMembers> {
        let key = class_fqn.to_lowercase();
        if let Some(known) = self.classes.get(&key) {
            return known.as_ref();
        }
        let members = self.autoload.file(&key).and_then(|file| {
            let mut collector = Collector::new();
            with_file(&file, |root| collector.collect(root))?;
            let (_, members) = collector
                .classes
                .into_iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(class_fqn))?;
            (!members.ambiguous).then_some(members)
        });
        self.classes.insert(key, Box::new(members)).as_ref()
    }
}

impl Collector {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads the classes and traits the project does not declare from the files Composer autoloads under
    /// project_root/vendor, on demand.
    pub fn autoload_vendor(&mut self, project_root: &Path) {
        self.vendor = Autoload::read(project_root).map(|autoload| Vendor {
            autoload,
            classes: FrozenMap::new(),
        });
    }

    /// Records every named class and trait under root; names must be resolved.
    pub fn collect(&mut self, root: &Node<'_>) {
        inspect(root, &mut |node| {
            match node {
                Node::StmtClass(class) => {
                    if let Some(class_fqn) = attributes_resolved_name(&class.attributes) {
                        let parent_fqn = class.extends.as_ref().and_then(resolved_name).unwrap_or_default();
                        self.record(class_fqn, parent_fqn, class.stmts.as_deref().unwrap_or_default());
                    }
                }
                Node::StmtTrait(class) => {
                    if let Some(trait_fqn) = attributes_resolved_name(&class.attributes) {
                        self.record(trait_fqn, "", class.stmts.as_deref().unwrap_or_default());
                    }
                }
                _ => {}
            }
            true
        });
    }

    /// Whether a class above class_fqn - or a trait such a class uses - reaches
    /// the member on itself, or a property on any object, and whether every
    /// ancestor and trait in the chain was collected and unambiguous.
    pub fn ancestor_touches(&self, class_fqn: &str, kind: Kind, member_name: &str) -> (bool, bool) {
        let Some(members) = self.lookup(class_fqn) else {
            return (false, false);
        };
        let mut seen = HashSet::from([class_fqn.to_string()]);
        let mut parent_fqn = members.parent.clone();
        while !parent_fqn.is_empty() && seen.insert(parent_fqn.clone()) {
            let Some(parent_members) = self.lookup(&parent_fqn) else {
                return (false, false);
            };
            if parent_members.reaches_on_any_object(kind, member_name) {
                return (true, true);
            }
            let (touched, resolvable) = self.walk_traits(&parent_fqn, &|trait_members| {
                trait_members.declares(kind, member_name) || trait_members.reaches_on_any_object(kind, member_name)
            });
            if touched || !resolvable {
                return (touched, resolvable);
            }
            parent_fqn = parent_members.parent.clone();
        }
        (false, true)
    }

    /// Whether a class above class_fqn - or a trait such a class uses - declares
    /// the member, and whether the chain was fully resolvable.
    pub fn ancestor_declares(&self, class_fqn: &str, kind: Kind, member_name: &str) -> (bool, bool) {
        let Some(members) = self.lookup(class_fqn) else {
            return (false, false);
        };
        let mut seen = HashSet::from([class_fqn.to_string()]);
        let mut parent_fqn = members.parent.clone();
        while !parent_fqn.is_empty() && seen.insert(parent_fqn.clone()) {
            let Some(parent_members) = self.lookup(&parent_fqn) else {
                return (false, false);
            };
            if parent_members.declares(kind, member_name) {
                return (true, true);
            }
            let (declared, resolvable) =
                self.walk_traits(&parent_fqn, &|trait_members| trait_members.declares(kind, member_name));
            if declared || !resolvable {
                return (declared, resolvable);
            }
            parent_fqn = parent_members.parent.clone();
        }
        (false, true)
    }

    /// Whether a trait class_fqn uses - directly or nested - declares or reaches
    /// the member, and whether every such trait was resolvable.
    pub fn trait_touches(&self, class_fqn: &str, kind: Kind, member_name: &str) -> (bool, bool) {
        self.walk_traits(class_fqn, &|trait_members| {
            trait_members.declares(kind, member_name) || trait_members.reaches(kind, member_name)
        })
    }

    /// Whether a trait class_fqn uses - directly or nested - declares the member, and whether every such trait
    /// was resolvable.
    pub fn trait_declares(&self, class_fqn: &str, kind: Kind, member_name: &str) -> (bool, bool) {
        self.walk_traits(class_fqn, &|trait_members| trait_members.declares(kind, member_name))
    }

    /// Whether every trait class_fqn uses - directly or nested - is resolvable, declares no property and reaches only
    /// the given ones.
    pub fn traits_keep_to_properties(&self, class_fqn: &str, property_names: &HashSet<String>) -> bool {
        let strays = |members: &ClassMembers| {
            members.computed.contains(&Kind::Property)
                || members.declared.iter().any(|(kind, _)| *kind == Kind::Property)
                || members
                    .accessed
                    .iter()
                    .any(|(kind, name)| *kind == Kind::Property && !property_names.contains(name))
        };
        self.walk_traits(class_fqn, &strays) == (false, true)
    }

    fn walk_traits(&self, class_fqn: &str, matches: &dyn Fn(&ClassMembers) -> bool) -> (bool, bool) {
        let Some(members) = self.lookup(class_fqn) else {
            return (false, false);
        };
        let mut seen = HashSet::new();
        let mut pending: VecDeque<String> = members.traits.iter().cloned().collect();
        while let Some(trait_fqn) = pending.pop_front() {
            if !seen.insert(trait_fqn.clone()) {
                continue;
            }
            let Some(trait_members) = self.lookup(&trait_fqn) else {
                return (false, false);
            };
            if matches(trait_members) {
                return (true, true);
            }
            pending.extend(trait_members.traits.iter().cloned());
        }
        (false, true)
    }

    /// Whether class_fqn or a class below it - or a trait such a class uses -
    /// calls the method on itself or through a named receiver, and whether
    /// every such class and trait was resolvable.
    pub fn descendant_calls(&self, class_fqn: &str, method_name: &str) -> (bool, bool) {
        let lowered = method_name.to_lowercase();
        let calls_method = |members: &ClassMembers| {
            members.reaches(Kind::Method, method_name) || members.static_called.contains(&lowered)
        };
        let mut seen = HashSet::from([class_fqn.to_lowercase()]);
        let mut pending = VecDeque::from([class_fqn.to_string()]);
        while let Some(current_fqn) = pending.pop_front() {
            let Some(members) = self.lookup(&current_fqn) else {
                return (false, false);
            };
            if calls_method(members) {
                return (true, true);
            }
            let (called, resolvable) = self.walk_traits(&current_fqn, &calls_method);
            if called || !resolvable {
                return (called, resolvable);
            }
            for (child_fqn, child_members) in &self.classes {
                if seen.contains(&child_fqn.to_lowercase()) || !child_members.parent.eq_ignore_ascii_case(&current_fqn)
                {
                    continue;
                }
                seen.insert(child_fqn.to_lowercase());
                pending.push_back(child_fqn.clone());
            }
        }
        (false, true)
    }

    /// Folds in a collector of files that come after the ones collected here: the first declaration is kept, marked
    /// ambiguous when declared again.
    pub fn merge(&mut self, other: Collector) {
        for (class_fqn, members) in other.classes {
            match self.classes.get_mut(&class_fqn) {
                Some(existing) => existing.ambiguous = true,
                None => {
                    self.classes.insert(class_fqn, members);
                }
            }
        }
    }

    fn lookup(&self, class_fqn: &str) -> Option<&ClassMembers> {
        match self.classes.get(class_fqn) {
            Some(members) => (!members.ambiguous).then_some(members),
            None => self.vendor.as_ref()?.class(class_fqn),
        }
    }

    fn record(&mut self, class_fqn: &str, parent_fqn: &str, stmts: &[Node<'_>]) {
        if let Some(existing) = self.classes.get_mut(class_fqn) {
            existing.ambiguous = true;
            return;
        }
        let mut members = ClassMembers {
            parent: parent_fqn.to_string(),
            ..Default::default()
        };
        for stmt in stmts {
            match stmt {
                Node::StmtTraitUse(trait_use) => {
                    for trait_name in trait_use.traits.iter().flatten() {
                        if let Some(trait_fqn) = resolved_name(trait_name) {
                            members.traits.push(trait_fqn.to_string());
                        }
                    }
                    // `use SomeTrait { run as start; }` declares start
                    for adaptation in trait_use.adaptations.iter().flatten() {
                        if let Node::StmtTraitUseAlias(alias) = adaptation
                            && let Some(alias_name) = identifier_name(alias.alias.as_ref())
                        {
                            members.declared.insert(new_member(Kind::Method, alias_name));
                        }
                    }
                }
                Node::StmtClassMethod(method) => {
                    if let Some(method_name) = identifier_name(method.name.as_ref()) {
                        members.declared.insert(new_member(Kind::Method, method_name));
                        if method_name.eq_ignore_ascii_case("__construct") {
                            record_promoted(&mut members, method.params.as_deref().unwrap_or_default());
                        }
                    }
                }
                Node::StmtClassConstList(constants) => {
                    for constant in constants.consts.iter().flatten() {
                        if let Node::StmtConstant(declared) = constant
                            && let Some(constant_name) = identifier_name(declared.name.as_ref())
                        {
                            members.declared.insert(new_member(Kind::Constant, constant_name));
                        }
                    }
                }
                Node::StmtPropertyList(properties) => {
                    for property in properties.props.iter().flatten() {
                        if let Node::StmtProperty(declared) = property
                            && let Some(property_name) = declared.var.as_ref().and_then(variable_name)
                        {
                            members.declared.insert(new_member(Kind::Property, property_name));
                        }
                    }
                }
                _ => {}
            }
            inspect(stmt, &mut |node| {
                record_access(&mut members, node);
                true
            });
        }
        self.classes.insert(class_fqn.to_string(), members);
    }
}

/// Records a member a body reaches on `$this`, `self` or `static`, or a property on another object.
fn record_access(members: &mut ClassMembers, node: &Node<'_>) {
    match node {
        Node::ExprPropertyFetch(fetch) if is_this_variable(fetch.var.as_ref()) => {
            record_name(members, Kind::Property, fetch.prop.as_ref())
        }
        Node::ExprNullsafePropertyFetch(fetch) if is_this_variable(fetch.var.as_ref()) => {
            record_name(members, Kind::Property, fetch.prop.as_ref())
        }
        Node::ExprPropertyFetch(fetch) => record_object_property(members, fetch.prop.as_ref()),
        Node::ExprNullsafePropertyFetch(fetch) => record_object_property(members, fetch.prop.as_ref()),
        // a static property reached through a class name may be a subclass's,
        // e.g. an ancestor writing Child::$value, so it counts too
        Node::ExprStaticPropertyFetch(fetch) => match fetch.prop.as_ref().and_then(variable_name) {
            Some(property_name) => {
                members.accessed.insert(new_member(Kind::Property, property_name));
            }
            None => {
                members.computed.insert(Kind::Property);
            }
        },
        Node::ExprMethodCall(call) if is_this_variable(call.var.as_ref()) => {
            record_name(members, Kind::Method, call.method.as_ref())
        }
        Node::ExprNullsafeMethodCall(call) if is_this_variable(call.var.as_ref()) => {
            record_name(members, Kind::Method, call.method.as_ref())
        }
        Node::ExprStaticCall(call) => {
            if is_self_or_static(call.class.as_ref()) {
                record_name(members, Kind::Method, call.call.as_ref());
            } else if let Some(method_name) = identifier_name(call.call.as_ref()) {
                members.static_called.insert(method_name.to_lowercase());
            }
        }
        Node::ExprClassConstFetch(fetch)
            if is_self_or_static(fetch.class.as_ref()) || is_this_variable(fetch.class.as_ref()) =>
        {
            record_name(members, Kind::Constant, fetch.r#const.as_ref())
        }
        _ => {}
    }
}

fn record_object_property(members: &mut ClassMembers, name_node: Option<&Node<'_>>) {
    if let Some(property_name) = identifier_name(name_node) {
        members.object_properties.insert(property_name.to_string());
    }
}

fn record_name(members: &mut ClassMembers, kind: Kind, name_node: Option<&Node<'_>>) {
    match identifier_name(name_node) {
        Some(member_name) => {
            members.accessed.insert(new_member(kind, member_name));
        }
        None => {
            members.computed.insert(kind);
        }
    }
}

/// Records the properties a constructor promotes as declared.
fn record_promoted(members: &mut ClassMembers, params: &[Node<'_>]) {
    for param in params {
        if let Node::Parameter(parameter) = param
            && parameter
                .modifiers
                .as_ref()
                .is_some_and(|modifiers| !modifiers.is_empty())
            && let Some(property_name) = parameter.var.as_ref().and_then(variable_name)
        {
            members.declared.insert(new_member(Kind::Property, property_name));
        }
    }
}

/// Lowercases a method name, since PHP method names are case-insensitive while
/// property names are not.
fn new_member(kind: Kind, member_name: &str) -> Member {
    if kind == Kind::Method {
        return (kind, member_name.to_lowercase());
    }
    (kind, member_name.to_string())
}

fn is_this_variable(node: Option<&Node<'_>>) -> bool {
    matches!(node, Some(Node::ExprVariable(variable)) if identifier_name(variable.name.as_ref()) == Some("$this"))
}

/// Matches the `self` and `static` receivers; `self` parses as a Name,
/// `static` as an Identifier.
fn is_self_or_static(node: Option<&Node<'_>>) -> bool {
    let is_receiver = |receiver: &str| receiver.eq_ignore_ascii_case("self") || receiver.eq_ignore_ascii_case("static");
    if let Some(receiver) = identifier_name(node) {
        return is_receiver(receiver);
    }
    let Some(Node::Name(name)) = node else {
        return false;
    };
    match name.parts.as_deref() {
        Some([Node::NamePart(part)]) => is_receiver(text(part.value)),
        _ => false,
    }
}

/// A variable's name without its `$`.
fn variable_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    let Node::ExprVariable(variable) = node else {
        return None;
    };
    let name = identifier_name(variable.name.as_ref())?;
    Some(name.strip_prefix('$').unwrap_or(name))
}
