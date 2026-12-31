//! Records project-wide what a class declares about itself - its parent and
//! method signatures - as a snapshot that does not hold on to the AST. Names
//! are compared lowercased, the way PHP compares class and method names.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use php_parser::ast::{
    ExprFunctionCall, Node, StmtClass, StmtClassMethod, StmtEnum, StmtFunction, StmtInterface, StmtTrait,
};
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use crate::docclass::{ClassHierarchy, Imports};
use crate::funccall::single_name_part;
use crate::nativeclass;
use crate::nodeutil::{has_modifier_in, identifier_name, name_text, text};
use crate::nodewalk::inspect;
use crate::phpstring;

mod abstractmethods;
mod doctypes;
mod hierarchy;
mod requireextends;
pub mod vendor;

use doctypes::{
    extends_arguments, function_raw_doc_return_type, record_doc_return, record_promoted_var_types,
    record_property_doc_types, record_property_var_types, template_types,
};

/// Which kind of constant value a literal holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LiteralKind {
    /// A value whose exact identity the collector cannot tell.
    #[default]
    NotLiteral,
    Int,
    String,
    Bool,
    Null,
    EmptyArray,
}

/// A constant value normalised so two literals are `===` equal exactly when
/// their kinds and values are equal.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Literal {
    pub kind: LiteralKind,
    pub value: String,
}

impl Literal {
    fn new(kind: LiteralKind, value: &str) -> Self {
        Literal {
            kind,
            value: value.to_string(),
        }
    }

    /// Whether two literals are `===` equal.
    pub fn identical(&self, other: &Literal) -> bool {
        self.kind != LiteralKind::NotLiteral && self.kind == other.kind && self.value == other.value
    }
}

/// A method parameter as declared.
#[derive(Debug, Clone, Default)]
pub struct Parameter {
    pub name: String,
    pub r#type: Type,
    pub by_reference: bool,
    pub variadic: bool,
    pub has_default: bool,
    pub default: Literal,
    /// The default as written, when it is a literal, a float or an array of such, so it reads the same in any
    /// file; empty otherwise.
    pub default_source: String,
    /// The `@param` type of a parameter without a native type, union members fully qualified and generics
    /// dropped; empty otherwise.
    pub doc_type: String,
    /// The `@param` type as the flow pass reads it, generics kept and class names fully qualified; empty when
    /// absent or unreadable.
    pub flow_doc_type: String,
    /// The modifiers of a promoted parameter, lower case and space separated; empty otherwise.
    pub modifiers: String,
}

/// A declared type as normalised text. A type naming self or parent means a
/// different class in each declaration, so it is not comparable.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Type {
    pub text: String,
    pub comparable: bool,
    /// The type as written with class names fully qualified; empty when absent
    /// or naming self or parent.
    pub source: String,
}

impl Type {
    /// Whether two declared types are textually the same, both absent counting
    /// as equal.
    pub fn equal(&self, other: &Type) -> bool {
        self.comparable && other.comparable && self.text == other.text
    }
}

/// A method signature as declared.
#[derive(Debug, Clone, Default)]
pub struct Method {
    pub name: String,
    pub visibility: String,
    pub is_static: bool,
    pub is_abstract: bool,
    pub is_final: bool,
    pub by_reference_return: bool,
    pub has_attributes: bool,
    /// Set when the body can see how many arguments it got, through
    /// func_get_args() and friends.
    pub reads_arguments: bool,
    pub return_type: Type,
    pub params: Vec<Parameter>,
    /// The method's doc comment, kept only when it documents a `callable(` or
    /// `Closure(` signature.
    pub callable_doc: String,
    /// Set for a return type of `self` alone.
    pub returns_self: bool,
    /// Set when the method or its class is tagged `@no-named-arguments`.
    pub no_named_arguments: bool,
    /// The `@return` type, union members fully qualified and generics dropped;
    /// empty when absent or unreadable.
    pub doc_return_type: String,
    /// The item class of a `@return Item[]`, fully qualified; empty otherwise.
    pub doc_return_item_type: String,
    /// The native type every item of the array the method documents fits, e.g. `string` of `class-string[]`; classes
    /// with a leading backslash, empty when unknown.
    pub doc_return_array_items: String,
    /// The native type of the keys of the array documented so, `int` of a list; empty for any key or none known.
    pub doc_return_array_keys: String,
    /// Set when that array is a `non-empty-array` or `non-empty-list`.
    pub doc_return_non_empty: bool,
    /// For a function, the `@phpstan-return`, `@psalm-return` or `@return`
    /// type as written, generics and shapes kept; empty when absent.
    pub raw_doc_return_type: String,
    /// By parameter position, the (class, constant) pair of each default
    /// fetching a constant of a named class, as in `Formatter::NAME`.
    pub default_constants: HashMap<usize, (String, String)>,
    /// The position of the parameter typed `class-string<T>` for a `@template T`
    /// the method returns as `@return T`, so a `Foo::class` argument makes it return a Foo.
    pub class_string_param: Option<usize>,
    /// The positions of the parameters the body reads as an array, as `$callback[0]` or `[$object, $name] = $callback`.
    pub params_read_as_array: HashSet<usize>,
    /// The parameters passed as they are to a method of the same class: position, method name, position there.
    pub params_passed_on: Vec<(usize, String, usize)>,
    /// Set when the docblock says `@return void` or `@phpstan-impure`.
    pub documents_side_effects: bool,
    /// Set when the `@return` type names a `@template` of the method or its class-like.
    pub returns_template: bool,
    /// The array the `@return` type gives in terms of the method's own templates, where it names one.
    pub doc_return_templated: Option<TemplatedReturn>,
}

/// An array a method's `@return` documents in terms of its own templates, as the flow pass reads it: each template
/// a class `\Name`.
#[derive(Debug, Clone, Default)]
pub struct TemplatedReturn {
    /// The type returned, or the one returned when the parameter a `($name is null ? A : B)` checks is not null.
    pub returned: String,
    /// The position of the parameter that conditional checks, with the type returned when it is null.
    pub when_null: Option<(usize, String)>,
    /// Each template: its name, the position of the parameter documented `class-string<T>`, and its bound, empty for
    /// mixed.
    pub templates: Vec<(String, Option<usize>, String)>,
    /// Each template a parameter documented `Closure(A, B): T` returns: its name, the position of that parameter and
    /// the types the closure takes.
    pub callbacks: Vec<(String, usize, Vec<String>)>,
}

/// A method as an ancestor declares it, with the lowercased fully qualified
/// name of that ancestor.
#[derive(Debug)]
pub struct AncestorMethod<'c> {
    pub class_name: String,
    pub method: &'c Method,
}

#[derive(Debug, Default)]
struct Class {
    /// The name as declared, and the file of a class collected with one.
    name: String,
    file: Option<PathBuf>,
    parent: String,
    interfaces: Vec<String>,
    is_interface: bool,
    is_final: bool,
    is_readonly: bool,
    is_attribute: bool,
    /// The flags of the #[Attribute] marker, none when they are not a literal combination of Attribute constants.
    attribute_flags: Option<u32>,
    is_abstract: bool,
    /// Set when the docblock maps the class as a Doctrine entity or document.
    entity_document: bool,
    uses_traits: bool,
    /// The traits the class uses, lowercased.
    traits: Vec<String>,
    /// Set when a `use` of traits renames or picks their methods.
    adapts_traits: bool,
    /// The classes an interface's `@phpstan-require-extends` tags name, lowercased; empty for a tag that does not
    /// name one class.
    require_extends: Vec<String>,
    /// The `@var` type of each property declared without a native type.
    property_doc_types: HashMap<String, String>,
    /// The `@var` type of each non-static property without hooks, as the flow pass reads it.
    property_var_types: HashMap<String, String>,
    /// The `@var` type of each property of [`Self::property_var_types`] naming a template, the template kept as
    /// `\Name`.
    property_var_generics: HashMap<String, String>,
    /// The `@template` names of the docblock, in order, with their bounds, none for one the flow pass cannot read.
    templates: Vec<(String, Option<String>)>,
    /// The types the `@extends` tag gives the parent's templates, in order, the class's own templates kept as
    /// `\Name`; none for one the flow pass cannot read.
    extends_arguments: Vec<Option<String>>,
    ambiguous: bool,
    methods: HashMap<String, Method>,
    /// Declared type of each property without hooks, keyed by name without
    /// `$`, a static one prefixed with `::`.
    properties: HashMap<String, Type>,
    /// Declared type of each non-static property with hooks, keyed by name without `$`
    hooked_properties: HashMap<String, Type>,
    /// The private ones of both, which a subclass does not see
    private_properties: HashSet<String>,
    /// The properties set from the start: by a default value or by constructor promotion
    initialized: HashSet<String>,
    /// The names of the constants declared final here
    final_constants: HashSet<String>,
    /// The names of the constants declared here
    constants: HashSet<String>,
    /// What each constant declared here holds, by name
    class_constants: HashMap<String, ClassConstant>,
    /// The method names of the class docblock's `@method` tags, as written
    method_tags: Vec<String>,
    /// The classes the class docblock's `@mixin` tags name, normalized
    mixins: Vec<String>,
}

/// Constants fetching one another followed before giving up.
const MAX_FETCHED_CONSTANTS: usize = 8;

/// What a class constant declares, for a rule that writes its value out
/// elsewhere.
#[derive(Debug, Clone, Default)]
pub struct ClassConstant {
    pub visibility: String,
    /// When the value is a list of plain unkeyed values, each one printed to
    /// read the same from any namespace: a literal, a constant fetch as
    /// written, or a class constant fetch with its class fully qualified.
    /// Empty for any other value.
    pub items: Vec<String>,
    /// The class constants the items fetch, as (class, constant) pairs.
    pub class_references: Vec<(String, String)>,
    /// For each constant an item fetches by a bare name, the namespaced
    /// constant the name reaches first.
    pub unqualified_constants: Vec<String>,
    /// The value as written when it is a literal, as
    /// [`Parameter::default_source`] renders it; empty otherwise.
    pub value_source: String,
    /// Set when the constant is typed `int` or holds an int literal.
    pub is_int: bool,
    /// The native type, else the type of the literal value, e.g. `int` of `0`; empty when it cannot be told.
    pub type_name: String,
    /// The type PHPStan reads the value as, `true`, `false` and `null` apart; empty when it cannot be told.
    pub value_type: &'static str,
    /// Whether the value is a string PHP never reads as a number, as `'text'` or `Foo::class`.
    pub is_non_numeric_string: bool,
    /// The class and the name of the constant the value fetches, as in `const A = Foo::B`.
    fetched: Option<(String, String)>,
}

/// What an enum declares.
#[derive(Debug, Clone, Default)]
pub struct Enum {
    /// The type the cases are backed by, `int` or `string`; empty for a pure enum.
    pub backing: String,
    /// The names of the cases.
    pub cases: HashSet<String>,
}

/// What a global or namespaced constant holds.
#[derive(Debug, Clone, Copy)]
pub struct ConstantScalar {
    /// `int`, `float` or `string`
    pub type_name: &'static str,
    /// Whether it is the int 0
    pub is_zero: bool,
    /// Whether it is a string PHP never reads as a number
    pub is_non_numeric_string: bool,
}

/// The declarations of every collected file.
#[derive(Debug, Default)]
pub struct Collector {
    classes: HashMap<String, Class>,
    /// trait name -> declaration count
    traits: HashMap<String, usize>,
    /// trait name -> the properties it declares or writes, None when unknown
    trait_properties: HashMap<String, Option<HashSet<String>>>,
    /// function name -> its signature, None when declared twice or unreadable
    functions: HashMap<String, Option<Method>>,
    /// trait name -> its methods, None for a trait declared twice
    trait_methods: HashMap<String, Option<HashMap<String, Method>>>,
    /// trait name -> the declared type of each property, keyed as [`Class::properties`]; None for a trait declared
    /// twice, using another trait or declaring a property with hooks
    trait_property_types: HashMap<String, Option<HashMap<String, Type>>>,
    /// trait name -> the constants it declares and the traits it uses; None for a trait declared twice
    trait_constants: HashMap<String, Option<TraitConstants>>,
    /// The namespaced constants declared with `const`, normalized
    namespaced_constants: HashSet<String>,
    /// constant name as declared -> the scalar `const` gives it, None when declared twice with
    /// different types, by `define()` or with another value
    constant_scalars: HashMap<String, Option<ConstantScalar>>,
    /// The names of the properties some `unset()` removes from an object, in any collected file
    unset_properties: HashSet<String>,
    /// enum name, normalized -> its declaration, None for an enum declared twice
    enums: HashMap<String, Option<Enum>>,
    /// The classes Composer autoloads, read on demand when a class is not collected
    vendor: Option<vendor::Vendor>,
}

impl Collector {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records every class, interface and trait declared under root, reading
    /// the fully qualified names the namespace resolver stored on the nodes.
    pub fn collect(&mut self, root: &Node<'_>) {
        self.collect_from(None, root);
    }

    /// Like [`Collector::collect`], recording the file each class is declared in.
    pub fn collect_file(&mut self, path: &Path, root: &Node<'_>) {
        self.collect_from(Some(path), root);
    }

    /// Reads the classes the project does not declare from the files Composer autoloads under
    /// project_root/vendor, on demand. Nothing changes without its autoload maps.
    pub fn autoload_vendor(&mut self, project_root: &Path) {
        self.vendor = vendor::Vendor::read(project_root);
    }

    /// The class or interface by lowercased name: collected, else autoloaded, else one of the known vendor stubs.
    fn class(&self, key: &str) -> Option<&Class> {
        self.classes
            .get(key)
            .or_else(|| self.vendor.as_ref()?.class(key))
            .or_else(|| vendor::stub_class(key).filter(|_| !nativeclass::exists(key)))
    }

    /// Like [`Collector::class`], also a native interface the stubs declare, for what is above a class.
    fn ancestor_class(&self, key: &str) -> Option<&Class> {
        self.class(key).or_else(|| vendor::stub_class(key))
    }

    /// Folds in a collector of files that come after the ones collected here, as if collected here.
    pub fn merge(&mut self, other: Collector) {
        for (name, declared) in other.classes {
            match self.classes.entry(name) {
                Entry::Occupied(mut existing) => {
                    existing.insert(Class {
                        ambiguous: true,
                        ..Class::default()
                    });
                }
                Entry::Vacant(slot) => {
                    slot.insert(declared);
                }
            }
        }
        for (name, count) in other.traits {
            *self.traits.entry(name).or_default() += count;
        }
        self.trait_properties.extend(other.trait_properties);
        for (name, function) in other.functions {
            match self.functions.entry(name) {
                Entry::Occupied(mut declared) => {
                    declared.insert(None);
                }
                Entry::Vacant(slot) => {
                    slot.insert(function);
                }
            }
        }
        for (name, methods) in other.trait_methods {
            match self.trait_methods.entry(name) {
                Entry::Occupied(mut declared) => {
                    declared.insert(None);
                }
                Entry::Vacant(slot) => {
                    slot.insert(methods);
                }
            }
        }
        for (name, properties) in other.trait_property_types {
            match self.trait_property_types.entry(name) {
                Entry::Occupied(mut declared) => {
                    declared.insert(None);
                }
                Entry::Vacant(slot) => {
                    slot.insert(properties);
                }
            }
        }
        for (name, constants) in other.trait_constants {
            match self.trait_constants.entry(name) {
                Entry::Occupied(mut declared) => {
                    declared.insert(None);
                }
                Entry::Vacant(slot) => {
                    slot.insert(constants);
                }
            }
        }
        self.namespaced_constants.extend(other.namespaced_constants);
        self.unset_properties.extend(other.unset_properties);
        for (name, declared) in other.enums {
            match self.enums.entry(name) {
                Entry::Occupied(mut existing) => {
                    existing.insert(None);
                }
                Entry::Vacant(slot) => {
                    slot.insert(declared);
                }
            }
        }
        for (name, scalar) in other.constant_scalars {
            self.record_constant(&name, scalar);
        }
    }

    fn collect_from(&mut self, path: Option<&Path>, root: &Node<'_>) {
        let imports = crate::docclass::collect(root);
        inspect(root, &mut |node| {
            match node {
                Node::StmtClass(class) => self.collect_class(class, &imports, path),
                Node::StmtInterface(interface) => self.collect_interface(interface, &imports),
                Node::StmtEnum(declaration) => self.collect_enum(declaration),
                Node::StmtFunction(function) => self.collect_function(function),
                Node::StmtConstList(list) => {
                    for constant in list.consts.iter().flatten() {
                        if let Node::StmtConstant(constant) = constant
                            && let Some(name) = attributes_resolved_name(&constant.attributes)
                        {
                            self.namespaced_constants.insert(normalize(name));
                            self.record_constant(name, constant_scalar(constant.expr.as_ref()));
                        }
                    }
                }
                Node::ExprFunctionCall(call) => {
                    if let Some(name) = defined_constant(call) {
                        self.record_constant(&name, None);
                    }
                }
                Node::StmtUnset(unset) => {
                    for variable in unset.vars.iter().flatten() {
                        if let Node::ExprPropertyFetch(fetch) = variable
                            && let Some(name) = identifier_name(fetch.prop.as_ref())
                        {
                            self.unset_properties.insert(name.to_string());
                        }
                    }
                }
                Node::StmtTrait(declaration) => {
                    if let Some(name) = attributes_resolved_name(&declaration.attributes) {
                        *self.traits.entry(normalize(name)).or_default() += 1;
                        self.trait_properties
                            .insert(normalize(name), trait_touched_properties(declaration));
                        self.record_trait_methods(normalize(name), declaration, &imports);
                        self.record_trait_property_types(normalize(name), declaration);
                        self.record_trait_constants(normalize(name), declaration);
                    }
                }
                _ => {}
            }
            true
        });
        self.collect_param_doc_types(root);
    }

    /// Fills the `@param` types of the method parameters without a native type, for the classes and interfaces
    /// declared under root.
    fn collect_param_doc_types(&mut self, root: &Node<'_>) {
        let mut imports = None;
        inspect(root, &mut |node| {
            let (attributes, statements) = match node {
                Node::StmtClass(class) => (&class.attributes, &class.stmts),
                Node::StmtInterface(interface) => (&interface.attributes, &interface.stmts),
                _ => return true,
            };
            let Some(declared) =
                attributes_resolved_name(attributes).and_then(|name| self.classes.get_mut(&normalize(name)))
            else {
                return true;
            };
            for statement in statements.iter().flatten() {
                let Node::StmtClassMethod(method) = statement else {
                    continue;
                };
                let Some(signature) = identifier_name(method.name.as_ref())
                    .and_then(|name| declared.methods.get_mut(&name.to_lowercase()))
                else {
                    continue;
                };
                let Some((_, doc)) = crate::docblock::doc_comment(crate::docblock::method_leading_token(method)) else {
                    continue;
                };
                let imports = imports.get_or_insert_with(|| crate::docclass::collect(root));
                let resolve = |name: &str| match name.strip_prefix('\\') {
                    Some(rest) => rest.to_string(),
                    None => imports.resolve(name).unwrap_or_else(|| name.to_string()),
                };
                let doc_texts = param_doc_texts(doc);
                // PHPStan reads a template of the method as its bound
                let templates = doctypes::template_bounds(doc);
                for parameter in signature.params.iter_mut() {
                    let Some(type_text) = doc_texts.get(parameter.name.as_str()) else {
                        continue;
                    };
                    if parameter.r#type.text.is_empty() {
                        parameter.doc_type = resolve_doc_type(type_text, imports).unwrap_or_default();
                    }
                    parameter.flow_doc_type = doctypes::bound_templates(type_text, &templates)
                        .and_then(|type_text| crate::flow::Type::parse_doc(&type_text, &resolve))
                        .map(|documented| documented.members().join("|"))
                        .unwrap_or_default();
                }
            }
            true
        });
    }

    /// Whether an `unset()` in any collected file removes a property of this name from an object.
    pub fn unsets_property(&self, property_name: &str) -> bool {
        self.unset_properties.contains(property_name)
    }

    /// The name a class-like is declared with, a vendor one too; None when it is unknown or declared twice.
    pub fn declared_name(&self, class_fqn: &str) -> Option<&str> {
        let declared = self.class(&normalize(class_fqn))?;
        (!declared.ambiguous).then_some(declared.name.as_str())
    }

    /// The name a class is declared with and the file it was collected from; None when the class is not
    /// collected, declared twice or collected without a file.
    pub fn class_file(&self, class_fqn: &str) -> Option<(&str, &Path)> {
        let declared = self.class(&normalize(class_fqn))?;
        if declared.ambiguous {
            return None;
        }
        Some((&declared.name, declared.file.as_deref()?))
    }

    /// The signature of a function declared once, by fully qualified name.
    pub fn function(&self, function_fqn: &str) -> Option<&Method> {
        self.functions.get(&normalize(function_fqn))?.as_ref()
    }

    /// The project function a called name reaches, as PHP resolves it: the namespaced function, else the global one
    /// of an unqualified name. None for a native function.
    pub fn called_function(&self, name: &Node<'_>) -> Option<&Method> {
        let resolved = resolved_name(name)?;
        let resolved = resolved.strip_prefix('\\').unwrap_or(resolved);
        let target = if self.functions.contains_key(&normalize(resolved)) {
            resolved
        } else {
            let Node::Name(name) = name else {
                return None;
            };
            let [Node::NamePart(part)] = name.parts.as_deref().unwrap_or_default() else {
                return None;
            };
            text(part.value)
        };
        if !target.contains('\\') && crate::nativefunction::lookup(target).is_some() {
            return None;
        }
        self.function(target)
    }

    /// A declared type with each class member another class member of the union is an ancestor of left out, as
    /// PHPStan joins them: `\Base|\Child` is `\Base`, and `\Base|\Child|null` is `?\Base`, as Rector prints it.
    pub fn absorb_subtypes(&self, source: &str) -> String {
        if source.contains(['(', '&', '?']) {
            return source.to_string();
        }
        let members: Vec<&str> = source.split('|').collect();
        let classes: Vec<&str> = members
            .iter()
            .copied()
            .filter(|member| member.starts_with('\\'))
            .collect();
        let kept: Vec<&str> = members
            .iter()
            .copied()
            .filter(|member| {
                !member.starts_with('\\')
                    || !classes
                        .iter()
                        .any(|other| !other.eq_ignore_ascii_case(member) && self.is_subtype_of(member, other))
            })
            .collect();
        match kept[..] {
            [class, null] | [null, class]
                if kept.len() < members.len() && class.starts_with('\\') && null.eq_ignore_ascii_case("null") =>
            {
                format!("?{class}")
            }
            _ => kept.join("|"),
        }
    }

    fn collect_function(&mut self, node: &StmtFunction<'_>) {
        let Some(name) = attributes_resolved_name(&node.attributes) else {
            return;
        };
        let slot = match self.functions.entry(normalize(name)) {
            Entry::Occupied(mut declared) => {
                declared.insert(None);
                return;
            }
            Entry::Vacant(slot) => slot,
        };
        let function = identifier_name(node.name.as_ref()).and_then(|function_name| {
            Some(Method {
                name: function_name.to_string(),
                visibility: "public".to_string(),
                by_reference_return: node.ampersand_tkn.is_some(),
                return_type: type_of(node.return_type.as_ref()),
                params: parameters(node.params.as_deref().unwrap_or_default())?,
                raw_doc_return_type: function_raw_doc_return_type(node),
                ..Method::default()
            })
        });
        slot.insert(function);
    }

    /// The method a `parent::name()` call inside the class reaches: the first
    /// declaration walking up from the class's parent. None when a class on the
    /// way is unknown, declared twice or uses a trait, or when no class
    /// declares it. PHP's own exception classes are known by their constructor.
    /// The built-in class a call of the method on an instance of the class reaches: the class itself when not
    /// collected, else its first ancestor that is not, when no collected class on the way declares the method.
    pub fn builtin_method_owner(&self, class_fqn: &str, method_name: &str) -> Option<String> {
        let method_key = method_name.to_lowercase();
        let mut name = normalize(class_fqn);
        let mut seen = HashSet::new();
        loop {
            if !seen.insert(name.clone()) {
                return None;
            }
            let Some(declaration) = self.class(&name) else {
                return Some(name);
            };
            if declaration.ambiguous || declaration.uses_traits || declaration.methods.contains_key(&method_key) {
                return None;
            }
            if declaration.parent.is_empty() {
                return None;
            }
            name = declaration.parent.clone();
        }
    }

    pub fn parent_method(&self, class_fqn: &str, method_name: &str) -> Option<&Method> {
        let current = self.class(&normalize(class_fqn))?;
        if current.ambiguous || current.is_interface {
            return None;
        }
        let method_key = method_name.to_lowercase();
        let mut seen = HashSet::new();
        let mut name = current.parent.as_str();
        while !name.is_empty() {
            if !seen.insert(name) {
                return None;
            }
            let Some(declaration) = self.class(name) else {
                return builtin_method(name, &method_key);
            };
            if declaration.ambiguous || declaration.is_interface {
                return None;
            }
            // its own method wins over one of its traits
            if let Some(method) = declaration.methods.get(&method_key) {
                return Some(method);
            }
            if declaration.uses_traits && !self.traits_lack_method(declaration, &method_key) {
                return None;
            }
            name = &declaration.parent;
        }
        None
    }

    /// The parent class declaring the method a call inside the class reaches, by its name as declared, with the
    /// method. None when the class or a trait of it declares the method, or one on the way is unknown.
    pub fn inherited_method(&self, class_fqn: &str, method_name: &str) -> Option<(&str, &Method)> {
        let current = self.class(&normalize(class_fqn))?;
        let method_key = method_name.to_lowercase();
        if current.ambiguous || current.is_interface || current.methods.contains_key(&method_key) {
            return None;
        }
        if current.uses_traits && current.traits.is_empty() {
            return None;
        }
        for trait_name in &current.traits {
            if self.trait_methods.get(trait_name)?.as_ref()?.contains_key(&method_key) {
                return None;
            }
        }
        let mut seen = HashSet::new();
        let mut name = current.parent.as_str();
        while !name.is_empty() && seen.insert(name) {
            let declaration = self.class(name)?;
            if declaration.ambiguous || declaration.is_interface {
                return None;
            }
            if let Some(method) = declaration.methods.get(&method_key) {
                return Some((&declaration.name, method));
            }
            if declaration.uses_traits {
                return None;
            }
            name = &declaration.parent;
        }
        None
    }

    /// Whether the class or a parent of it declares the method. None when one is unknown or uses a trait, which may
    /// bring the method in.
    pub fn declares_or_inherits_method(&self, class_fqn: &str, method_name: &str) -> Option<bool> {
        let method_key = method_name.to_lowercase();
        let mut seen = HashSet::new();
        let mut name = normalize(class_fqn);
        while !name.is_empty() && seen.insert(name.clone()) {
            let Some(declaration) = self.class(&name) else {
                return nativeclass::exists(&name).then(|| nativeclass::lookup_method(&name, method_name).is_some());
            };
            if declaration.ambiguous {
                return None;
            }
            if declaration.methods.contains_key(&method_key) {
                return Some(true);
            }
            if declaration.uses_traits {
                return None;
            }
            name.clone_from(&declaration.parent);
        }
        Some(false)
    }

    /// The method a `$this->name()` call inside the class reaches: its own
    /// declaration, or else the one [`Collector::parent_method`] finds.
    pub fn method(&self, class_fqn: &str, method_name: &str) -> Option<&Method> {
        let current = self.class(&normalize(class_fqn))?;
        if current.ambiguous || current.is_interface {
            return None;
        }
        if let Some(method) = current.methods.get(&method_name.to_lowercase()) {
            return Some(method);
        }
        self.parent_method(class_fqn, method_name)
    }

    /// The method a call on an object of the interface reaches: its own declaration, else the one of the
    /// interfaces it extends, when every one declaring it agrees on the return type. None when an interface on the
    /// way is unknown or declared twice.
    pub fn object_interface_method(&self, interface_fqn: &str, method_name: &str) -> Option<&Method> {
        let method_key = method_name.to_lowercase();
        let mut found: Option<&Method> = None;
        let mut queue = vec![normalize(interface_fqn)];
        let mut seen = HashSet::new();
        while let Some(name) = queue.pop() {
            if !seen.insert(name.clone()) {
                continue;
            }
            let current = self.class(&name)?;
            if current.ambiguous || !current.is_interface {
                return None;
            }
            match current.methods.get(&method_key) {
                Some(method) => {
                    if found.is_some_and(|known| known.return_type.source != method.return_type.source) {
                        return None;
                    }
                    found.get_or_insert(method);
                }
                None => queue.extend(current.interfaces.iter().cloned()),
            }
        }
        found
    }

    /// The method a call on an instance of the class or interface reaches: its
    /// own declaration, else for a class the first one walking up its parents,
    /// for an interface the one of the interfaces it extends, as
    /// [`Collector::object_interface_method`] finds it.
    /// None when a class or a trait on the way is unknown or declared twice, or
    /// when nothing declares it.
    pub fn declared_method(&self, class_fqn: &str, method_name: &str) -> Option<&Method> {
        let current = self.class(&normalize(class_fqn))?;
        if current.ambiguous {
            return None;
        }
        if let Some(method) = current.methods.get(&method_name.to_lowercase()) {
            return Some(method);
        }
        if current.is_interface {
            return self.object_interface_method(class_fqn, method_name);
        }
        // a trait's method wins over the parent's
        if current.uses_traits
            && let Some(method) = self.used_trait_method(current, &method_name.to_lowercase())?
        {
            return Some(method);
        }
        self.parent_method(class_fqn, method_name)
            .or_else(|| self.parent_trait_method(current, &method_name.to_lowercase()))
    }

    /// The method a trait of the nearest parent class declaring it brings in; None when a class on the way is unknown
    /// or declared twice, or the method is private.
    fn parent_trait_method(&self, class: &Class, method_key: &str) -> Option<&Method> {
        let mut seen = HashSet::new();
        let mut parent = class.parent.as_str();
        while !parent.is_empty() && seen.insert(parent) {
            let declaration = self.class(parent).filter(|class| !class.ambiguous)?;
            if declaration.methods.contains_key(method_key) {
                return None;
            }
            if declaration.uses_traits
                && let Some(method) = self.used_trait_method(declaration, method_key)?
            {
                return (method.visibility != "private").then_some(method);
            }
            parent = &declaration.parent;
        }
        None
    }

    /// Whether the class uses traits, each known and declared once, that do not declare the method, nor do the
    /// traits they use.
    fn traits_lack_method(&self, declaration: &Class, method_key: &str) -> bool {
        matches!(self.used_trait_method(declaration, method_key), Some(None))
    }

    /// The method the traits of the class bring in, each known and declared once, through the traits they use too:
    /// None when one is unknown, the class adapts them or two declare the method, Some(None) when none does.
    fn used_trait_method(&self, declaration: &Class, method_key: &str) -> Option<Option<&Method>> {
        if declaration.traits.is_empty() || declaration.adapts_traits {
            return None;
        }
        let mut found = None;
        let mut seen = HashSet::new();
        let mut pending: Vec<&String> = declaration.traits.iter().collect();
        while let Some(trait_name) = pending.pop() {
            if !seen.insert(trait_name) {
                continue;
            }
            let (methods, used) = self.trait_declaration(trait_name)?;
            if let Some(method) = methods.get(method_key) {
                if found.is_some() {
                    return None;
                }
                found = Some(method);
            }
            pending.extend(used);
        }
        Some(found)
    }

    /// The methods the trait declares and the traits it uses, none when it is unknown or declared twice.
    fn trait_declaration(&self, trait_name: &str) -> Option<(&HashMap<String, Method>, &Vec<String>)> {
        match (self.trait_methods.get(trait_name), self.trait_constants.get(trait_name)) {
            (Some(Some(methods)), Some(Some((_, used)))) => Some((methods, used)),
            (None, None) => self
                .vendor
                .as_ref()
                .and_then(|vendor| vendor.trait_declaration(trait_name))
                .map(|(methods, used)| (methods, used)),
            _ => None,
        }
    }

    /// Whether any collected class, interface or trait declares a method of
    /// the name taking the argument at position, or at any position when
    /// none, by reference.
    pub fn any_method_takes_by_reference(&self, method_name: &str, position: Option<usize>) -> bool {
        let key = method_name.to_lowercase();
        let takes = |methods: &HashMap<String, Method>| {
            methods.get(&key).is_some_and(|method| {
                method.params.iter().enumerate().any(|(index, param)| {
                    param.by_reference
                        && position.is_none_or(|position| index == position || (param.variadic && index < position))
                })
            })
        };
        self.classes.values().any(|class| takes(&class.methods)) || self.trait_methods.values().flatten().any(takes)
    }

    /// Whether the class is declared once and its docblock maps it as a
    /// Doctrine entity or document.
    pub fn is_entity_document(&self, class_fqn: &str) -> bool {
        self.class(&normalize(class_fqn)).is_some_and(|declaration| {
            !declaration.ambiguous && !declaration.is_interface && declaration.entity_document
        })
    }

    /// Whether `new Class()` is proven to work: the class is declared once, not
    /// abstract, and the constructor it declares or inherits, if any, is public
    /// and needs no argument. Not when a class on the way is unknown, declared
    /// twice or uses a trait, which may bring a constructor in.
    pub fn is_instantiable_without_arguments(&self, class_fqn: &str) -> bool {
        let Some(current) = self.class(&normalize(class_fqn)) else {
            return false;
        };
        if current.ambiguous || current.is_interface || current.is_abstract {
            return false;
        }
        let mut seen = HashSet::new();
        let mut declaration = current;
        loop {
            if declaration.ambiguous || declaration.is_interface || declaration.uses_traits {
                return false;
            }
            if let Some(constructor) = declaration.methods.get("__construct") {
                return constructor.visibility == "public"
                    && !constructor.is_abstract
                    && constructor
                        .params
                        .iter()
                        .all(|param| param.has_default || param.variadic);
            }
            if declaration.parent.is_empty() {
                return true;
            }
            if !seen.insert(declaration.parent.as_str()) {
                return false;
            }
            let Some(parent) = self.class(&declaration.parent) else {
                return false;
            };
            declaration = parent;
        }
    }

    /// Whether the class is declared once, as final.
    pub fn is_final_class(&self, class_fqn: &str) -> bool {
        self.class(&normalize(class_fqn))
            .is_some_and(|declaration| !declaration.ambiguous && declaration.is_final)
    }

    /// Whether the class is declared once, as readonly.
    pub fn is_readonly_class(&self, class_fqn: &str) -> bool {
        self.class(&normalize(class_fqn))
            .is_some_and(|declaration| !declaration.ambiguous && declaration.is_readonly)
    }

    /// Whether the class, declared once, declares the constant itself as final.
    pub fn is_final_constant(&self, class_fqn: &str, constant_name: &str) -> bool {
        self.class(&normalize(class_fqn))
            .is_some_and(|declaration| !declaration.ambiguous && declaration.final_constants.contains(constant_name))
    }

    /// The method names of the class's own `@method` tags, as PHPStan's `getMethodTags()` keys them; none for an
    /// unknown class.
    pub fn method_tags(&self, class_fqn: &str) -> Option<&[String]> {
        self.class(&normalize(class_fqn))
            .map(|declaration| declaration.method_tags.as_slice())
    }

    /// The one class the `@mixin` tags of the class and of its parents name, normalized, where a call of the method
    /// reaches it: the class, its parents and their traits are known and none declares the method.
    pub fn mixin_for(&self, class_fqn: &str, method_name: &str) -> Option<&str> {
        let method_key = method_name.to_lowercase();
        let mut mixins = Vec::new();
        let mut seen = HashSet::new();
        let mut name = normalize(class_fqn);
        while !name.is_empty() && seen.insert(name.clone()) {
            let declaration = self.class(&name)?;
            if declaration.ambiguous || declaration.is_interface || declaration.methods.contains_key(&method_key) {
                return None;
            }
            if declaration.uses_traits && declaration.traits.is_empty() {
                return None;
            }
            for trait_name in &declaration.traits {
                let declares = match self.trait_methods.get(trait_name) {
                    Some(methods) => methods.as_ref()?.contains_key(&method_key),
                    None => {
                        let vendor = self.vendor.as_ref()?;
                        vendor.trait_declaration(trait_name)?.0.contains_key(&method_key)
                    }
                };
                if declares {
                    return None;
                }
            }
            mixins.extend(declaration.mixins.iter().map(String::as_str));
            name.clone_from(&declaration.parent);
        }
        match mixins[..] {
            [mixin] => Some(mixin),
            _ => None,
        }
    }

    /// Whether a class-like of the name is collected, autoloaded from vendor or one of the known vendor stubs.
    pub fn declares(&self, class_fqn: &str) -> bool {
        self.class(&normalize(class_fqn)).is_some()
    }

    /// Whether the name is known to be a class, not an interface: declared once
    /// in a collected file, or one of PHP's own throwable classes.
    pub fn is_class(&self, class_fqn: &str) -> bool {
        let name = normalize(class_fqn);
        if let Some(declaration) = self.class(&name) {
            return !declaration.ambiguous && !declaration.is_interface;
        }
        BUILTIN_THROWABLES.contains(&name.as_str()) && name != "throwable" && name != "stringable"
    }

    /// Whether the name is declared once in a collected file, as a trait, and
    /// as no class or interface.
    pub fn is_trait(&self, name: &str) -> bool {
        let key = normalize(name);
        self.traits.get(&key) == Some(&1) && !self.classes.contains_key(&key)
    }

    /// Whether the class or one of its collected ancestors uses the trait directly; false once the chain reaches a
    /// class not collected or declared twice.
    pub fn uses_trait(&self, class_fqn: &str, trait_fqn: &str) -> bool {
        let trait_name = normalize(trait_fqn);
        let mut seen = HashSet::new();
        let mut name = normalize(class_fqn);
        while !name.is_empty() && seen.insert(name.clone()) {
            let Some(declaration) = self.class(&name) else {
                return false;
            };
            if declaration.ambiguous {
                return false;
            }
            if declaration.traits.contains(&trait_name) {
                return true;
            }
            name = declaration.parent.clone();
        }
        false
    }

    /// `(declared, known)`: whether a collected class extending the class
    /// declares the method, matched case-insensitively. Not known when such a
    /// class uses a trait.
    pub fn descendant_declares_method(&self, class_fqn: &str, method_name: &str) -> (bool, bool) {
        let ancestor = normalize(class_fqn);
        let method_key = method_name.to_lowercase();
        let mut declared = false;
        for (name, declaration) in &self.classes {
            if *name == ancestor || declaration.is_interface || !self.extends(name, &ancestor) {
                continue;
            }
            if declaration.uses_traits {
                return (false, false);
            }
            if declaration.methods.contains_key(&method_key) {
                declared = true;
            }
        }
        (declared, true)
    }

    /// Whether a class above the named one is the ancestor.
    fn extends(&self, name: &str, ancestor: &str) -> bool {
        let mut seen = HashSet::new();
        let mut current = self.class(name);
        while let Some(declaration) = current {
            if declaration.parent.is_empty() || !seen.insert(declaration.parent.as_str()) {
                return false;
            }
            if declaration.parent == ancestor {
                return true;
            }
            current = self.class(&declaration.parent);
        }
        false
    }

    /// Whether the class is the ancestor, extends it or implements it, through
    /// the collected declarations and PHP's own classes.
    pub fn is_subtype_of(&self, class_fqn: &str, ancestor_fqn: &str) -> bool {
        let target = normalize(ancestor_fqn);
        let mut seen = HashSet::new();
        let mut pending = vec![normalize(class_fqn)];
        while let Some(name) = pending.pop() {
            if name == target {
                return true;
            }
            if !seen.insert(name.clone()) {
                continue;
            }
            if let Some(declaration) = self.class(&name) {
                if declaration.ambiguous {
                    continue;
                }
                if !declaration.parent.is_empty() {
                    pending.push(declaration.parent.clone());
                }
                pending.extend(declaration.interfaces.iter().cloned());
                continue;
            }
            if nativeclass::is_subtype_of(&name, &target) {
                return true;
            }
        }
        false
    }

    /// The declarations of the method in the ancestors of a class or interface:
    /// its parent classes nearest first, then every interface above it. The
    /// flag is false when an ancestor is unknown, declared twice or uses a
    /// trait, so a declaration may be missing from the list.
    pub fn ancestor_methods(&self, class_fqn: &str, method_name: &str) -> (Vec<AncestorMethod<'_>>, bool) {
        let mut methods = Vec::new();
        let Some(current) = self.class(&normalize(class_fqn)) else {
            return (methods, false);
        };
        if current.ambiguous {
            return (methods, false);
        }
        let method_key = method_name.to_lowercase();
        let mut complete = true;
        let mut seen = HashSet::from([normalize(class_fqn)]);

        let mut interface_names: std::collections::VecDeque<String> = current.interfaces.iter().cloned().collect();
        let mut name = current.parent.clone();
        while !name.is_empty() {
            if !seen.insert(name.clone()) {
                return (methods, false);
            }
            let Some(declaration) = self.class(&name).filter(|declaration| !declaration.ambiguous) else {
                return (methods, false);
            };
            if declaration.uses_traits {
                complete = false;
            }
            if let Some(method) = declaration.methods.get(&method_key) {
                methods.push(AncestorMethod {
                    class_name: name.clone(),
                    method,
                });
            }
            interface_names.extend(declaration.interfaces.iter().cloned());
            name = declaration.parent.clone();
        }

        while let Some(name) = interface_names.pop_front() {
            if !seen.insert(name.clone()) {
                continue;
            }
            let Some(declaration) = self.class(&name).filter(|declaration| !declaration.ambiguous) else {
                complete = false;
                continue;
            };
            if let Some(method) = declaration.methods.get(&method_key) {
                methods.push(AncestorMethod {
                    class_name: name.clone(),
                    method,
                });
            }
            interface_names.extend(declaration.interfaces.iter().cloned());
        }
        (methods, complete)
    }

    fn collect_enum(&mut self, node: &StmtEnum<'_>) {
        let Some(name) = attributes_resolved_name(&node.attributes) else {
            return;
        };
        let backing = node.r#type.as_ref().map_or_else(String::new, |backing| {
            identifier_name(Some(backing))
                .map_or_else(|| name_text(backing), str::to_string)
                .to_ascii_lowercase()
        });
        let mut cases = HashSet::new();
        for statement in node.stmts.iter().flatten() {
            if let Node::StmtEnumCase(case) = statement
                && let Some(case_name) = identifier_name(case.name.as_ref())
            {
                cases.insert(case_name.to_string());
            }
        }
        match self.enums.entry(normalize(name)) {
            Entry::Occupied(mut existing) => {
                existing.insert(None);
            }
            Entry::Vacant(slot) => {
                slot.insert(Some(Enum { backing, cases }));
            }
        }
    }

    /// The enum declared once by the name.
    pub fn enum_declaration(&self, enum_fqn: &str) -> Option<&Enum> {
        self.enums.get(&normalize(enum_fqn))?.as_ref()
    }

    fn collect_class(&mut self, node: &StmtClass<'_>, imports: &Imports, path: Option<&Path>) {
        // an anonymous class has no name to look up
        let Some(name) = attributes_resolved_name(&node.attributes) else {
            return;
        };
        let mut declared = Class {
            file: path.map(Path::to_path_buf),
            ..Class::default()
        };
        if let Some(extends) = &node.extends {
            match resolved_name(extends) {
                Some(parent) => declared.parent = normalize(parent),
                // an unresolvable parent must not read as "no parent"
                None => declared.ambiguous = true,
            }
        }
        declared.interfaces = resolved_list(node.implements.as_deref());
        declared.is_final = has_final(node.modifiers.as_deref());
        declared.is_readonly = has_modifier_in(node.modifiers.as_deref(), "readonly");
        declared.is_attribute = node.attr_groups.iter().flatten().any(|group| {
            matches!(group, Node::AttributeGroup(group) if group.attrs.iter().flatten().any(|attribute| {
                matches!(attribute, Node::Attribute(attribute)
                    if attribute.name.as_ref().and_then(resolved_name).is_some_and(|name| normalize(name) == "attribute"))
            }))
        });
        declared.attribute_flags = attribute_marker_flags(node.attr_groups.as_deref().unwrap_or_default());
        declared.is_abstract = has_modifier_in(node.modifiers.as_deref(), "abstract");
        let class_doc =
            crate::docblock::doc_comment(crate::docblock::class_leading_token(node)).map(|(_, comment)| comment);
        declared.entity_document = class_doc.is_some_and(is_entity_document);
        declared.method_tags = class_doc.map(method_tag_names).unwrap_or_default();
        declared.mixins = class_doc.map(|doc| mixin_classes(doc, imports)).unwrap_or_default();
        let class_no_named_arguments = class_doc.is_some_and(|comment| comment.contains("@no-named-arguments"));
        declared.templates = template_types(class_doc.unwrap_or_default(), imports);
        declared.extends_arguments = extends_arguments(class_doc.unwrap_or_default(), &declared.parent, imports);
        let inherits = node.extends.is_some() || node.implements.is_some();
        let constants = (!inherits).then(|| constant_values(node.stmts.as_deref().unwrap_or_default()));
        for statement in node.stmts.iter().flatten() {
            match statement {
                Node::StmtTraitUse(trait_use) => {
                    declared.uses_traits = true;
                    declared.traits.extend(resolved_list(trait_use.traits.as_deref()));
                    declared.adapts_traits |= trait_use.adaptations.as_ref().is_some_and(|list| !list.is_empty());
                }
                Node::StmtClassConstList(member) => {
                    record_final_constants(&mut declared, member);
                    record_constants(&mut declared, member);
                    record_class_constants(&mut declared, member, name);
                }
                Node::StmtPropertyList(member) => {
                    record_properties(&mut declared, member);
                    let constants = constants.as_deref();
                    record_property_doc_types(&mut declared.property_doc_types, member, imports, constants);
                    let class_doc = class_doc.unwrap_or_default();
                    record_property_var_types(&mut declared, member, imports, class_doc);
                }
                Node::StmtClassMethod(member) => {
                    if let Some(mut method) = method(member) {
                        method.no_named_arguments |= class_no_named_arguments;
                        record_doc_return(&mut method, member, imports, class_doc.unwrap_or_default());
                        declared.methods.insert(method.name.to_lowercase(), method);
                    }
                    if identifier_name(member.name.as_ref())
                        .is_some_and(|name| name.eq_ignore_ascii_case("__construct"))
                    {
                        record_promoted_properties(&mut declared, member.params.as_deref().unwrap_or_default());
                        let class_doc = class_doc.unwrap_or_default();
                        record_promoted_var_types(&mut declared.property_var_types, member, imports, class_doc);
                    }
                }
                _ => {}
            }
        }
        self.add(name, declared);
    }

    fn collect_interface(&mut self, node: &StmtInterface<'_>, imports: &Imports) {
        let Some(name) = attributes_resolved_name(&node.attributes) else {
            return;
        };
        let mut declared = Class {
            is_interface: true,
            interfaces: resolved_list(node.extends.as_deref()),
            ..Class::default()
        };
        let doc =
            crate::docblock::doc_comment(crate::docblock::interface_leading_token(node)).map(|(_, comment)| comment);
        declared.require_extends = requireextends::required_classes(doc.unwrap_or_default(), imports);
        for statement in node.stmts.iter().flatten() {
            match statement {
                Node::StmtClassMethod(member) => {
                    if let Some(mut method) = method(member) {
                        record_doc_return(&mut method, member, imports, doc.unwrap_or_default());
                        declared.methods.insert(method.name.to_lowercase(), method);
                    }
                }
                Node::StmtPropertyList(member) => record_properties(&mut declared, member),
                Node::StmtClassConstList(member) => {
                    record_constants(&mut declared, member);
                    record_class_constants(&mut declared, member, name);
                }
                _ => {}
            }
        }
        self.add(name, declared);
    }

    fn add(&mut self, name: &str, mut declared: Class) {
        declared.name = name.strip_prefix('\\').unwrap_or(name).to_string();
        match self.classes.entry(normalize(name)) {
            Entry::Occupied(mut existing) => {
                existing.insert(Class {
                    ambiguous: true,
                    ..Class::default()
                });
            }
            Entry::Vacant(slot) => {
                slot.insert(declared);
            }
        }
    }
}

/// PHP's own throwable classes and interfaces, lowercased.
const BUILTIN_THROWABLES: &[&str] = &[
    "stringable",
    "throwable",
    "exception",
    "error",
    "errorexception",
    "jsonexception",
    "logicexception",
    "badfunctioncallexception",
    "badmethodcallexception",
    "domainexception",
    "invalidargumentexception",
    "lengthexception",
    "outofrangeexception",
    "runtimeexception",
    "outofboundsexception",
    "overflowexception",
    "rangeexception",
    "underflowexception",
    "unexpectedvalueexception",
    "typeerror",
    "argumentcounterror",
    "arithmeticerror",
    "divisionbyzeroerror",
    "compileerror",
    "parseerror",
    "assertionerror",
    "valueerror",
    "unhandledmatcherror",
];

/// The constructor every builtin throwable but ErrorException inherits from
/// Exception or Error.
static THROWABLE_CONSTRUCTOR: LazyLock<Method> = LazyLock::new(|| {
    let parameter = |name: &str, text: &str, default: Literal| Parameter {
        name: name.to_string(),
        r#type: Type {
            text: text.to_string(),
            comparable: true,
            source: String::new(),
        },
        has_default: true,
        default,
        ..Parameter::default()
    };
    Method {
        name: "__construct".to_string(),
        visibility: "public".to_string(),
        return_type: Type {
            comparable: true,
            ..Type::default()
        },
        params: vec![
            parameter("message", "string", Literal::new(LiteralKind::String, "")),
            parameter("code", "int", Literal::new(LiteralKind::Int, "0")),
            parameter("previous", "?throwable", Literal::new(LiteralKind::Null, "")),
        ],
        ..Method::default()
    }
});

/// The constructor of a builtin throwable class; nothing else of a builtin
/// class is known.
fn builtin_method(class_name: &str, method_key: &str) -> Option<&'static Method> {
    if !BUILTIN_THROWABLES.contains(&class_name)
        || method_key != "__construct"
        || matches!(class_name, "errorexception" | "throwable" | "stringable")
    {
        return None;
    }
    Some(&THROWABLE_CONSTRUCTOR)
}

/// The doc comment ahead of the method when it mentions a `callable(` or
/// `Closure(` signature, else empty.
fn callable_doc(node: &StmtClassMethod<'_>) -> String {
    let doc =
        crate::docblock::doc_comment(crate::docblock::method_leading_token(node)).map_or("", |(_, comment)| comment);
    if doc.contains("callable(") || doc.contains("Closure(") {
        return doc.to_string();
    }
    String::new()
}

/// The position of the parameter a `@template T` method documents as
/// `class-string<T>`, alone or in a union, when it documents `@return T`.
fn class_string_param(node: &StmtClassMethod<'_>) -> Option<usize> {
    use crate::docblock;
    let (_, doc) = docblock::doc_comment(docblock::method_leading_token(node))?;
    let parsed = docblock::parse(doc);
    let template = parsed.return_tag?.r#type;
    let declares_template = doc
        .split('\n')
        .filter_map(docblock::parse_tag_line)
        .any(|tag| tag.name == "@template" && tag.description.split_whitespace().next() == Some(template.as_str()));
    if !declares_template {
        return None;
    }
    let class_string = format!("class-string<{template}>");
    let param = parsed
        .params
        .iter()
        .find(|param| top_level_members(&param.r#type).contains(&class_string.as_str()))?;
    let name = param.name.trim_start_matches(['&', '.']);
    node.params.iter().flatten().position(|declared| {
        matches!(declared, Node::Parameter(declared)
            if declared.variadic_tkn.is_none()
                && matches!(&declared.var, Some(Node::ExprVariable(variable))
                    if identifier_name(variable.name.as_ref()) == Some(name)))
    })
}

/// The members of a union type, split only outside brackets.
fn top_level_members(type_text: &str) -> Vec<&str> {
    let mut members = Vec::new();
    let mut depth = 0;
    let mut start = 0;
    for (index, character) in type_text.char_indices() {
        match character {
            '<' | '{' | '(' | '[' => depth += 1,
            '>' | '}' | ')' | ']' => depth -= 1,
            '|' if depth == 0 => {
                members.push(&type_text[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    members.push(&type_text[start..]);
    members
}

/// The docblock types that are never a class name.
pub(crate) const DOC_KEYWORDS: [&str; 20] = [
    "null", "mixed", "array", "iterable", "callable", "object", "bool", "boolean", "int", "integer", "float", "double",
    "string", "void", "false", "true", "self", "static", "never", "resource",
];

/// The `@param` types of a doc comment as written, by parameter name.
fn param_doc_texts(doc: &str) -> HashMap<&str, &str> {
    let mut types = HashMap::new();
    let mut text = doc;
    while let Some(index) = text.find("@param") {
        text = text[index + "@param".len()..].trim_start_matches([' ', '\t']);
        let (type_text, rest) = cut_doc_type(text);
        let rest = rest.trim_start_matches([' ', '\t']);
        let rest = rest.strip_prefix('&').unwrap_or(rest);
        let rest = rest.strip_prefix("...").unwrap_or(rest);
        let Some(after) = rest.strip_prefix('$') else {
            continue;
        };
        let end = after
            .bytes()
            .position(|byte| !(byte == b'_' || byte >= 0x80 || byte.is_ascii_alphanumeric()))
            .unwrap_or(after.len());
        types.insert(&after[..end], type_text);
    }
    types
}

/// Splits a docblock type, generics and shapes included, from the text after it.
fn cut_doc_type(text: &str) -> (&str, &str) {
    let mut depth = 0i32;
    for (index, character) in text.char_indices() {
        match character {
            '<' | '(' | '{' | '[' => depth += 1,
            '>' | ')' | '}' | ']' => depth -= 1,
            ' ' | '\t' | '\n' | '\r' | '*' if depth <= 0 => return (&text[..index], &text[index..]),
            _ => {}
        }
    }
    (text, "")
}

fn resolve_doc_type(type_text: &str, imports: &crate::docclass::Imports) -> Option<String> {
    let mut members = Vec::new();
    let mut depth = 0i32;
    let mut start = 0;
    for (index, character) in type_text.char_indices().chain(std::iter::once((type_text.len(), '|'))) {
        match character {
            '<' | '(' | '{' | '[' => depth += 1,
            '>' | ')' | '}' | ']' => depth -= 1,
            '|' if depth == 0 => {
                members.push(&type_text[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    let mut resolved = Vec::with_capacity(members.len());
    for member in members {
        let member = match member.strip_prefix('?') {
            Some(nullable) => {
                resolved.push("null".to_string());
                nullable
            }
            None => member,
        };
        let member = member.split_once('<').map_or(member, |(base, _)| base);
        if member.ends_with("[]") || !is_doc_class_name(member) {
            return None;
        }
        let lowered = member.to_lowercase();
        if DOC_KEYWORDS.contains(&lowered.as_str()) {
            resolved.push(lowered);
            continue;
        }
        resolved.push(match member.strip_prefix('\\') {
            Some(rest) => rest.to_string(),
            None => imports.resolve(member).unwrap_or_else(|| member.to_string()),
        });
    }
    Some(resolved.join("|"))
}

/// Matches `^\\?[A-Za-z_\x80-\xff][A-Za-z0-9_\x80-\xff]*(\\[A-Za-z_\x80-\xff][A-Za-z0-9_\x80-\xff]*)*$`.
fn is_doc_class_name(name: &str) -> bool {
    let name = name.strip_prefix('\\').unwrap_or(name);
    name.split('\\').all(|segment| {
        let bytes = segment.as_bytes();
        bytes
            .first()
            .is_some_and(|&first| first.is_ascii_alphabetic() || first == b'_' || first >= 0x80)
            && bytes
                .iter()
                .all(|&byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80)
    })
}

fn normalize(name: &str) -> String {
    name.strip_prefix('\\').unwrap_or(name).to_lowercase()
}

/// `Attribute::TARGET_ALL`, the flags of a bare #[Attribute].
const ATTRIBUTE_TARGET_ALL: u32 = 63;

/// Whether the name resolves to the `Attribute` class.
fn is_attribute_name(name: Option<&Node<'_>>) -> bool {
    name.and_then(resolved_name)
        .is_some_and(|name| normalize(name) == "attribute")
}

/// Reads the flags of the #[Attribute] marker, none when there is none or they are not a literal combination of
/// Attribute constants.
fn attribute_marker_flags(groups: &[Node<'_>]) -> Option<u32> {
    for group in groups {
        let Node::AttributeGroup(group) = group else {
            continue;
        };
        for attribute in group.attrs.iter().flatten() {
            let Node::Attribute(attribute) = attribute else {
                continue;
            };
            if !is_attribute_name(attribute.name.as_ref()) {
                continue;
            }
            let arguments = attribute.args.as_deref().unwrap_or_default();
            return match arguments {
                [] => Some(ATTRIBUTE_TARGET_ALL),
                [Node::Argument(argument)] => {
                    let named_other = argument.name.as_ref().is_some_and(|name| {
                        !identifier_name(Some(name)).is_some_and(|name| name.eq_ignore_ascii_case("flags"))
                    });
                    if argument.variadic_tkn.is_some() || named_other {
                        return None;
                    }
                    argument.expr.as_ref().and_then(flags_value)
                }
                _ => None,
            };
        }
    }
    None
}

fn flags_value(expr: &Node<'_>) -> Option<u32> {
    match expr {
        Node::ExprBinaryBitwiseOr(typed) => {
            Some(flags_value(typed.left.as_ref()?)? | flags_value(typed.right.as_ref()?)?)
        }
        Node::ExprClassConstFetch(typed) => {
            if !is_attribute_name(typed.class.as_ref()) {
                return None;
            }
            match identifier_name(typed.r#const.as_ref())?.to_lowercase().as_str() {
                "target_class" => Some(1),
                "target_function" => Some(2),
                "target_method" => Some(4),
                "target_property" => Some(8),
                "target_class_constant" => Some(16),
                "target_parameter" => Some(32),
                "target_all" => Some(ATTRIBUTE_TARGET_ALL),
                "is_repeatable" => Some(64),
                _ => None,
            }
        }
        Node::ScalarLnumber(typed) => text(typed.value).parse().ok(),
        _ => None,
    }
}

/// The method names of the `@method` tags of a docblock: the name right before the parameter list, after an
/// optional `static` and return type.
/// The classes of a docblock's `@mixin` tags, normalized; a tag naming anything but one class is left out.
fn mixin_classes(doc: &str, imports: &Imports) -> Vec<String> {
    doc.split('\n')
        .filter_map(crate::docblock::parse_tag_line)
        .filter(|tag| matches!(tag.name.as_str(), "@mixin" | "@phpstan-mixin" | "@psalm-mixin"))
        .filter_map(|tag| {
            let name = tag.description.split_whitespace().next()?;
            is_doc_class_name(name).then(|| imports.resolve(name)).flatten()
        })
        .map(|name| normalize(&name))
        .collect()
}

fn method_tag_names(doc: &str) -> Vec<String> {
    let mut names = Vec::new();
    for line in doc.lines() {
        let Some(start) = line.find("@method") else {
            continue;
        };
        let rest = &line[start + "@method".len()..];
        if !rest.starts_with(char::is_whitespace) {
            continue;
        }
        let name = rest.match_indices('(').find_map(|(index, _)| {
            let before = &rest[..index];
            let name_start = before
                .rfind(|character: char| !(character.is_alphanumeric() || character == '_'))
                .map_or(0, |position| position + 1);
            let name = &before[name_start..];
            (!name.is_empty() && !name.starts_with(|character: char| character.is_ascii_digit())).then_some(name)
        });
        if let Some(name) = name {
            names.push(name.to_string());
        }
    }
    names
}

/// The signature a method declaration gives.
pub fn method(node: &StmtClassMethod<'_>) -> Option<Method> {
    let name = identifier_name(node.name.as_ref())?;
    let mut method = Method {
        name: name.to_string(),
        visibility: "public".to_string(),
        by_reference_return: node.ampersand_tkn.is_some(),
        has_attributes: node.attr_groups.as_ref().is_some_and(|groups| !groups.is_empty()),
        return_type: type_of(node.return_type.as_ref()),
        ..Method::default()
    };
    for modifier in node.modifiers.iter().flatten() {
        let Some(modifier) = identifier_name(Some(modifier)) else {
            continue;
        };
        match modifier.to_lowercase().as_str() {
            value @ ("public" | "protected" | "private") => method.visibility = value.to_string(),
            "static" => method.is_static = true,
            "abstract" => method.is_abstract = true,
            "final" => method.is_final = true,
            _ => {}
        }
    }
    if let Some(body) = &node.stmt {
        method.reads_arguments = reads_arguments(body);
    }
    method.params = parameters(node.params.as_deref().unwrap_or_default())?;
    if let Some(body) = &node.stmt {
        record_params_read_as_array(&mut method, body);
    }
    method.default_constants = default_constants(node.params.as_deref().unwrap_or_default());
    method.callable_doc = callable_doc(node);
    method.class_string_param = class_string_param(node);
    method.no_named_arguments = crate::docblock::doc_comment(crate::docblock::method_leading_token(node))
        .is_some_and(|(_, comment)| comment.contains("@no-named-arguments"));
    if let Some(return_type @ Node::Name(_)) = &node.return_type {
        method.returns_self = resolved_name(return_type).is_some_and(|name| normalize(name) == "self");
    }
    Some(method)
}

fn parameters(params: &[Node<'_>]) -> Option<Vec<Parameter>> {
    let mut declared_params = Vec::new();
    for parameter in params {
        let Node::Parameter(parameter) = parameter else {
            return None;
        };
        let Some(Node::ExprVariable(variable)) = &parameter.var else {
            return None;
        };
        let variable_name = identifier_name(variable.name.as_ref())?;
        let mut declared = Parameter {
            name: variable_name.strip_prefix('$').unwrap_or(variable_name).to_string(),
            r#type: type_of(parameter.r#type.as_ref()),
            by_reference: parameter.ampersand_tkn.is_some(),
            variadic: parameter.variadic_tkn.is_some(),
            has_default: parameter.default_value.is_some(),
            default: Literal::default(),
            default_source: String::new(),
            doc_type: String::new(),
            flow_doc_type: String::new(),
            modifiers: modifiers_of(parameter.modifiers.as_deref()),
        };
        if let Some(default) = &parameter.default_value {
            declared.default = literal_of(default);
            declared.default_source = default_source(default);
        }
        declared_params.push(declared);
    }
    Some(declared_params)
}

fn modifiers_of(modifiers: Option<&[Node<'_>]>) -> String {
    let names = modifiers.unwrap_or_default().iter();
    let names: Vec<String> = names
        .filter_map(|modifier| identifier_name(Some(modifier)))
        .map(str::to_ascii_lowercase)
        .collect();
    names.join(" ")
}

/// By position, the (class, constant) pair of each parameter default fetching
/// a constant of a named class, not self, static or parent.
fn default_constants(params: &[Node<'_>]) -> HashMap<usize, (String, String)> {
    let mut constants = HashMap::new();
    for (index, parameter) in params.iter().enumerate() {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        let Some(Node::ExprClassConstFetch(fetch)) = &parameter.default_value else {
            continue;
        };
        let Some(Node::Identifier(constant)) = &fetch.r#const else {
            continue;
        };
        let Some(class_name) = fetch.class.as_ref().and_then(resolved_name) else {
            continue;
        };
        if matches!(normalize(class_name).as_str(), "" | "self" | "static" | "parent") {
            continue;
        }
        let class_name = class_name.strip_prefix('\\').unwrap_or(class_name);
        constants.insert(index, (class_name.to_string(), text(constant.value).to_string()));
    }
    constants
}

/// Renders a declared type as lowercased text with class names fully
/// qualified, read from the names the resolver stored; an absent type renders
/// empty.
pub fn type_of(type_node: Option<&Node<'_>>) -> Type {
    let Some(type_node) = type_node else {
        return Type {
            comparable: true,
            ..Type::default()
        };
    };
    let mut text = String::new();
    let comparable = write_type(type_node, &mut text);
    let mut source = String::new();
    if !write_source(type_node, &mut source, false) {
        source.clear();
    }
    Type {
        text,
        comparable,
        source,
    }
}

/// Renders a declared type keeping its case, with class names fully qualified;
/// an intersection inside a union keeps its parentheses.
fn write_source(type_node: &Node<'_>, builder: &mut String, in_union: bool) -> bool {
    match type_node {
        Node::Nullable(nullable) => {
            builder.push('?');
            nullable
                .expr
                .as_ref()
                .is_some_and(|expr| write_source(expr, builder, false))
        }
        Node::Union(union) => {
            for (index, member) in union.types.iter().flatten().enumerate() {
                if index > 0 {
                    builder.push('|');
                }
                if !write_source(member, builder, true) {
                    return false;
                }
            }
            true
        }
        Node::Intersection(intersection) => {
            if in_union {
                builder.push('(');
            }
            for (index, member) in intersection.types.iter().flatten().enumerate() {
                if index > 0 {
                    builder.push('&');
                }
                if !write_source(member, builder, false) {
                    return false;
                }
            }
            if in_union {
                builder.push(')');
            }
            true
        }
        Node::Identifier(identifier) => {
            builder.push_str(text(identifier.value));
            true
        }
        Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_) => {
            let Some(resolved) = resolved_name(type_node) else {
                return false;
            };
            let mut resolved = resolved.strip_prefix('\\').unwrap_or(resolved);
            // a keyword type such as `mixed` is never a class of the namespace
            if let Some(written) = single_part_name(type_node)
                && is_builtin_type_name(&written.to_lowercase())
            {
                resolved = written;
            }
            let lowered = resolved.to_lowercase();
            if lowered == "self" || lowered == "parent" {
                return false;
            }
            if !is_builtin_type_name(&lowered) {
                builder.push('\\');
            }
            builder.push_str(resolved);
            true
        }
        _ => false,
    }
}

/// Whether the name is a type keyword that names no class.
fn is_builtin_type_name(lowered: &str) -> bool {
    matches!(
        lowered,
        "int"
            | "float"
            | "string"
            | "bool"
            | "false"
            | "true"
            | "null"
            | "array"
            | "callable"
            | "iterable"
            | "object"
            | "mixed"
            | "void"
            | "never"
            | "static"
    )
}

/// The text of an unqualified one-part name.
fn single_part_name<'a>(type_node: &Node<'a>) -> Option<&'a str> {
    let Node::Name(name) = type_node else {
        return None;
    };
    let [Node::NamePart(part)] = name.parts.as_deref()? else {
        return None;
    };
    Some(text(part.value))
}

fn write_type(type_node: &Node<'_>, builder: &mut String) -> bool {
    match type_node {
        Node::Nullable(nullable) => {
            builder.push('?');
            nullable.expr.as_ref().is_some_and(|expr| write_type(expr, builder))
        }
        Node::Union(union) => write_types(union.types.as_deref().unwrap_or_default(), "|", builder),
        Node::Intersection(intersection) => {
            builder.push('(');
            let comparable = write_types(intersection.types.as_deref().unwrap_or_default(), "&", builder);
            builder.push(')');
            comparable
        }
        Node::Identifier(identifier) => {
            builder.push_str(&text(identifier.value).to_lowercase());
            true
        }
        Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_) => {
            let Some(resolved) = resolved_name(type_node) else {
                return false;
            };
            let lowered = normalize(resolved);
            if lowered == "self" || lowered == "parent" {
                return false;
            }
            builder.push_str(&lowered);
            true
        }
        _ => false,
    }
}

fn write_types(types: &[Node<'_>], separator: &str, builder: &mut String) -> bool {
    for (index, member) in types.iter().enumerate() {
        if index > 0 {
            builder.push_str(separator);
        }
        if !write_type(member, builder) {
            return false;
        }
    }
    true
}

/// The last part of a plain or fully qualified name; a namespaced call falls
/// back to the global function, so the last part decides.
fn last_name_part<'a>(node: &Node<'a>) -> Option<&'a str> {
    let parts = match node {
        Node::Name(name) => name.parts.as_deref(),
        Node::NameFullyQualified(name) => name.parts.as_deref(),
        _ => None,
    }?;
    let Some(Node::NamePart(part)) = parts.last() else {
        return None;
    };
    Some(text(part.value))
}

fn is_single_part(node: &Node<'_>) -> bool {
    let parts = match node {
        Node::Name(name) => name.parts.as_deref(),
        Node::NameFullyQualified(name) => name.parts.as_deref(),
        _ => None,
    };
    parts.is_some_and(|parts| parts.len() == 1)
}

/// Reads an int, float or string literal, a negative number included.
fn constant_scalar(expr: Option<&Node<'_>>) -> Option<ConstantScalar> {
    let expr = expr?;
    let scalar = |type_name| ConstantScalar {
        type_name,
        is_zero: false,
        is_non_numeric_string: is_non_numeric_string(expr),
    };
    match expr {
        Node::ScalarLnumber(_) => {
            let literal = literal_of(expr);
            (literal.kind == LiteralKind::Int).then(|| ConstantScalar {
                type_name: "int",
                is_zero: literal.value == "0",
                is_non_numeric_string: false,
            })
        }
        Node::ScalarDnumber(_) => Some(scalar("float")),
        Node::ScalarString(_) => Some(scalar("string")),
        Node::ExprUnaryMinus(minus) => constant_scalar(minus.expr.as_ref()).filter(|known| known.type_name != "string"),
        _ => None,
    }
}

/// The name a `define('NAME', ...)` call gives a constant.
fn defined_constant(call: &ExprFunctionCall<'_>) -> Option<String> {
    let part = single_name_part(call.function.as_ref())?;
    if !text(part.value).eq_ignore_ascii_case("define") {
        return None;
    }
    let Some(Node::Argument(argument)) = call.args.as_deref()?.first() else {
        return None;
    };
    let Some(Node::ScalarString(name)) = &argument.expr else {
        return None;
    };
    string_value(text(name.value))
}

/// Normalises a constant expression: an int, a string without escapes or
/// interpolation, true, false, null or an empty array. Anything else, floats
/// included, is NotLiteral.
pub fn literal_of(expr: &Node<'_>) -> Literal {
    match expr {
        Node::ScalarLnumber(number) => int_literal(text(number.value), false),
        Node::ExprUnaryMinus(minus) => match &minus.expr {
            Some(Node::ScalarLnumber(number)) => int_literal(text(number.value), true),
            _ => Literal::default(),
        },
        Node::ScalarString(string) => match string_value(text(string.value)) {
            Some(value) => Literal::new(LiteralKind::String, &value),
            None => Literal::default(),
        },
        Node::ExprConstFetch(fetch) => {
            let Some(name) = fetch.r#const.as_ref() else {
                return Literal::default();
            };
            let Some(part) = last_name_part(name).filter(|_| is_single_part(name)) else {
                return Literal::default();
            };
            match part.to_lowercase().as_str() {
                "true" => Literal::new(LiteralKind::Bool, "true"),
                "false" => Literal::new(LiteralKind::Bool, "false"),
                "null" => Literal::new(LiteralKind::Null, ""),
                _ => Literal::default(),
            }
        }
        Node::ExprArray(array) if array.items.as_deref().unwrap_or_default().is_empty() => {
            Literal::new(LiteralKind::EmptyArray, "")
        }
        _ => Literal::default(),
    }
}

/// Reads 0x, 0b, 0o and a leading-zero octal like PHP, underscores too.
fn int_literal(number: &str, negative: bool) -> Literal {
    let digits = number.replace('_', "");
    let lowered = digits.to_lowercase();
    let (radix, body) = if let Some(rest) = lowered.strip_prefix("0x") {
        (16, rest)
    } else if let Some(rest) = lowered.strip_prefix("0b") {
        (2, rest)
    } else if let Some(rest) = lowered.strip_prefix("0o") {
        (8, rest)
    } else if lowered.len() > 1 && lowered.starts_with('0') {
        (8, &lowered[1..])
    } else {
        (10, lowered.as_str())
    };
    if body.is_empty() || body.starts_with(['+', '-']) {
        return Literal::default();
    }
    // past the int range PHP turns it into a float
    let Ok(value) = i64::from_str_radix(body, radix) else {
        return Literal::default();
    };
    let value = if negative { -value } else { value };
    Literal::new(LiteralKind::Int, &value.to_string())
}

/// Decodes a quoted string literal whose text needs no escape processing
/// beyond `\\` and `\'` in single quotes.
fn string_value(quoted: &str) -> Option<String> {
    let bytes = quoted.as_bytes();
    if bytes.len() < 2 {
        return None;
    }
    let quote = bytes[0];
    if bytes[bytes.len() - 1] != quote {
        return None;
    }
    let content = &quoted[1..quoted.len() - 1];
    match quote {
        b'\'' => Some(unescape_single_quoted(content)),
        b'"' if !content.contains(['\\', '$']) => Some(content.to_string()),
        _ => None,
    }
}

/// Replaces `\\` with `\` and `\'` with `'`, left to right.
fn unescape_single_quoted(content: &str) -> String {
    let mut result = String::with_capacity(content.len());
    let mut characters = content.chars().peekable();
    while let Some(character) = characters.next() {
        if character == '\\'
            && let Some(&next) = characters.peek()
            && (next == '\\' || next == '\'')
        {
            result.push(next);
            characters.next();
            continue;
        }
        result.push(character);
    }
    result
}

impl Collector {
    /// The native return type of the nearest ancestor class declaring the
    /// method with one. None when a class on the way is unknown, declared
    /// twice, an interface or uses a trait, or declares the method private.
    pub fn inherited_return_type(&self, class_fqn: &str, method_name: &str) -> Option<&Type> {
        let current = self.class(&normalize(class_fqn))?;
        if current.ambiguous || current.is_interface {
            return None;
        }
        let method_key = method_name.to_lowercase();
        let mut seen = HashSet::new();
        let mut name = current.parent.as_str();
        while !name.is_empty() {
            if !seen.insert(name) {
                return None;
            }
            let declaration = self.class(name)?;
            if declaration.ambiguous || declaration.is_interface || declaration.uses_traits {
                return None;
            }
            if let Some(method) = declaration.methods.get(&method_key) {
                if method.visibility == "private" {
                    return None;
                }
                if !method.return_type.text.is_empty() {
                    return Some(&method.return_type);
                }
            }
            name = &declaration.parent;
        }
        None
    }

    /// The declared type of a property of a class or its parents, static ones
    /// apart. None when a class on the way is unknown, declared twice, an
    /// interface or uses a trait, when a parent declares it private, or when no class declares it.
    pub fn property_type(&self, class_fqn: &str, property_name: &str, is_static: bool) -> Option<&Type> {
        let key = if is_static {
            format!("::{property_name}")
        } else {
            property_name.to_string()
        };
        let mut seen = HashSet::new();
        let mut name = normalize(class_fqn);
        while !name.is_empty() && seen.insert(name.clone()) {
            let current = self.class(&name)?;
            if current.ambiguous || current.is_interface {
                return None;
            }
            if let Some(declared_type) = current.properties.get(&key) {
                let is_inherited = seen.len() > 1;
                return (!is_inherited || !current.private_properties.contains(&key)).then_some(declared_type);
            }
            if current.uses_traits {
                return None;
            }
            name = current.parent.clone();
        }
        None
    }

    /// The declared type a read of a non-static property of a class or its parents sees, a property with hooks
    /// included. None for a private one of a parent, when a class on the way is unknown, declared twice or an
    /// interface, or when no class declares it. A trait on the way must repeat the type of the parent; one of the class
    /// itself counts as its own declaration.
    pub fn read_property_type(&self, class_fqn: &str, property_name: &str) -> Option<&Type> {
        let mut seen = HashSet::new();
        let mut name = normalize(class_fqn);
        while !name.is_empty() && seen.insert(name.clone()) {
            let current = self.class(&name)?;
            if current.ambiguous || current.is_interface {
                return None;
            }
            if let Some(declared_type) = current
                .properties
                .get(property_name)
                .or_else(|| current.hooked_properties.get(property_name))
            {
                let is_inherited = seen.len() > 1;
                return (!is_inherited || !current.private_properties.contains(property_name)).then_some(declared_type);
            }
            // a trait property is the class's own, its visibility is not recorded, so only the class reads it
            if seen.len() == 1
                && let Some(declared_type) = self.trait_property_type(current, property_name)
            {
                return Some(declared_type);
            }
            name = current.parent.clone();
        }
        None
    }

    /// The type a known trait of the class declares the property with. PHP rejects another trait or the class
    /// declaring it differently, so the first one found tells.
    fn trait_property_type(&self, class: &Class, property_name: &str) -> Option<&Type> {
        class
            .traits
            .iter()
            .find_map(|trait_name| self.trait_property_types.get(trait_name)?.as_ref()?.get(property_name))
    }

    /// Whether a class or its parents surely declare the non-static property without hooks, so a read gives back
    /// what was last written.
    pub fn is_plain_property(&self, class_fqn: &str, property_name: &str) -> bool {
        let mut seen = HashSet::new();
        let mut name = normalize(class_fqn);
        while !name.is_empty() && seen.insert(name.clone()) {
            let Some(current) = self.class(&name) else {
                return false;
            };
            if current.ambiguous || current.is_interface || current.hooked_properties.contains_key(property_name) {
                return false;
            }
            if current.properties.contains_key(property_name) {
                return true;
            }
            if current.uses_traits {
                return false;
            }
            name = current.parent.clone();
        }
        false
    }

    /// Whether a non-static property of a class or its parents is set from the
    /// start, by a default value or by constructor promotion. False when a class
    /// on the way is unknown, declared twice, an interface or uses a trait.
    pub fn property_initialized(&self, class_fqn: &str, property_name: &str) -> bool {
        let mut seen = HashSet::new();
        let mut name = normalize(class_fqn);
        while !name.is_empty() && seen.insert(name.clone()) {
            let Some(current) = self.class(&name) else {
                return false;
            };
            if current.ambiguous || current.is_interface {
                return false;
            }
            if current.properties.contains_key(property_name) {
                return current.initialized.contains(property_name);
            }
            if current.uses_traits {
                return false;
            }
            name = current.parent.clone();
        }
        false
    }

    /// Looks a non-static property up in the class and its parents: Some(Some(type)) when one declares it,
    /// Some(None) when none does, the traits they use included. None when a class or trait on the way is unknown,
    /// declared twice or an interface.
    pub fn find_property(&self, class_fqn: &str, property_name: &str) -> Option<Option<&Type>> {
        let mut seen = HashSet::new();
        let mut name = normalize(class_fqn);
        while !name.is_empty() {
            if !seen.insert(name.clone()) {
                return None;
            }
            let current = self.class(&name)?;
            if current.ambiguous || current.is_interface {
                return None;
            }
            if let Some(declared_type) = current.properties.get(property_name) {
                return Some(Some(declared_type));
            }
            if current.uses_traits && current.traits.is_empty() {
                return None;
            }
            for trait_name in &current.traits {
                let properties = self.trait_property_types.get(trait_name)?.as_ref()?;
                if let Some(declared_type) = properties.get(property_name) {
                    return Some(Some(declared_type));
                }
            }
            name = current.parent.clone();
        }
        Some(None)
    }

    /// The native return type the interfaces above the class give the method,
    /// when every one of them declaring it agrees on one. None when any class
    /// or interface above is unknown or declared twice.
    pub fn interface_return_type(&self, class_fqn: &str, method_name: &str) -> Option<&Type> {
        let ancestry = self.ancestry(class_fqn)?;
        let method_key = method_name.to_lowercase();
        let mut found: Option<&Type> = None;
        for name in &ancestry {
            let Some(declaration) = self.class(name) else {
                continue;
            };
            if !declaration.is_interface {
                continue;
            }
            let Some(method) = declaration.methods.get(&method_key) else {
                continue;
            };
            if method.return_type.text.is_empty() {
                continue;
            }
            if found.is_some_and(|found| !found.source.is_empty() && found.source != method.return_type.source) {
                return None;
            }
            found = Some(&method.return_type);
        }
        found.filter(|found| !found.source.is_empty())
    }

    /// Whether a class or interface above the class declares the method. None
    /// when any of them is unknown, declared twice or uses a trait, which may
    /// bring the method in.
    pub fn ancestor_declares_method(&self, class_fqn: &str, method_name: &str) -> Option<bool> {
        let ancestry = self.ancestry(class_fqn)?;
        let own = normalize(class_fqn);
        let method_key = method_name.to_lowercase();
        let mut declared = false;
        for name in ancestry {
            if name == own {
                continue;
            }
            let declaration = self.ancestor_class(&name)?;
            if declaration.uses_traits {
                return None;
            }
            declared |= declaration.methods.contains_key(&method_key);
        }
        Some(declared)
    }

    /// Whether a parent class, an interface or an abstract method of a used trait declares the method, as Rector's
    /// `hasParentClassMethod()` sees it: an unknown parent class counts as declaring it, an unknown interface or
    /// trait does not.
    pub fn has_parent_method(&self, class_fqn: &str, method_name: &str) -> bool {
        let method_key = method_name.to_lowercase();
        let Some(own) = self.class(&normalize(class_fqn)).filter(|class| !class.ambiguous) else {
            return true;
        };
        let trait_method = |name: &String| match self.trait_methods.get(name) {
            Some(methods) => methods.as_ref()?.get(&method_key),
            None => self.vendor.as_ref()?.trait_methods(name)?.get(&method_key),
        };

        let mut interfaces = own.interfaces.clone();
        let mut seen = HashSet::from([normalize(class_fqn)]);
        let mut parent = own.parent.clone();
        while !parent.is_empty() && seen.insert(parent.clone()) {
            let Some(class) = self.class(&parent) else {
                if !nativeclass::has_known_methods(&parent)
                    || nativeclass::lookup_method(&parent, method_name).is_some()
                {
                    return true;
                }
                break;
            };
            if class.ambiguous
                || class.methods.contains_key(&method_key)
                || class.traits.iter().any(|name| trait_method(name).is_some())
            {
                return true;
            }
            interfaces.extend(class.interfaces.iter().cloned());
            parent = class.parent.clone();
        }
        while let Some(name) = interfaces.pop() {
            if !seen.insert(name.clone()) {
                continue;
            }
            match self.class(&name) {
                Some(interface) if interface.methods.contains_key(&method_key) => return true,
                Some(interface) => interfaces.extend(interface.interfaces.iter().cloned()),
                None if nativeclass::lookup_method(&name, method_name).is_some() => return true,
                None => {}
            }
        }
        own.traits
            .iter()
            .find_map(trait_method)
            .is_some_and(|method| method.is_abstract)
    }

    /// Whether an interface named, or one above it, may give the method a native return type a class implementing
    /// them must keep: one is outside the scanned files, under a `vendor` directory, or declares the method typed.
    pub fn interfaces_may_type_method(&self, interface_fqns: &[&str], method_name: &str) -> bool {
        let method_key = method_name.to_lowercase();
        interface_fqns.iter().any(|interface_fqn| {
            let Some(ancestry) = self.ancestry(interface_fqn) else {
                return true;
            };
            ancestry.iter().any(|name| {
                let Some(declaration) = self.classes.get(name).filter(|declaration| declaration.is_interface) else {
                    return true;
                };
                declaration
                    .file
                    .as_deref()
                    .is_some_and(|file| file.components().any(|part| part.as_os_str() == "vendor"))
                    || declaration
                        .methods
                        .get(&method_key)
                        .is_some_and(|method| !method.return_type.text.is_empty())
            })
        })
    }

    /// The lowercased fully qualified names of the class or interface itself
    /// and every class and interface above it. None when any of them is
    /// unknown or declared twice.
    pub fn ancestry(&self, class_fqn: &str) -> Option<HashSet<String>> {
        let mut ancestry = HashSet::new();
        let mut pending = vec![normalize(class_fqn)];
        while let Some(name) = pending.pop() {
            if ancestry.contains(&name) {
                continue;
            }
            if let Some(declaration) = self.ancestor_class(&name) {
                if declaration.ambiguous {
                    return None;
                }
                if !declaration.parent.is_empty() {
                    pending.push(declaration.parent.clone());
                }
                pending.extend(declaration.interfaces.iter().cloned());
            } else {
                pending.extend(nativeclass::supertypes(&name)?.iter().map(|parent| parent.to_string()));
            }
            ancestry.insert(name);
        }
        Some(ancestry)
    }

    /// Whether an object of the class or interface is callable, as PHPStan reads it: it or a class or interface
    /// above it declares `__invoke()`. False when one of them is unknown.
    pub fn is_invokable(&self, class_fqn: &str) -> bool {
        self.ancestry(class_fqn).is_some_and(|ancestry| {
            ancestry.iter().any(|name| match self.ancestor_class(name) {
                Some(declaration) => declaration.methods.contains_key("__invoke"),
                None => nativeclass::lookup_method(name, "__invoke").is_some(),
            })
        })
    }

    /// Whether a class, interface or trait above the class declares the constant, a trait of the class itself
    /// included. None when one of them is unknown or declared twice, or a trait may declare it.
    pub fn ancestor_declares_constant(&self, class_fqn: &str, constant_name: &str) -> Option<bool> {
        let own = normalize(class_fqn);
        let mut declares = false;
        for name in self.ancestry(&own)? {
            match self.ancestor_class(&name) {
                Some(declaration) => {
                    if declaration.uses_traits && !self.traits_lack_constant(declaration, constant_name) {
                        return None;
                    }
                    declares |= name != own && declaration.constants.contains(constant_name);
                }
                None => declares |= nativeclass::constant_type(&name, constant_name).is_some(),
            }
        }
        Some(declares)
    }
}

/// The lowercased fully qualified names of a list of class names; one the
/// resolver did not resolve becomes a placeholder no lookup finds.
fn resolved_list(names: Option<&[Node<'_>]>) -> Vec<String> {
    names
        .unwrap_or_default()
        .iter()
        .map(|name| normalize(resolved_name(name).unwrap_or("\0unresolved")))
        .collect()
}

impl Collector {
    /// `(touches, known)`: whether a trait declares or writes the property
    /// (without `$`); unknown for a trait not collected once, one using
    /// another trait or writing a computed property name.
    pub fn trait_touches_property(&self, trait_fqn: &str, property_name: &str) -> (bool, bool) {
        if !self.is_trait(trait_fqn) {
            return (false, false);
        }
        match self.trait_properties.get(&normalize(trait_fqn)) {
            Some(Some(properties)) => (properties.contains(property_name), true),
            _ => (false, false),
        }
    }
}

/// Records the declared type of each property of a list without hooks.
fn record_properties(declared: &mut Class, list: &php_parser::ast::StmtPropertyList<'_>) {
    if list.hooks.is_some() {
        record_hooked_properties(declared, list);
        return;
    }
    let is_static = has_modifier_in(list.modifiers.as_deref(), "static");
    let prefix = if is_static { "::" } else { "" };
    let is_private = has_modifier_in(list.modifiers.as_deref(), "private");
    for property in list.props.iter().flatten() {
        if let Node::StmtProperty(property) = property
            && let Some(name) = property_name(property.var.as_ref())
        {
            declared
                .properties
                .insert(format!("{prefix}{name}"), type_of(list.r#type.as_ref()));
            if is_private {
                declared.private_properties.insert(format!("{prefix}{name}"));
            }
            if property.expr.is_some() {
                declared.initialized.insert(format!("{prefix}{name}"));
            }
        }
    }
}

/// Records the declared type of each property of a list with hooks.
fn record_hooked_properties(declared: &mut Class, list: &php_parser::ast::StmtPropertyList<'_>) {
    for property in list.props.iter().flatten() {
        if let Node::StmtProperty(property) = property
            && let Some(name) = property_name(property.var.as_ref())
        {
            declared
                .hooked_properties
                .insert(name.to_string(), type_of(list.r#type.as_ref()));
            if has_modifier_in(list.modifiers.as_deref(), "private") {
                declared.private_properties.insert(name.to_string());
            }
        }
    }
}

/// Records the constructor parameters promoted to properties, those with a
/// modifier and no hooks.
fn record_promoted_properties(declared: &mut Class, params: &[Node<'_>]) {
    for parameter in params {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        if parameter
            .modifiers
            .as_ref()
            .is_none_or(|modifiers| modifiers.is_empty())
            || parameter.hooks.is_some()
        {
            continue;
        }
        if let Some(name) = property_name(parameter.var.as_ref()) {
            declared
                .properties
                .insert(name.to_string(), type_of(parameter.r#type.as_ref()));
            if has_modifier_in(parameter.modifiers.as_deref(), "private") {
                declared.private_properties.insert(name.to_string());
            }
            declared.initialized.insert(name.to_string());
        }
    }
}

fn property_name<'a>(variable: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = variable else {
        return None;
    };
    let name = identifier_name(variable.name.as_ref())?;
    Some(name.strip_prefix('$').unwrap_or(name))
}

/// The properties a trait declares and those it writes through `$this`; None
/// when the trait uses another trait or writes a computed name.
fn trait_touched_properties(node: &php_parser::ast::StmtTrait<'_>) -> Option<HashSet<String>> {
    let mut properties = HashSet::new();
    for statement in node.stmts.iter().flatten() {
        match statement {
            Node::StmtTraitUse(_) => return None,
            Node::StmtPropertyList(member) => {
                for property in member.props.iter().flatten() {
                    if let Node::StmtProperty(property) = property
                        && let Some(Node::ExprVariable(variable)) = &property.var
                        && let Some(Node::Identifier(identifier)) = &variable.name
                    {
                        let name = text(identifier.value);
                        properties.insert(name.strip_prefix('$').unwrap_or(name).to_string());
                    }
                }
            }
            _ => {}
        }
    }
    let mut computed = false;
    let mut record = |target: Option<&Node<'_>>| {
        let mut target = target;
        while let Some(Node::ExprArrayDimFetch(dimension)) = target {
            target = dimension.var.as_ref();
        }
        let Some(Node::ExprPropertyFetch(fetch)) = target else {
            return;
        };
        let is_this = matches!(&fetch.var, Some(Node::ExprVariable(variable))
            if matches!(&variable.name, Some(Node::Identifier(identifier)) if text(identifier.value) == "$this"));
        if !is_this {
            return;
        }
        match &fetch.prop {
            Some(Node::Identifier(identifier)) => {
                properties.insert(text(identifier.value).to_string());
            }
            _ => computed = true,
        }
    };
    for statement in node.stmts.iter().flatten() {
        inspect(statement, &mut |child| {
            match child {
                Node::ExprAssign(n) => record(n.var.as_ref()),
                Node::ExprAssignReference(n) => {
                    record(n.var.as_ref());
                    record(n.expr.as_ref());
                }
                Node::ExprAssignCoalesce(n) => record(n.var.as_ref()),
                Node::ExprAssignConcat(n) => record(n.var.as_ref()),
                Node::ExprAssignPlus(n) => record(n.var.as_ref()),
                Node::ExprAssignMinus(n) => record(n.var.as_ref()),
                Node::ExprAssignMul(n) => record(n.var.as_ref()),
                Node::ExprAssignDiv(n) => record(n.var.as_ref()),
                Node::ExprAssignMod(n) => record(n.var.as_ref()),
                Node::ExprAssignPow(n) => record(n.var.as_ref()),
                Node::ExprAssignBitwiseAnd(n) => record(n.var.as_ref()),
                Node::ExprAssignBitwiseOr(n) => record(n.var.as_ref()),
                Node::ExprAssignBitwiseXor(n) => record(n.var.as_ref()),
                Node::ExprAssignShiftLeft(n) => record(n.var.as_ref()),
                Node::ExprAssignShiftRight(n) => record(n.var.as_ref()),
                Node::ExprPreInc(n) => record(n.var.as_ref()),
                Node::ExprPreDec(n) => record(n.var.as_ref()),
                Node::ExprPostInc(n) => record(n.var.as_ref()),
                Node::ExprPostDec(n) => record(n.var.as_ref()),
                Node::StmtUnset(n) => {
                    for variable in n.vars.iter().flatten() {
                        record(Some(variable));
                    }
                }
                Node::StmtForeach(n) => {
                    record(n.key.as_ref());
                    record(n.var.as_ref());
                }
                _ => {}
            }
            true
        });
    }
    (!computed).then_some(properties)
}

/// The functions that let a body see how many arguments it got.
const ARGUMENT_READERS: [&str; 5] = [
    "func_get_args",
    "func_get_arg",
    "func_num_args",
    "get_defined_vars",
    "debug_backtrace",
];

/// Records which parameters that take a callable are read as an array, or passed on within the class.
fn record_params_read_as_array(method: &mut Method, body: &Node<'_>) {
    let names: HashMap<String, usize> = method
        .params
        .iter()
        .enumerate()
        .filter(|(_, param)| {
            let type_text = param.r#type.text.to_lowercase();
            !param.variadic
                && (type_text.is_empty()
                    || ["callable", "mixed", "object"]
                        .iter()
                        .any(|name| type_text.contains(name)))
        })
        .map(|(position, param)| (param.name.clone(), position))
        .collect();
    if names.is_empty() {
        return;
    }
    let position_of = |node: Option<&Node<'_>>| {
        let Some(Node::ExprVariable(variable)) = node else {
            return None;
        };
        let name = identifier_name(variable.name.as_ref())?;
        names.get(name.strip_prefix('$').unwrap_or(name)).copied()
    };
    inspect(body, &mut |node| {
        let (name, args) = match node {
            Node::ExprArrayDimFetch(fetch) => {
                method.params_read_as_array.extend(position_of(fetch.var.as_ref()));
                return true;
            }
            Node::ExprAssign(assign) => {
                if matches!(assign.var, Some(Node::ExprArray(_) | Node::ExprList(_))) {
                    method.params_read_as_array.extend(position_of(assign.expr.as_ref()));
                }
                return true;
            }
            Node::ExprMethodCall(call) if is_this_variable(call.var.as_ref()) => (call.method.as_ref(), &call.args),
            Node::ExprStaticCall(call) if is_own_class(call.class.as_ref()) => (call.call.as_ref(), &call.args),
            _ => return true,
        };
        let Some(name) = identifier_name(name) else {
            return true;
        };
        for (passed_position, argument) in args.iter().flatten().enumerate() {
            if let Node::Argument(argument) = argument
                && argument.name.is_none()
                && argument.variadic_tkn.is_none()
                && let Some(position) = position_of(argument.expr.as_ref())
            {
                method
                    .params_passed_on
                    .push((position, name.to_string(), passed_position));
            }
        }
        true
    });
}

fn is_this_variable(node: Option<&Node<'_>>) -> bool {
    matches!(node, Some(Node::ExprVariable(variable)) if identifier_name(variable.name.as_ref()) == Some("$this"))
}

fn is_own_class(node: Option<&Node<'_>>) -> bool {
    node.and_then(last_name_part)
        .is_some_and(|name| matches!(name.to_lowercase().as_str(), "self" | "static"))
}

fn reads_arguments(body: &Node<'_>) -> bool {
    let mut found = false;
    inspect(body, &mut |node| {
        match node {
            Node::ExprFunctionCall(call) => {
                let name = call.function.as_ref().and_then(last_name_part);
                if name.is_none_or(|name| ARGUMENT_READERS.contains(&name.to_lowercase().as_str())) {
                    found = true;
                }
            }
            Node::ExprEval(_)
            | Node::ExprInclude(_)
            | Node::ExprIncludeOnce(_)
            | Node::ExprRequire(_)
            | Node::ExprRequireOnce(_) => found = true,
            _ => {}
        }
        true
    });
    found
}

/// The docblock tags that map a Doctrine entity or document, the ones
/// Rector's DoctrineEntityDocumentAnalyser looks for.
const ENTITY_DOCUMENT_MARKERS: [&str; 4] = ["@Document", "@ORM\\Document", "@Entity", "@ORM\\Entity"];

fn is_entity_document(doc: &str) -> bool {
    ENTITY_DOCUMENT_MARKERS.iter().any(|marker| doc.contains(marker))
}

fn has_final(modifiers: Option<&[Node<'_>]>) -> bool {
    modifiers.unwrap_or_default().iter().any(|modifier| {
        matches!(modifier, Node::Identifier(identifier) if text(identifier.value).eq_ignore_ascii_case("final"))
    })
}

fn record_final_constants(declared: &mut Class, constant_list: &php_parser::ast::StmtClassConstList<'_>) {
    if !has_final(constant_list.modifiers.as_deref()) {
        return;
    }
    for constant in constant_list.consts.iter().flatten() {
        if let Node::StmtConstant(constant) = constant
            && let Some(name) = identifier_name(constant.name.as_ref())
        {
            declared.final_constants.insert(name.to_string());
        }
    }
}

/// The default as written when it is portable - a literal, a float or an array of such - and holds no comment;
/// empty otherwise.
fn default_source(expr: &Node<'_>) -> String {
    if !is_portable_value(expr) {
        return String::new();
    }
    let mut printer = php_parser::visitor::printer::Printer::new(Vec::new())
        .with_state(php_parser::visitor::printer::PrinterState::Php);
    if printer.print(expr).is_err() {
        return String::new();
    }
    let printed = String::from_utf8_lossy(&printer.into_inner()).trim().to_string();
    // a comment inside the default would travel along with it
    if printed.contains("/*") || printed.contains("//") || printed.contains('#') {
        return String::new();
    }
    printed
}

fn is_portable_value(expr: &Node<'_>) -> bool {
    match expr {
        Node::ScalarDnumber(_) => true,
        Node::ExprUnaryMinus(minus) => {
            matches!(minus.expr, Some(Node::ScalarDnumber(_))) || literal_of(expr).kind != LiteralKind::NotLiteral
        }
        Node::ExprArray(array) => array.items.iter().flatten().all(|item| {
            let Node::ExprArrayItem(item) = item else {
                return false;
            };
            if item.ellipsis_tkn.is_some() || item.ampersand_tkn.is_some() {
                return false;
            }
            // the empty item a trailing comma leaves
            if item.val.is_none() && item.key.is_none() {
                return true;
            }
            item.key.as_ref().is_none_or(is_portable_value) && item.val.as_ref().is_some_and(is_portable_value)
        }),
        _ => literal_of(expr).kind != LiteralKind::NotLiteral,
    }
}

impl Collector {
    /// Whether the class is marked #[Attribute]; none when it is not collected, declared twice or an interface.
    pub fn is_attribute_class(&self, class_fqn: &str) -> Option<bool> {
        let declaration = self.class(&normalize(class_fqn))?;
        (!declaration.ambiguous && !declaration.is_interface).then_some(declaration.is_attribute)
    }

    /// The flags of a class marked #[Attribute], such as `Attribute::TARGET_PROPERTY | Attribute::TARGET_METHOD`;
    /// none when the class is not collected, declared twice, not marked or its flags are not a literal combination
    /// of Attribute constants.
    pub fn attribute_flags(&self, class_fqn: &str) -> Option<u32> {
        let declaration = self.class(&normalize(class_fqn))?;
        if declaration.ambiguous || declaration.is_interface || !declaration.is_attribute {
            return None;
        }
        declaration.attribute_flags
    }

    /// Whether a call to the method on the class fails for want of a declaration: the class and all its ancestors
    /// are known, use no trait, and none declares the method or `__call`.
    pub fn proves_method_missing(&self, class_fqn: &str, method_name: &str) -> bool {
        match self.class(&normalize(class_fqn)) {
            Some(current) if !current.ambiguous && !current.is_interface => {}
            _ => return false,
        }
        let Some(ancestry) = self.ancestry(class_fqn) else {
            return false;
        };
        let method_key = method_name.to_lowercase();
        ancestry.iter().all(|name| {
            self.class(name).is_some_and(|declaration| {
                !declaration.uses_traits
                    && !declaration.methods.contains_key(&method_key)
                    && !declaration.methods.contains_key("__call")
            })
        })
    }

    /// Whether the collected class extends one of the native throwables, named in lowercase, and nothing in
    /// between declares a constructor.
    pub fn inherits_native_constructor(&self, class_fqn: &str, natives: &[&str]) -> bool {
        let mut seen = HashSet::new();
        let mut name = normalize(class_fqn);
        while seen.insert(name.clone()) {
            let Some(declaration) = self.class(&name) else {
                return natives.contains(&name.as_str()) && seen.len() > 1;
            };
            if declaration.ambiguous || declaration.uses_traits || declaration.methods.contains_key("__construct") {
                return false;
            }
            name = declaration.parent.clone();
        }
        false
    }

    /// The method the interfaces of a parentless class declare. None when the
    /// class has a parent, an interface above it is unknown or declared twice,
    /// or not exactly one interface declares the method.
    pub fn interface_method(&self, class_fqn: &str, method_name: &str) -> Option<&Method> {
        let current = self.class(&normalize(class_fqn))?;
        if current.ambiguous || current.is_interface || !current.parent.is_empty() {
            return None;
        }
        let ancestry = self.ancestry(class_fqn)?;
        let method_key = method_name.to_lowercase();
        let mut found = None;
        for name in &ancestry {
            let Some(declaration) = self.class(name).filter(|declaration| declaration.is_interface) else {
                continue;
            };
            if let Some(method) = declaration.methods.get(&method_key) {
                if found.is_some() {
                    return None;
                }
                found = Some(method);
            }
        }
        found
    }

    /// Like [`Collector::ancestor_declares_method`], with every unknown
    /// ancestor missing picks taken for a class that does not exist, which
    /// declares nothing.
    pub fn ancestor_declares_method_without(
        &self,
        class_fqn: &str,
        method_name: &str,
        missing: &dyn Fn(&str) -> bool,
    ) -> Option<bool> {
        let ancestry = self.ancestry_without(class_fqn, missing)?;
        let own = normalize(class_fqn);
        let method_key = method_name.to_lowercase();
        let mut declared = false;
        for name in ancestry {
            if name == own {
                continue;
            }
            let Some(declaration) = self.class(&name) else {
                if missing(&name) {
                    continue;
                }
                return None;
            };
            if declaration.uses_traits {
                return None;
            }
            declared |= declaration.methods.contains_key(&method_key);
        }
        Some(declared)
    }

    /// Like [`Collector::ancestry`], with the unknown names missing picks as leaves.
    fn ancestry_without(&self, class_fqn: &str, missing: &dyn Fn(&str) -> bool) -> Option<HashSet<String>> {
        let mut ancestry = HashSet::new();
        let mut pending = vec![normalize(class_fqn)];
        while let Some(name) = pending.pop() {
            if ancestry.contains(&name) {
                continue;
            }
            if let Some(declaration) = self.class(&name) {
                if declaration.ambiguous {
                    return None;
                }
                if !declaration.parent.is_empty() {
                    pending.push(declaration.parent.clone());
                }
                pending.extend(declaration.interfaces.iter().cloned());
            } else if let Some(parents) = nativeclass::supertypes(&name) {
                pending.extend(parents.iter().map(|parent| parent.to_string()));
            } else if !missing(&name) {
                return None;
            }
            ancestry.insert(name);
        }
        Some(ancestry)
    }
}

/// Records the names of the constants a class declares.
fn record_constants(declared: &mut Class, constant_list: &php_parser::ast::StmtClassConstList<'_>) {
    for constant in constant_list.consts.iter().flatten() {
        if let Node::StmtConstant(constant) = constant
            && let Some(name) = identifier_name(constant.name.as_ref())
        {
            declared.constants.insert(name.to_string());
        }
    }
}

/// The constants of a class in order, each with its value as PHPStan describes it when it is a literal.
fn constant_values(statements: &[Node<'_>]) -> Vec<(String, Option<String>)> {
    let mut values = Vec::new();
    for statement in statements {
        let Node::StmtClassConstList(list) = statement else {
            continue;
        };
        for constant in list.consts.iter().flatten() {
            let Node::StmtConstant(constant) = constant else {
                continue;
            };
            let Some(name) = identifier_name(constant.name.as_ref()) else {
                continue;
            };
            let literal = constant.expr.as_ref().map(literal_of).unwrap_or_default();
            let value = match literal.kind {
                LiteralKind::String => Some(format!(
                    "'{}'",
                    literal.value.replace('\\', "\\\\").replace('\'', "\\'")
                )),
                LiteralKind::Int | LiteralKind::Bool => Some(literal.value),
                LiteralKind::Null => Some("null".to_string()),
                LiteralKind::NotLiteral | LiteralKind::EmptyArray => None,
            };
            values.push((name.to_string(), value));
        }
    }
    values
}

/// Records what each constant of the list holds, for a class of the given
/// fully qualified name.
fn record_class_constants(declared: &mut Class, list: &php_parser::ast::StmtClassConstList<'_>, class_fqn: &str) {
    let namespace = class_fqn
        .strip_prefix('\\')
        .unwrap_or(class_fqn)
        .rsplit_once('\\')
        .map_or("", |(namespace, _)| namespace);
    let native = type_of(list.r#type.as_ref());
    let typed_int = native.text.eq_ignore_ascii_case("int");
    let declared_type = list.r#type.is_some().then_some(native.source);
    let mut visibility = "public".to_string();
    for modifier in list.modifiers.iter().flatten() {
        if let Node::Identifier(identifier) = modifier {
            let value = text(identifier.value).to_lowercase();
            if matches!(value.as_str(), "public" | "protected" | "private") {
                visibility = value;
            }
        }
    }
    for constant in list.consts.iter().flatten() {
        let Node::StmtConstant(constant) = constant else {
            continue;
        };
        let Some(name) = identifier_name(constant.name.as_ref()) else {
            continue;
        };
        let mut recorded = ClassConstant {
            visibility: visibility.clone(),
            value_source: constant.expr.as_ref().map(default_source).unwrap_or_default(),
            is_int: typed_int
                || constant
                    .expr
                    .as_ref()
                    .is_some_and(|expr| literal_of(expr).kind == LiteralKind::Int),
            type_name: declared_type
                .clone()
                .unwrap_or_else(|| value_type(constant.expr.as_ref()).to_string()),
            value_type: match constant.expr.as_ref() {
                Some(Node::ExprConstFetch(fetch)) => {
                    match single_name_part(fetch.r#const.as_ref()).map(|part| text(part.value).to_ascii_lowercase()) {
                        Some(name) if name == "true" => "true",
                        Some(name) if name == "false" => "false",
                        Some(name) if name == "null" => "null",
                        _ => "",
                    }
                }
                value => value_type(value),
            },
            is_non_numeric_string: constant.expr.as_ref().is_some_and(is_non_numeric_string),
            fetched: constant
                .expr
                .as_ref()
                .and_then(|expr| fetched_constant(expr, class_fqn)),
            ..ClassConstant::default()
        };
        if let Some(Node::ExprArray(array)) = &constant.expr {
            record_items(&mut recorded, array, namespace);
        }
        declared.class_constants.insert(name.to_string(), recorded);
    }
}

/// The type of a constant's literal value, empty for any other value.
fn value_type(value: Option<&Node<'_>>) -> &'static str {
    match value {
        Some(Node::ScalarString(_) | Node::ExprBinaryConcat(_)) => "string",
        Some(Node::ScalarLnumber(_)) => "int",
        Some(Node::ScalarDnumber(_)) => "float",
        Some(Node::ExprArray(_)) => "array",
        Some(Node::ExprUnaryMinus(minus)) => match minus.expr.as_ref() {
            Some(Node::ScalarLnumber(_)) => "int",
            Some(Node::ScalarDnumber(_)) => "float",
            _ => "",
        },
        Some(Node::ExprClassConstFetch(fetch))
            if identifier_name(fetch.r#const.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("class")) =>
        {
            "string"
        }
        Some(expr @ Node::ExprConstFetch(_)) if literal_of(expr).kind == LiteralKind::Bool => "bool",
        _ => "",
    }
}

/// Whether an expression is a string literal PHP never reads as a number, or a class name.
pub(crate) fn is_non_numeric_string(expr: &Node<'_>) -> bool {
    match expr {
        Node::ScalarString(literal) => phpstring::is_non_numeric_literal(literal.value.unwrap_or_default()),
        Node::ExprClassConstFetch(fetch) => {
            identifier_name(fetch.r#const.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("class"))
        }
        _ => false,
    }
}

/// The class and the name of the constant a constant value fetches; None for any other value.
fn fetched_constant(value: &Node<'_>, class_fqn: &str) -> Option<(String, String)> {
    let Node::ExprClassConstFetch(fetch) = value else {
        return None;
    };
    let name = identifier_name(fetch.r#const.as_ref())?;
    let class = resolved_name(fetch.class.as_ref()?)?;
    match class.to_ascii_lowercase().as_str() {
        "self" => Some((class_fqn.to_string(), name.to_string())),
        "class" | "parent" | "static" => None,
        _ => Some((class.to_string(), name.to_string())),
    }
}

/// Prints the items of a list of plain values, leaving the items empty when
/// any item is keyed, spread, by reference or anything but a literal or a
/// constant fetch that reads the same from another class.
fn record_items(recorded: &mut ClassConstant, array: &php_parser::ast::ExprArray<'_>, namespace: &str) {
    let mut items = Vec::new();
    for item in array.items.iter().flatten() {
        let Node::ExprArrayItem(item) = item else {
            continue;
        };
        let Some(value) = &item.val else {
            continue;
        };
        if item.key.is_some() || item.ellipsis_tkn.is_some() || item.ampersand_tkn.is_some() {
            return;
        }
        let Some(printed) = portable_value(recorded, value, namespace) else {
            recorded.class_references.clear();
            recorded.unqualified_constants.clear();
            return;
        };
        items.push(printed);
    }
    recorded.items = items;
}

fn portable_value(recorded: &mut ClassConstant, value: &Node<'_>, namespace: &str) -> Option<String> {
    match value {
        Node::ScalarString(literal) => literal.minus_tkn.is_none().then(|| text(literal.value).to_string()),
        Node::ScalarLnumber(literal) => Some(text(literal.value).to_string()),
        Node::ScalarDnumber(literal) => Some(text(literal.value).to_string()),
        Node::ExprConstFetch(fetch) => match &fetch.r#const {
            Some(name @ Node::NameFullyQualified(_)) => Some(format!("\\{}", name_text(name))),
            Some(name @ Node::Name(_)) => {
                let text = name_text(name);
                if text.contains('\\') {
                    return None;
                }
                if !namespace.is_empty() {
                    recorded.unqualified_constants.push(format!("{namespace}\\{text}"));
                }
                Some(text)
            }
            _ => None,
        },
        Node::ExprClassConstFetch(fetch) => {
            let constant = identifier_name(fetch.r#const.as_ref())?;
            let class = fetch.class.as_ref()?;
            if !matches!(class, Node::Name(_) | Node::NameFullyQualified(_)) {
                return None;
            }
            let class_fqn = resolved_name(class)?;
            let class_fqn = class_fqn.strip_prefix('\\').unwrap_or(class_fqn);
            if matches!(class_fqn.to_lowercase().as_str(), "" | "self" | "static" | "parent") {
                return None;
            }
            recorded
                .class_references
                .push((class_fqn.to_string(), constant.to_string()));
            Some(format!("\\{class_fqn}::{constant}"))
        }
        _ => None,
    }
}

/// The constants a trait declares, and the traits it uses by lowercased fully qualified name.
type TraitConstants = (HashSet<String>, Vec<String>);

impl Collector {
    /// The constant that holds the value of a class constant: itself, or the one it fetches in the end.
    pub fn valued_constant(&self, class_fqn: &str, constant_name: &str) -> Option<&ClassConstant> {
        let mut constant = self.class_constant(class_fqn, constant_name)?;
        // a constant fetching itself never ends
        for _ in 0..MAX_FETCHED_CONSTANTS {
            let Some((class, name)) = &constant.fetched else {
                return Some(constant);
            };
            constant = self.class_constant(class, name)?;
        }
        None
    }

    /// The constant an object of the class reads by the name: its own
    /// declaration, else the first one walking up its parents. One of an interface
    /// is only read from its own declaration. None when a
    /// class on the way is unknown or declared twice, uses a trait that may declare it, or when
    /// nothing declares the constant.
    pub fn class_constant(&self, class_fqn: &str, constant_name: &str) -> Option<&ClassConstant> {
        let mut seen = HashSet::new();
        let mut name = normalize(class_fqn);
        while !name.is_empty() {
            if !seen.insert(name.clone()) {
                return None;
            }
            let declaration = self.class(&name)?;
            if declaration.ambiguous {
                return None;
            }
            if let Some(constant) = declaration.class_constants.get(constant_name) {
                return Some(constant);
            }
            if declaration.is_interface {
                return None;
            }
            if declaration.uses_traits && !self.traits_lack_constant(declaration, constant_name) {
                return None;
            }
            name.clone_from(&declaration.parent);
        }
        None
    }

    /// Whether no trait the class uses, nor a trait those use, declares a constant by the name, and none is declared
    /// twice.
    fn traits_lack_constant(&self, declaration: &Class, constant_name: &str) -> bool {
        let mut seen = HashSet::new();
        let mut pending: Vec<&String> = declaration.traits.iter().collect();
        while let Some(trait_name) = pending.pop() {
            if !seen.insert(trait_name) {
                continue;
            }
            match self.trait_constants.get(trait_name) {
                Some(Some((constants, used))) if !constants.contains(constant_name) => pending.extend(used),
                // a trait no file declares, as of a vendor package, counts as declaring none
                None => {}
                _ => return false,
            }
        }
        !declaration.traits.is_empty()
    }

    fn record_trait_constants(&mut self, trait_key: String, node: &StmtTrait<'_>) {
        if let Some(existing) = self.trait_constants.get_mut(&trait_key) {
            *existing = None;
            return;
        }
        let mut constants = HashSet::new();
        let mut used = Vec::new();
        for statement in node.stmts.iter().flatten() {
            match statement {
                Node::StmtTraitUse(trait_use) => used.extend(resolved_list(trait_use.traits.as_deref())),
                Node::StmtClassConstList(list) => {
                    for constant in list.consts.iter().flatten() {
                        if let Node::StmtConstant(constant) = constant
                            && let Some(name) = identifier_name(constant.name.as_ref())
                        {
                            constants.insert(name.to_string());
                        }
                    }
                }
                _ => {}
            }
        }
        self.trait_constants.insert(trait_key, Some((constants, used)));
    }

    /// The scalar a constant the collected files declare with `const` holds, by fully qualified name.
    pub fn constant_scalar(&self, constant_fqn: &str) -> Option<ConstantScalar> {
        *self.constant_scalars.get(constant_fqn.trim_start_matches('\\'))?
    }

    fn record_constant(&mut self, name: &str, scalar: Option<ConstantScalar>) {
        self.constant_scalars
            .entry(name.trim_start_matches('\\').to_string())
            .and_modify(|known| {
                *known = known
                    .zip(scalar)
                    .filter(|(known, other)| known.type_name == other.type_name)
                    .map(|(known, other)| ConstantScalar {
                        is_zero: known.is_zero && other.is_zero,
                        ..known
                    });
            })
            .or_insert(scalar);
    }

    /// Whether a collected file declares the namespaced constant with `const`.
    pub fn declares_constant(&self, constant_fqn: &str) -> bool {
        self.namespaced_constants.contains(&normalize(constant_fqn))
    }

    /// Whether the class, or a parent up its chain, is proven to declare the
    /// constant. A trait use, an interface or an unknown class proves nothing.
    pub fn declares_class_constant(&self, class_fqn: &str, constant_name: &str) -> bool {
        let mut seen = HashSet::new();
        let mut name = normalize(class_fqn);
        while !name.is_empty() {
            if !seen.insert(name.clone()) {
                return false;
            }
            let Some(declaration) = self.class(&name) else {
                return false;
            };
            if declaration.ambiguous || declaration.is_interface {
                return false;
            }
            if declaration.constants.contains(constant_name) {
                return true;
            }
            if declaration.uses_traits {
                return false;
            }
            name.clone_from(&declaration.parent);
        }
        false
    }
}

impl ClassHierarchy for Collector {
    fn is_unique(&self, class_fqn: &str) -> bool {
        self.class(&normalize(class_fqn))
            .is_some_and(|declaration| !declaration.ambiguous)
    }

    fn is_subtype_of(&self, class_fqn: &str, ancestor_fqn: &str) -> bool {
        Collector::is_subtype_of(self, class_fqn, ancestor_fqn)
    }

    fn signatures(&self) -> Option<&Collector> {
        Some(self)
    }
}

/// The native type of the literal a class constant declared anywhere in the project holds, by the class's fully
/// qualified name and the constant name.
pub type ConstantLookup = std::sync::Arc<dyn Fn(&str, &str) -> Option<String> + Send + Sync>;

#[cfg(test)]
mod tests {
    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::visitor::nsresolver::resolve_names;
    use php_parser::{Config, parse};

    use super::*;

    fn collect(sources: &[&str]) -> Collector {
        let mut collector = Collector::new();
        for source in sources {
            let arena = Arena::new();
            let config = Config {
                version: Some(Version::new(8, 3)),
            };
            let result = parse(&arena, source.as_bytes(), config).expect("supported version");
            assert!(result.errors.is_empty(), "parse errors: {:?}", result.errors);
            let mut root = result.root.expect("root node");
            resolve_names(&arena, &mut root);
            collector.collect(&root);
        }
        collector
    }

    #[test]
    fn reads_the_method_tags_of_a_class() {
        let collector = collect(&[r#"<?php
/**
 * @method void magicMethod()
 * @method static int counted(int $limit)
 * @method (int|string) parsed()
 * @methods notATag()
 */
class SomeClass {}
class PlainClass {}"#]);
        assert_eq!(
            collector.method_tags("SomeClass"),
            Some(["magicMethod".to_string(), "counted".to_string(), "parsed".to_string()].as_slice())
        );
        assert_eq!(collector.method_tags("PlainClass"), Some([].as_slice()));
        assert_eq!(collector.method_tags("MissingClass"), None);
    }

    /// The return type of the function each call of the source reaches, `-` for none, in source order.
    fn called_return_types(collector: &Collector, source: &str) -> Vec<String> {
        crate::testing::with_root(source, |_, root| {
            let mut found = Vec::new();
            inspect(root, &mut |node| {
                if let Node::ExprFunctionCall(call) = node {
                    let called = call.function.as_ref().and_then(|name| collector.called_function(name));
                    found.push(called.map_or("-".to_string(), |called| called.return_type.source.clone()));
                }
                true
            });
            found
        })
    }

    #[test]
    fn resolves_a_called_function_as_php_does() {
        let collector = collect(&[
            "<?php\nif (! function_exists('helper')) {\n    function helper(): string { return ''; }\n}\nfunction shadowed(): int { return 1; }",
            "<?php\nnamespace App;\nfunction shadowed(): bool { return true; }\nfunction own(): float { return 1.0; }",
        ]);
        assert_eq!(
            called_return_types(
                &collector,
                "<?php\nnamespace App;\nhelper(); \\helper(); shadowed(); \\shadowed(); own(); Other\\own(); strlen('a'); missing();",
            ),
            ["string", "string", "bool", "int", "float", "-", "-", "-"]
        );
        assert_eq!(
            called_return_types(&collector, "<?php\nhelper(); shadowed(); App\\own(); own();"),
            ["string", "int", "float", "-"]
        );
    }

    #[test]
    fn absorbs_a_class_member_of_a_union_into_its_ancestor() {
        let collector = collect(&["<?php\nnamespace App;\nclass Base {}\nclass Child extends Base {}\nclass Other {}"]);
        for (source, expected) in [
            (r"\App\Base|\App\Child", r"\App\Base"),
            (r"\App\Child|\App\Base|string", r"\App\Base|string"),
            (r"\App\Child|\App\Other", r"\App\Child|\App\Other"),
            (r"\App\Child|\Throwable", r"\App\Child|\Throwable"),
            (r"\App\Child|\App\Base|null", r"?\App\Base"),
            (r"\App\Child|null", r"\App\Child|null"),
            (r"?\App\Child", r"?\App\Child"),
            ("string|int", "string|int"),
        ] {
            assert_eq!(collector.absorb_subtypes(source), expected, "{source}");
        }
    }

    #[test]
    fn is_subtype_of_builtin_classes() {
        let collector = collect(&["<?php\nnamespace App;\nclass Failure extends \\RuntimeException {}"]);
        assert!(collector.is_subtype_of("RuntimeException", "Throwable"));
        assert!(collector.is_subtype_of(r"App\Failure", "Throwable"));
        assert!(collector.is_subtype_of(r"App\Failure", "Stringable"));
        assert!(collector.is_subtype_of("ReflectionEnum", "Reflector"));
        assert!(!collector.is_subtype_of(r"App\Failure", "Error"));
        let ancestry = collector.ancestry(r"App\Failure").expect("known ancestry");
        assert!(ancestry.contains("throwable"));
    }

    #[test]
    fn function_raw_doc_return_type() {
        let collector = collect(&[r#"<?php
namespace Cake\Core;
if (!function_exists('Cake\Core\namespaceSplit')) {
    /**
     * Split the namespace from the classname.
     *
     * @param string $class The full class name.
     * @return array{0: string, 1: string} Array with 2 indexes.
     */
    function namespaceSplit(string $class): array
    {
        return ['', $class];
    }
}
/**
 * @return array<string>
 * @phpstan-return non-empty-list<string>
 */
function names(): array
{
    return ['a'];
}
function bare(): array
{
    return [];
}
"#]);
        let raw = |name: &str| {
            collector
                .function(name)
                .map(|function| function.raw_doc_return_type.clone())
        };
        assert_eq!(
            raw("Cake\\Core\\namespaceSplit").as_deref(),
            Some("array{0: string, 1: string}")
        );
        assert_eq!(raw("Cake\\Core\\names").as_deref(), Some("non-empty-list<string>"));
        assert_eq!(raw("Cake\\Core\\bare").as_deref(), Some(""));
    }

    #[test]
    fn attribute_flags() {
        let collector = collect(&[r#"<?php
namespace App;
use Attribute;
#[Attribute]
final class Bare {}
#[\Attribute(\Attribute::TARGET_PROPERTY | Attribute::TARGET_METHOD | Attribute::IS_REPEATABLE)]
final class Targeted {}
#[Attribute(flags: 1)]
final class Named {}
#[Attribute(self::FLAGS)]
final class Computed {}
final class Plain {}"#]);

        for (class, expected) in [(r"App\Bare", 63), (r"App\Targeted", 76), (r"App\Named", 1)] {
            assert_eq!(collector.attribute_flags(class), Some(expected), "{class}");
        }
        for class in [r"App\Computed", r"App\Plain", r"App\Missing"] {
            assert_eq!(collector.attribute_flags(class), None, "{class}");
        }
    }

    #[test]
    fn declared_method_reads_the_method_a_trait_brings_in() {
        // symfony/symfony src/Symfony/Component/Security/Http/AccessToken/Oidc/OidcTokenHandler.php
        let collector = collect(&[r#"<?php
namespace App;
class Base { public function make(): int { return 1; } }
trait Makes { public function make(): string { return ''; } }
trait Nested { use Makes; }
trait AlsoMakes { public function make(): float { return 1.0; } }
class Handler extends Base { use Makes; }
class Deep extends Base { use Nested; }
class Twice extends Base { use Makes, AlsoMakes; }
class Unknown extends Base { use \Vendor\Missing; }"#]);
        let returned = |class: &str| {
            collector
                .declared_method(class, "make")
                .map(|method| method.return_type.source.clone())
        };
        // the trait's method wins over the parent's, through a trait it uses too
        assert_eq!(returned(r"App\Handler").as_deref(), Some("string"));
        assert_eq!(returned(r"App\Deep").as_deref(), Some("string"));
        // two traits declaring it need an `insteadof`, an unknown one may declare it
        assert_eq!(returned(r"App\Twice"), None);
        assert_eq!(returned(r"App\Unknown"), None);
    }

    #[test]
    fn declared_method_reads_the_method_an_extended_interface_declares() {
        // symfony/symfony src/Symfony/Component/Cache/Adapter/TagAwareAdapter.php
        let collector = collect(&[r#"<?php
namespace App;
interface Pool { public function commit(): bool; }
interface OtherPool { public function commit(): int; }
interface Adapter extends Pool { public function clear(): bool; }
interface Nested extends Adapter {}
interface Both extends Pool, OtherPool {}
interface Unknown extends \Vendor\Missing {}"#]);
        let returned = |class: &str| {
            collector
                .declared_method(class, "commit")
                .map(|method| method.return_type.source.clone())
        };
        assert_eq!(returned(r"App\Adapter").as_deref(), Some("bool"));
        assert_eq!(returned(r"App\Nested").as_deref(), Some("bool"));
        // two interfaces disagreeing on the return type, an unknown one may declare it
        assert_eq!(returned(r"App\Both"), None);
        assert_eq!(returned(r"App\Unknown"), None);
    }

    #[test]
    fn declared_method_of_a_trait_a_parent_uses() {
        let collector = collect(&[r"<?php
trait Mails { public static function getMails(): array {} private function hidden(): int {} }
class Base { use Mails; }
class Child extends Base {}
class Broken extends Base2 {}
class Base2 { use Unknown; }"]);
        let returned = |class: &str, method: &str| {
            collector
                .declared_method(class, method)
                .map(|method| method.return_type.source.as_str())
        };
        assert_eq!(returned("Child", "getMails"), Some("array"));
        assert_eq!(returned("Child", "hidden"), None);
        assert_eq!(returned("Broken", "getMails"), None);
    }

    #[test]
    fn parent_method() {
        let collector = collect(&[
            r#"<?php
namespace App;
class Base
{
    protected function run(int $count = 10, ?Item $item = null, string $name = 'it\'s', $other = 1.5) {}
    public function reads() { return func_get_args(); }
}"#,
            r#"<?php
namespace App;
class Middle extends Base {}
class Child extends Middle {}
class WithTrait extends Base { use SomeTrait; }
class Below extends WithTrait {}
class Orphan extends \Vendor\Unknown {}
class Failure extends \RuntimeException {}"#,
        ]);

        let method = collector
            .parent_method(r"App\Child", "RUN")
            .expect("expected Base::run to be reached through Middle");
        assert!(
            method.visibility == "protected" && method.params.len() == 4,
            "{method:?}"
        );
        assert!(
            method.params[0]
                .default
                .identical(&Literal::new(LiteralKind::Int, "10"))
        );
        assert_eq!(method.params[1].r#type.text, r"?app\item");
        assert_eq!(method.params[1].default.kind, LiteralKind::Null);
        assert_eq!(method.params[2].default.value, "it's");
        assert_eq!(
            method.params[3].default.kind,
            LiteralKind::NotLiteral,
            "a float is not a literal"
        );

        assert!(
            collector.parent_method(r"App\Below", "run").is_none(),
            "a parent trait may declare it"
        );
        assert!(
            collector.parent_method(r"App\Orphan", "run").is_none(),
            "unknown parent"
        );
        let constructor = collector.parent_method(r"App\Failure", "__construct");
        assert_eq!(
            constructor.map(|method| method.params.len()),
            Some(3),
            "builtin exception constructor"
        );
    }

    #[test]
    fn ambiguous_class() {
        let collector = collect(&["<?php\nclass Twice {}\nclass Twice {}\nclass Child extends Twice {}"]);
        assert!(collector.parent_method("Child", "run").is_none());
        assert!(!collector.is_class("Twice"));
    }

    #[test]
    fn sources() {
        let collector = collect(&[r#"<?php
namespace App;
class Base
{
    public function run(?Item $item, int|(Countable&Iterator) $mixed, array $list = ['a' => 1.5, 2], $self = self::NAME, self $own = null) {}
}
class Child extends Base {}"#]);

        let method = collector
            .parent_method(r"App\Child", "run")
            .expect("expected Base::run");
        let expected_types = [r"?\App\Item", r"int|(\App\Countable&\App\Iterator)", "array", "", ""];
        for (parameter, expected) in method.params.iter().zip(expected_types) {
            assert_eq!(parameter.r#type.source, expected, "param {}", parameter.name);
        }
    }

    #[test]
    fn method_and_declared_method() {
        let collector = collect(&[r#"<?php
namespace App;
interface Runs { public function run($foo); }
abstract class Base { public function base() {} }
class Child extends Base { public function own(): void {} }
class Mixed extends Base { use Helps; }"#]);

        assert_eq!(
            collector.method(r"App\Child", "OWN").map(|method| method.name.as_str()),
            Some("own")
        );
        assert_eq!(
            collector
                .method(r"\App\Child", "base")
                .map(|method| method.name.as_str()),
            Some("base")
        );
        assert!(
            collector.method(r"App\Runs", "run").is_none(),
            "method() reads classes only"
        );
        assert_eq!(
            collector
                .declared_method(r"App\Runs", "run")
                .map(|method| method.params.len()),
            Some(1)
        );
        assert!(
            collector.declared_method(r"App\Mixed", "base").is_none(),
            "a trait may bring it in"
        );
        assert_eq!(
            collector
                .declared_method(r"App\Child", "own")
                .map(|method| method.return_type.text.as_str()),
            Some("void")
        );
    }

    #[test]
    fn is_class() {
        let collector = collect(&["<?php\nnamespace App;\ninterface Runs {}\nclass Plain {}"]);
        assert!(collector.is_class(r"App\Plain"));
        assert!(collector.is_class(r"\RuntimeException"));
        assert!(!collector.is_class(r"App\Runs"));
        assert!(!collector.is_class("Throwable"));
        assert!(!collector.is_class(r"App\Missing"));
    }

    #[test]
    fn is_trait() {
        let collector = collect(&[
            "<?php\nnamespace App;\ntrait Logs {}\nclass Service {}\ntrait Twice {}",
            "<?php\nnamespace App;\ntrait Twice {}",
        ]);

        assert!(collector.is_trait(r"\App\Logs"));
        assert!(!collector.is_trait(r"App\Service"));
        assert!(!collector.is_trait(r"App\Twice"));
        assert!(!collector.is_trait(r"App\Missing"));
    }

    #[test]
    fn merge_matches_collecting_in_one_collector() {
        let first = "<?php\nnamespace App;\ntrait Logs {}\ntrait Twice {}\nclass Once { public function run(int $id) {} }\nclass Dup {}\nfunction twice() {}";
        let second = "<?php\nnamespace App;\ntrait Twice {}\nclass Dup {}\nfunction twice() {}\nfunction once() {}";
        let mut merged = collect(&[first]);
        merged.merge(collect(&[second]));

        assert!(merged.is_trait(r"App\Logs"));
        assert!(!merged.is_trait(r"App\Twice"));
        assert!(merged.is_class(r"App\Once"));
        assert!(merged.method(r"App\Once", "run").is_some());
        assert!(!merged.is_class(r"App\Dup"));
        assert!(merged.function(r"App\twice").is_none());
        assert!(merged.function(r"App\once").is_some());
    }

    #[test]
    fn is_readonly_class() {
        let collector = collect(&["<?php\nnamespace App;\nreadonly abstract class Frozen {}\nclass Open {}"]);

        assert!(collector.is_readonly_class(r"App\Frozen"));
        assert!(!collector.is_readonly_class(r"App\Open"));
        assert!(!collector.is_readonly_class(r"App\Missing"));
    }

    #[test]
    fn int_literals() {
        assert_eq!(int_literal("0x1F", false), Literal::new(LiteralKind::Int, "31"));
        assert_eq!(int_literal("010", true), Literal::new(LiteralKind::Int, "-8"));
        assert_eq!(int_literal("1_000", false), Literal::new(LiteralKind::Int, "1000"));
        assert_eq!(int_literal("9223372036854775808", false).kind, LiteralKind::NotLiteral);
    }

    #[test]
    fn is_instantiable_without_arguments() {
        let collector = collect(&[r#"<?php
namespace App;
/**
 * @ORM\Entity
 */
class Plain {}
class OptionalConstructor { public function __construct(int $count = 1, string ...$names) {} }
class RequiredConstructor { public function __construct(int $count) {} }
class PrivateConstructor { private function __construct() {} }
abstract class AbstractBase {}
class ChildOfRequired extends RequiredConstructor {}
class ChildOfVendor extends \Vendor\Base {}
class WithTrait { use SomeTrait; }
interface SomeInterface {}"#]);
        let expected = [
            (r"App\Plain", true),
            (r"\App\OptionalConstructor", true),
            (r"App\RequiredConstructor", false),
            (r"App\PrivateConstructor", false),
            (r"App\AbstractBase", false),
            (r"App\ChildOfRequired", false),
            (r"App\ChildOfVendor", false),
            (r"App\WithTrait", false),
            (r"App\SomeInterface", false),
        ];
        for (class_name, instantiable) in expected {
            assert_eq!(
                collector.is_instantiable_without_arguments(class_name),
                instantiable,
                "{class_name}"
            );
        }
    }

    #[test]
    fn is_entity_document() {
        let collector = collect(&[r#"<?php
namespace App;
/**
 * @ORM\Entity
 */
class Entity {}
/**
 * @Document
 */
class Document {}
/**
 * A plain service.
 */
class Service {}"#]);
        let expected = [
            (r"App\Entity", true),
            (r"App\Document", true),
            (r"App\Service", false),
            (r"App\Missing", false),
        ];
        for (class_name, entity) in expected {
            assert_eq!(collector.is_entity_document(class_name), entity, "{class_name}");
        }
    }
}
