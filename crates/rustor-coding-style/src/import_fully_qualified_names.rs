//! Rewrites a fully qualified class name in a typeable position, or a qualified
//! name relative to the namespace, into a short name backed by a `use`
//! import, in a single semicolon-form namespace or a file without one, when the
//! short name is unambiguous. In a single braced namespace only the names needing no
//! import are shortened. Docblock tag types are shortened for known
//! classes. A class under a namespace of partial_imports is written under that namespace,
//! which is imported instead. Configured with remove_unused_imports, it then drops unused imports
//! and repeats until the file settles.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{
    Arena, Identifier, IntoNode, Name, NameFullyQualified, NamePart, Node, StmtUse, StmtUseList, Vec,
};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::leading::leading_token_mut;
use php_parser::visitor::nsresolver::resolved_name;
use php_parser::visitor::printer::Printer;
use serde_json::Value;

use crate::remove_unused_imports::{RemoveUnusedImports, is_comment};
use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::commentwalk::{self, Edit};
use rustor_base::rule::internal::docclass::{self, ClassHierarchy};
use rustor_base::rule::internal::nativeclass;
use rustor_base::rule::internal::nodeutil::{name_text, text};
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::tokens::{self, Trivia};

/// Bounds the import and unused-import removal rounds.
const MAX_PASSES: usize = 5;

/// The docblock tags whose type is imported, longest first where they share a
/// prefix.
const TYPE_TAGS: &[&str] = &[
    "var",
    "param",
    "return",
    "throws",
    "property-read",
    "property-write",
    "property",
    "method",
    "mixin",
    "extends",
    "implements",
    "use",
    "template-extends",
    "template-implements",
    "template-use",
];

/// The short names Rector never imports a class under.
const RESERVED_CLASS_NAMES: &[&str] = &[
    "bool", "false", "float", "int", "null", "parent", "self", "static", "string", "true", "void", "never", "iterable",
    "object", "mixed", "array", "callable",
];

/// Imports fully qualified class names.
#[derive(Default)]
pub struct ImportFullyQualifiedNames {
    class_registry: Option<Arc<Registry>>,
    remove_unused_imports: bool,
    import_short_classes: bool,
    /// Leaves the names in docblocks as they are written.
    skip_doc_block_names: bool,
    /// The namespaces imported instead of their classes, as `Node\Expr\Assign` with `use PhpParser\Node;`.
    partial_imports: std::vec::Vec<String>,
}

impl ImportFullyQualifiedNames {
    pub fn new() -> Self {
        Self::default()
    }

    /// Imports docblock names of the classes the project declares too.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        ImportFullyQualifiedNames {
            class_registry: Some(class_registry),
            ..Self::default()
        }
    }

    /// Reads `{"remove_unused_imports": bool, "import_short_classes": bool, "import_doc_block_names": bool,
    /// "partial_imports": [string]}`, the docblock names imported unless set.
    pub fn configure(&mut self, configuration: &str) -> Result<(), String> {
        let value: Value = serde_json::from_str(configuration).map_err(|error| error.to_string())?;
        let option = |key: &str, default: bool| match value.get(key) {
            None | Some(Value::Null) => Ok(default),
            Some(Value::Bool(flag)) => Ok(*flag),
            Some(_) => Err(format!("{key} must be a bool")),
        };
        self.remove_unused_imports = option("remove_unused_imports", false)?;
        self.import_short_classes = option("import_short_classes", false)?;
        self.skip_doc_block_names = !option("import_doc_block_names", true)?;
        self.partial_imports = match value.get("partial_imports") {
            None | Some(Value::Null) => std::vec::Vec::new(),
            Some(Value::Array(namespaces)) => namespaces
                .iter()
                .map(
                    |namespace| match namespace.as_str().map(|namespace| namespace.trim_matches('\\')) {
                        Some(namespace) if !namespace.is_empty() => Ok(namespace.to_string()),
                        _ => Err("partial_imports must be a list of namespaces".to_string()),
                    },
                )
                .collect::<Result<_, _>>()?,
            Some(_) => return Err("partial_imports must be a list of namespaces".to_string()),
        };
        Ok(())
    }
}

impl Rule for ImportFullyQualifiedNames {
    fn name(&self) -> &'static str {
        "import-fully-qualified-names"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if !matches!(root, Node::Root(_)) {
            return false;
        }
        if !self.remove_unused_imports {
            return self.import_names(context.arena, root);
        }

        let remover = RemoveUnusedImports;
        let mut previous = printed(root);
        for pass in 0..MAX_PASSES {
            let imported = self.import_names(context.arena, root);
            let removed = remover.apply(root, context);
            let current = printed(root);
            if current == previous {
                return pass > 0 || imported || removed;
            }
            previous = current;
        }
        true
    }
}

fn printed(root: &Node<'_>) -> std::vec::Vec<u8> {
    let mut printer = Printer::new(std::vec::Vec::new());
    match printer.print(root) {
        Ok(()) => printer.into_inner(),
        Err(_) => std::vec::Vec::new(),
    }
}

/// One fully qualified name in a typeable position, identified by address.
struct Reference {
    fully_qualified: String,
    short_name: String,
    address: usize,
    /// The name as written, of a class under a partially imported namespace.
    written: Option<String>,
}

/// One fully qualified name in a docblock type, at byte offsets of its comment.
struct DocReference {
    comment: usize,
    /// The index of the docblock in the file, to keep the order names are written in.
    docblock: usize,
    start: usize,
    end: usize,
    fully_qualified: String,
    short_name: String,
    /// Only a class known to exist is imported; an unknown one still claims its
    /// short name.
    known: bool,
    /// Written under its partially imported namespace, `short_name` being the whole name then.
    partial: bool,
}

/// A class name in a docblock type, of a class under a partially imported namespace.
struct PartialDocName {
    comment: usize,
    docblock: usize,
    start: usize,
    end: usize,
    class_name: String,
    written: String,
}

impl ImportFullyQualifiedNames {
    /// Shortens the importable fully qualified names and adds their imports.
    fn import_names<'a>(&self, arena: &'a Arena, root: &mut Node<'a>) -> bool {
        let Node::Root(file) = &*root else {
            return false;
        };
        let statements = file.stmts.as_deref().unwrap_or_default();
        let Some((namespace_index, is_braced)) = single_namespace_index(statements) else {
            return false;
        };
        if has_inline_html(root) {
            return false;
        }
        let (namespace_name, block_start) = match namespace_index {
            Some(index) => match &statements[index] {
                Node::StmtNamespace(namespace) => {
                    (namespace.name.as_ref().map(name_text).unwrap_or_default(), index + 1)
                }
                _ => return false,
            },
            None => (String::new(), leading_declare_count(statements)),
        };

        let mut collector = Collector {
            import_short_classes: self.import_short_classes,
            partial_imports: &self.partial_imports,
            ..Collector::default()
        };
        collector.collect(root);
        let imports = docclass::collect(root);
        let class_registry = self.class_registry.as_deref();
        let known = |fully_qualified: &str| {
            imports.known_in(fully_qualified, class_registry)
                || nativeclass::exists(fully_qualified)
                || class_registry
                    .and_then(|registry| registry.signatures())
                    .is_some_and(|signatures| signatures.declares(fully_qualified))
        };
        let mut doc_references = collect_doc_references(arena, root, self.import_short_classes, &known);
        doc_references.extend(collect_annotation_references(
            arena,
            root,
            namespace_name.is_empty(),
            &collector.imported_names,
            &known,
        ));
        // a class under a partially imported namespace is never imported itself
        doc_references.retain(|reference| self.partial_namespace(&reference.fully_qualified).is_none());
        doc_references.sort_by_key(|reference| (reference.docblock, reference.start));
        let partial_doc_names = if self.partial_imports.is_empty() || self.skip_doc_block_names {
            std::vec::Vec::new()
        } else {
            collect_partial_doc_names(arena, root, &collector, &namespace_name)
        };

        let symbols = Symbols::collect(root, &namespace_name, &collector.imported_names);
        let mut importable = collector.importable_short_names(&doc_references, &namespace_name);
        let has_aliased = collector
            .references
            .iter()
            .any(|reference| collector.aliases.contains_key(&reference.fully_qualified));
        let has_partial =
            !partial_doc_names.is_empty() || collector.references.iter().any(|reference| reference.written.is_some());
        if importable.is_empty() && symbols.references.is_empty() && !has_aliased && !has_partial {
            return false;
        }
        if has_partial {
            let class_names = collector
                .references
                .iter()
                .filter(|reference| reference.written.is_some())
                .map(|reference| &reference.fully_qualified)
                .chain(partial_doc_names.iter().map(|name| &name.class_name));
            for class_name in class_names {
                if let Some(namespace) = self.partial_namespace(class_name)
                    && collector.imported_as(namespace).is_none()
                    && !collector
                        .imported_names
                        .contains(&last_segment(namespace).to_lowercase())
                    && !importable
                        .keys()
                        .any(|short_name| short_name.eq_ignore_ascii_case(last_segment(namespace)))
                    && (namespace.contains('\\') || self.import_short_classes)
                    && collector.is_claimable(last_segment(namespace), namespace, &namespace_name)
                {
                    importable.insert(last_segment(namespace).to_string(), namespace.to_string());
                }
            }
        }
        if is_braced {
            // no import is added inside the braces: only the names needing none are shortened
            importable.retain(|short_name, fully_qualified| {
                let existing = collector.existing_use_names.get(&short_name.to_lowercase());
                existing.is_some_and(|existing| existing.eq_ignore_ascii_case(fully_qualified))
                    || is_in_namespace(fully_qualified, &namespace_name)
                    || (namespace_name.is_empty() && !fully_qualified.contains('\\'))
            });
        }
        drop_docblock_short_names(
            arena,
            root,
            &mut importable,
            &collector.existing_use_names,
            &namespace_name,
        );

        // in the order the names are met, code first, as Rector adds its pending imports
        let mut names_to_add: std::vec::Vec<String> = std::vec::Vec::new();
        let mut add_import = |fully_qualified: &str, short_name: &str| {
            let existing = collector.existing_use_names.get(&short_name.to_lowercase());
            if existing.is_some_and(|existing| existing.eq_ignore_ascii_case(fully_qualified))
                || is_in_namespace(fully_qualified, &namespace_name)
            {
                return;
            }
            if namespace_name.is_empty() && !fully_qualified.contains('\\') {
                return;
            }
            if !names_to_add.iter().any(|name| name == fully_qualified) {
                names_to_add.push(fully_qualified.to_string());
            }
        };

        let (mut replaced, mut symbol_uses) = symbols.import(&namespace_name);
        if is_braced && !symbol_uses.is_empty() {
            replaced.clear();
            symbol_uses.clear();
        }
        // constants before functions, as Rector's UseAddingPostRector
        symbol_uses.sort_by_key(|(symbol, _)| *symbol == Symbol::Function);
        // a class imported under an alias is written as it, as Rector's AliasNameResolver
        let mut aliased: HashMap<usize, String> = HashMap::new();
        for reference in &collector.references {
            if let Some(written) = &reference.written {
                if let Some((name, namespace)) =
                    self.partial_name(&collector, &importable, &reference.fully_qualified, written)
                {
                    aliased.insert(reference.address, name);
                    add_import(namespace, last_segment(namespace));
                }
                continue;
            }
            if let Some(alias) = collector.aliases.get(&reference.fully_qualified) {
                aliased.insert(reference.address, alias.clone());
                continue;
            }
            if importable.get(&reference.short_name) != Some(&reference.fully_qualified) {
                continue;
            }
            replaced.insert(reference.address);
            add_import(&reference.fully_qualified, &reference.short_name);
        }
        let mut changed = !replaced.is_empty() || !aliased.is_empty();
        if changed {
            nodewalk::replace(root, &mut |child| {
                let address = address(child)?;
                if let Some(alias) = aliased.get(&address) {
                    return Some(new_name_as(arena, child, Some(alias)));
                }
                replaced.contains(&address).then(|| new_name_as(arena, child, None))
            });
        }
        let mut doc_references = if self.skip_doc_block_names {
            std::vec::Vec::new()
        } else {
            doc_references
        };
        for name in partial_doc_names {
            if let Some((partial_name, namespace)) =
                self.partial_name(&collector, &importable, &name.class_name, &name.written)
            {
                doc_references.push(DocReference {
                    comment: name.comment,
                    docblock: name.docblock,
                    start: name.start,
                    end: name.end,
                    fully_qualified: namespace.to_string(),
                    short_name: partial_name,
                    known: true,
                    partial: true,
                });
            }
        }
        doc_references.sort_by_key(|reference| (reference.docblock, reference.start));
        for reference in shorten_doc_references(arena, root, &doc_references, &importable) {
            add_import(&reference.fully_qualified, last_segment(&reference.fully_qualified));
            changed = true;
        }

        let mut uses: std::vec::Vec<(Option<Symbol>, String)> =
            names_to_add.into_iter().map(|name| (None, name)).collect();
        uses.extend(symbol_uses.into_iter().map(|(symbol, name)| (Some(symbol), name)));
        changed |= !uses.is_empty();
        insert_use_statements(arena, root, block_start, &uses);
        changed
    }

    /// The configured namespace the class is under, the most specific one, as Rector's PartialNameImporter.
    fn partial_namespace(&self, class_name: &str) -> Option<&str> {
        partial_namespace(&self.partial_imports, class_name)
    }

    /// The name of the class under its partially imported namespace with that namespace, none to keep it as written.
    fn partial_name<'s>(
        &'s self,
        collector: &Collector<'_>,
        importable: &HashMap<String, String>,
        class_name: &str,
        written: &str,
    ) -> Option<(String, &'s str)> {
        let namespace = self.partial_namespace(class_name)?;
        if !written.starts_with('\\') {
            // an explicit alias is kept
            if class_name != written && !class_name.ends_with(&format!("\\{written}")) {
                return None;
            }
            // a short name without import is a class of the same namespace
            if !written.contains('\\') && !collector.has_import(class_name) {
                return None;
            }
        }
        let imported = match collector.imported_as(namespace) {
            Some(imported) => imported,
            None if importable.get(last_segment(namespace)).map(String::as_str) == Some(namespace) => {
                last_segment(namespace)
            }
            None => return None,
        };
        let partial_name = format!("{imported}{}", &class_name[namespace.len()..]);
        (partial_name != written).then_some((partial_name, namespace))
    }
}

fn partial_namespace<'s>(partial_imports: &'s [String], class_name: &str) -> Option<&'s str> {
    partial_imports
        .iter()
        .filter(|namespace| {
            class_name
                .strip_prefix(namespace.as_str())
                .is_some_and(|rest| rest.starts_with('\\'))
        })
        .max_by_key(|namespace| namespace.len())
        .map(String::as_str)
}

/// Every fully qualified name in a typeable position, plus the short names a
/// declaration or an existing `use` already claims.
#[derive(Default)]
struct Collector<'c> {
    import_short_classes: bool,
    partial_imports: &'c [String],
    references: std::vec::Vec<Reference>,
    declared_short_names: HashSet<String>,
    /// Lowercased single-segment names the code writes, to the class they resolve to, as Rector's ShortNameResolver.
    bare_names: HashMap<String, String>,
    /// Lowercased names the imports bind, aliases included.
    imported_names: HashSet<String>,
    /// Lowercased fully qualified names imported under an alias.
    aliased_uses: std::vec::Vec<String>,
    /// The alias of each class imported under one, by its fully qualified name.
    aliases: HashMap<String, String>,
    /// Lowercased short name to the fully qualified name it already imports.
    existing_use_names: HashMap<String, String>,
}

impl Collector<'_> {
    fn collect(&mut self, root: &Node<'_>) {
        // function and constant names live apart from class names
        let mut other_names = HashSet::new();
        // a return type is met after the parameters, as Rector's traversal reaches it
        let mut return_types = HashSet::new();
        nodewalk::inspect(root, &mut |node| {
            if symbol_of_use_list(node).is_some() {
                return false;
            }
            if return_types.remove(&std::ptr::from_ref(node).addr()) {
                self.consider(Some(node));
            }
            let return_type = match node {
                Node::StmtClassMethod(method) => method.return_type.as_ref(),
                Node::StmtFunction(function) => function.return_type.as_ref(),
                Node::ExprClosure(closure) => closure.return_type.as_ref(),
                Node::ExprArrowFunction(function) => function.return_type.as_ref(),
                _ => None,
            };
            if let Some(return_type) = return_type {
                return_types.insert(std::ptr::from_ref(return_type).addr());
            }
            match node {
                Node::StmtGroupUseList(group) => {
                    let prefix = group.prefix.as_ref().and_then(join_name).unwrap_or_default();
                    for single in group.uses.as_deref().unwrap_or_default() {
                        if let Node::StmtUse(single) = single
                            && single.r#type.is_none()
                        {
                            self.record_existing_use(single, &prefix);
                        }
                    }
                    return false;
                }
                Node::ExprFunctionCall(call) => other_names.extend(call.function.as_ref().and_then(address)),
                Node::ExprConstFetch(fetch) => other_names.extend(fetch.r#const.as_ref().and_then(address)),
                Node::Name(name) => {
                    if let [Node::NamePart(part)] = name.parts.as_deref().unwrap_or_default()
                        && !address(node).is_some_and(|address| other_names.contains(&address))
                    {
                        let written = text(part.value);
                        let resolved = resolved_name(node).unwrap_or(written);
                        self.bare_names
                            .entry(written.to_lowercase())
                            .or_insert_with(|| resolved.strip_prefix('\\').unwrap_or(resolved).to_string());
                    }
                }
                Node::Parameter(parameter) => self.consider(parameter.r#type.as_ref()),
                Node::ExprNew(new) => self.consider(new.class.as_ref()),
                Node::Attribute(attribute) => self.consider(attribute.name.as_ref()),
                Node::ExprClassConstFetch(fetch) => self.consider(fetch.class.as_ref()),
                Node::ExprStaticCall(call) => self.consider(call.class.as_ref()),
                Node::ExprInstanceOf(instance_of) => self.consider(instance_of.class.as_ref()),
                Node::StmtPropertyList(property_list) => self.consider(property_list.r#type.as_ref()),
                Node::StmtCatch(catch) => self.consider_all(catch.types.as_deref()),
                Node::StmtClass(class) => {
                    self.record_declared_name(class.name.as_ref());
                    self.consider(class.extends.as_ref());
                    self.consider_all(class.implements.as_deref());
                }
                Node::StmtInterface(interface) => {
                    self.record_declared_name(interface.name.as_ref());
                    self.consider_all(interface.extends.as_deref());
                }
                Node::StmtTrait(trait_node) => self.record_declared_name(trait_node.name.as_ref()),
                Node::StmtUse(single) => self.record_existing_use(single, ""),
                _ => {}
            }
            true
        });
    }

    /// Records an import, of a group use when prefix is not empty.
    fn record_existing_use(&mut self, single: &StmtUse<'_>, prefix: &str) {
        let Some(name) = single.r#use.as_ref().and_then(join_name) else {
            return;
        };
        let fully_qualified = prefixed(prefix, name);
        if let Some(Node::Identifier(alias)) = &single.alias {
            self.imported_names.insert(text(alias.value).to_lowercase());
            self.aliased_uses.push(fully_qualified.to_lowercase());
            self.aliases
                .entry(fully_qualified.clone())
                .or_insert_with(|| text(alias.value).to_string());
        }
        if single.alias.is_some() {
            return;
        }
        self.imported_names
            .insert(last_segment(&fully_qualified).to_lowercase());
        self.existing_use_names
            .insert(last_segment(&fully_qualified).to_lowercase(), fully_qualified);
    }

    fn consider_all(&mut self, types: Option<&[Node<'_>]>) {
        for each in types.unwrap_or_default() {
            self.consider(Some(each));
        }
    }

    /// Records a fully qualified name of two segments or more, unwrapping a
    /// nullable and descending into union and intersection members.
    fn consider(&mut self, type_node: Option<&Node<'_>>) {
        let Some(type_node) = type_node else {
            return;
        };
        if let Some(reference) = self.partial_reference(type_node) {
            self.references.push(reference);
            return;
        }
        let fully_qualified = match type_node {
            Node::Nullable(nullable) => return self.consider(nullable.expr.as_ref()),
            Node::Union(union) => return self.consider_all(union.types.as_deref()),
            Node::Intersection(intersection) => return self.consider_all(intersection.types.as_deref()),
            Node::NameFullyQualified(name) => {
                let parts = name.parts.as_deref().unwrap_or_default();
                if parts.len() < 2 && !self.import_short_classes {
                    return;
                }
                let Some(joined) = join_parts(parts) else {
                    return;
                };
                joined
            }
            Node::Name(name) => {
                let Some(resolved) = resolved_name(type_node) else {
                    return;
                };
                let parts = name.parts.as_deref().unwrap_or_default();
                if parts.len() < 2 || !resolved.contains('\\') {
                    return;
                }
                // written under an imported namespace, as `Node\Expr\Assign` with `use PhpParser\Node;`
                if let Some(Node::NamePart(first)) = parts.first()
                    && self.imported_names.contains(&text(first.value).to_lowercase())
                {
                    return;
                }
                resolved.strip_prefix('\\').unwrap_or(resolved).to_string()
            }
            _ => return,
        };
        let Some(address) = address(type_node) else {
            return;
        };
        self.references.push(Reference {
            short_name: last_segment(&fully_qualified).to_string(),
            fully_qualified,
            address,
            written: None,
        });
    }

    /// The name of a class under a partially imported namespace, however it is written.
    fn partial_reference(&self, name: &Node<'_>) -> Option<Reference> {
        if self.partial_imports.is_empty() {
            return None;
        }
        let (fully_qualified, written) = match name {
            Node::NameFullyQualified(fully_qualified) => {
                let joined = join_parts(fully_qualified.parts.as_deref().unwrap_or_default())?;
                let written = format!("\\{joined}");
                (joined, written)
            }
            Node::Name(plain) => {
                let resolved = resolved_name(name)?;
                let written = join_parts(plain.parts.as_deref().unwrap_or_default())?;
                (resolved.strip_prefix('\\').unwrap_or(resolved).to_string(), written)
            }
            _ => return None,
        };
        partial_namespace(self.partial_imports, &fully_qualified)?;
        Some(Reference {
            short_name: last_segment(&fully_qualified).to_string(),
            fully_qualified,
            address: address(name)?,
            written: Some(written),
        })
    }

    /// Whether the class can be imported under its short name: no declaration, other import, alias or bare name of
    /// another class takes it.
    fn is_claimable(&self, short_name: &str, fully_qualified: &str, namespace: &str) -> bool {
        let lowered = short_name.to_lowercase();
        // a class of the file's namespace keeps its name, as Rector's isConflictingClassLikeName
        let is_declared = self.declared_short_names.contains(&lowered)
            && (namespace.is_empty() || !is_in_namespace(fully_qualified, namespace));
        if is_declared || RESERVED_CLASS_NAMES.contains(&lowered.as_str()) {
            return false;
        }
        let existing = self.existing_use_names.get(&lowered);
        let is_imported = existing.is_some_and(|existing| existing.eq_ignore_ascii_case(fully_qualified));
        // class names are case-insensitive, `foo::class` keeps `Bar\Foo` from taking its name
        if self
            .bare_names
            .get(&lowered)
            .is_some_and(|resolved| !resolved.eq_ignore_ascii_case(fully_qualified))
            && !is_imported
        {
            return false;
        }
        // an aliased import of a class of that short name, as Rector's isConflictingAlias
        let fully_qualified_lowered = fully_qualified.to_lowercase();
        if !is_imported
            && self.aliased_uses.iter().any(|aliased| {
                aliased.ends_with(&format!("\\{lowered}"))
                    || (*aliased == lowered && fully_qualified_lowered == lowered)
            })
        {
            return false;
        }
        existing.is_none() || is_imported
    }

    /// The class a docblock name stands for: by its leading backslash, an import or the namespace. None for a
    /// plain name without import and for one under an alias, that Rector keeps.
    fn resolve_doc_name(&self, written: &str, namespace: &str) -> Option<String> {
        if let Some(fully_qualified) = written.strip_prefix('\\') {
            return Some(fully_qualified.to_string());
        }
        let (first, rest) = match written.split_once('\\') {
            Some((first, rest)) => (first, Some(rest)),
            None => (written, None),
        };
        if self.aliases.values().any(|alias| alias == first) {
            return None;
        }
        match (self.existing_use_names.get(&first.to_lowercase()), rest) {
            (Some(imported), Some(rest)) => Some(format!("{imported}\\{rest}")),
            (Some(imported), None) => Some(imported.clone()),
            (None, Some(_)) => Some(prefixed(namespace, written.to_string())),
            (None, None) => None,
        }
    }

    /// Whether an import names the class, under its own name.
    fn has_import(&self, class_name: &str) -> bool {
        self.existing_use_names
            .values()
            .any(|imported| imported.eq_ignore_ascii_case(class_name))
    }

    /// The name an import gives the class or namespace, its alias where it has one.
    fn imported_as(&self, class_name: &str) -> Option<&str> {
        if let Some(alias) = self.aliases.get(class_name) {
            return Some(alias);
        }
        self.existing_use_names
            .get(&last_segment(class_name).to_lowercase())
            .filter(|imported| *imported == class_name)
            .map(|imported| last_segment(imported))
    }

    fn record_declared_name(&mut self, name: Option<&Node<'_>>) {
        if let Some(Node::Identifier(identifier)) = name {
            self.declared_short_names.insert(text(identifier.value).to_lowercase());
        }
    }

    /// Maps each short name safe to import to the fully qualified name it stands
    /// for. Among names sharing a short name, code prefers a global `\Name`, else
    /// the first written; docblocks take the first written. A short name a
    /// declaration of another namespace carries, or an existing `use` binds elsewhere, is dropped.
    fn importable_short_names(&self, doc_references: &[DocReference], namespace: &str) -> HashMap<String, String> {
        // grouped by the lowercased short name, as class names are case-insensitive
        let mut code_names: HashMap<String, std::vec::Vec<(&str, &str)>> = HashMap::new();
        let mut doc_names: HashMap<String, std::vec::Vec<(&str, &str)>> = HashMap::new();
        fn record<'s>(
            names: &mut HashMap<String, std::vec::Vec<(&'s str, &'s str)>>,
            short_name: &'s str,
            fully_qualified: &'s str,
        ) {
            let list = names.entry(short_name.to_lowercase()).or_default();
            if !list.iter().any(|(_, each)| *each == fully_qualified) {
                list.push((short_name, fully_qualified));
            }
        }
        for reference in self.references.iter().filter(|reference| reference.written.is_none()) {
            record(&mut code_names, &reference.short_name, &reference.fully_qualified);
        }
        for reference in doc_references {
            record(&mut doc_names, &reference.short_name, &reference.fully_qualified);
        }

        let mut importable = HashMap::new();
        let mut claim = |short_name: &str, fully_qualified: &str| {
            if self.is_claimable(short_name, fully_qualified, namespace) {
                importable.insert(short_name.to_string(), fully_qualified.to_string());
            }
        };
        for names in code_names.values() {
            // code goes first, a docblock name of another class stays as written
            let Some(&(short_name, winner)) = names.iter().rev().find(|(short, fq)| short == fq).or(names.first())
            else {
                continue;
            };
            claim(short_name, winner);
        }
        for (lowered, names) in &doc_names {
            if !code_names.contains_key(lowered)
                && let Some(&(short_name, first)) = names.first()
            {
                claim(short_name, first);
            }
        }
        importable
    }
}

/// A function or a constant, imported with `use function` or `use const`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Symbol {
    Function,
    Constant,
}

impl Symbol {
    /// The key a short name binds by: functions ignore case, constants do not.
    fn key(self, short_name: &str) -> String {
        match self {
            Symbol::Function => short_name.to_lowercase(),
            Symbol::Constant => short_name.to_string(),
        }
    }
}

/// The `function` or `const` of a use list importing one kind only.
fn symbol_of_use_list(node: &Node<'_>) -> Option<Symbol> {
    let r#type = match node {
        Node::StmtUseList(list) => list.r#type.as_ref(),
        Node::StmtGroupUseList(group) => group.r#type.as_ref(),
        _ => None,
    };
    symbol_of(r#type)
}

fn symbol_of(r#type: Option<&Node<'_>>) -> Option<Symbol> {
    let Some(Node::Identifier(identifier)) = r#type else {
        return None;
    };
    let keyword = text(identifier.value);
    if keyword.eq_ignore_ascii_case("function") {
        Some(Symbol::Function)
    } else if keyword.eq_ignore_ascii_case("const") {
        Some(Symbol::Constant)
    } else {
        None
    }
}

/// One fully qualified function or constant name in code, identified by address.
struct SymbolReference {
    symbol: Symbol,
    fully_qualified: String,
    short_name: String,
    address: usize,
}

/// The fully qualified functions and constants of a file, and what the short names already stand for.
#[derive(Default)]
struct Symbols {
    references: std::vec::Vec<SymbolReference>,
    /// Per kind and key, the name an import or a declaration binds; None for a bare name of unknown binding.
    claimed: HashMap<(Symbol, String), Option<String>>,
}

impl Symbols {
    fn collect(root: &Node<'_>, namespace_name: &str, imported_names: &HashSet<String>) -> Self {
        let mut symbols = Symbols::default();
        let in_namespace = |name: &str| prefixed(namespace_name, name.to_string());
        nodewalk::inspect(root, &mut |node| {
            match node {
                Node::StmtUseList(list) => {
                    for single in list.uses.as_deref().unwrap_or_default() {
                        symbols.record_use(symbol_of(list.r#type.as_ref()), single, "");
                    }
                    return false;
                }
                Node::StmtGroupUseList(group) => {
                    let prefix = group.prefix.as_ref().and_then(join_name).unwrap_or_default();
                    for single in group.uses.as_deref().unwrap_or_default() {
                        let r#type = match single {
                            Node::StmtUse(single) if single.r#type.is_some() => single.r#type.as_ref(),
                            _ => group.r#type.as_ref(),
                        };
                        symbols.record_use(symbol_of(r#type), single, &prefix);
                    }
                    return false;
                }
                Node::StmtFunction(function) => {
                    if let Some(Node::Identifier(name)) = &function.name {
                        let name = text(name.value);
                        symbols.claim(Symbol::Function, name, Some(in_namespace(name)));
                    }
                }
                Node::StmtConstList(list) => {
                    for constant in list.consts.as_deref().unwrap_or_default() {
                        if let Node::StmtConstant(constant) = constant
                            && let Some(Node::Identifier(name)) = &constant.name
                        {
                            let name = text(name.value);
                            symbols.claim(Symbol::Constant, name, Some(in_namespace(name)));
                        }
                    }
                }
                Node::ExprFunctionCall(call) => {
                    symbols.consider(Symbol::Function, call.function.as_ref(), imported_names)
                }
                Node::ExprConstFetch(fetch) => {
                    symbols.consider(Symbol::Constant, fetch.r#const.as_ref(), imported_names)
                }
                _ => {}
            }
            true
        });
        symbols
    }

    fn record_use(&mut self, symbol: Option<Symbol>, single: &Node<'_>, prefix: &str) {
        let (Some(symbol), Node::StmtUse(single)) = (symbol, single) else {
            return;
        };
        let Some(name) = single.r#use.as_ref().and_then(join_name) else {
            return;
        };
        let fully_qualified = prefixed(prefix, name);
        let bound = match &single.alias {
            Some(Node::Identifier(alias)) => text(alias.value).to_string(),
            _ => last_segment(&fully_qualified).to_string(),
        };
        self.claim(symbol, &bound, Some(fully_qualified));
    }

    fn claim(&mut self, symbol: Symbol, short_name: &str, fully_qualified: Option<String>) {
        self.claimed
            .entry((symbol, symbol.key(short_name)))
            .or_insert(fully_qualified);
    }

    /// Records a fully qualified or qualified name, a bare one claims its short name.
    fn consider(&mut self, symbol: Symbol, name: Option<&Node<'_>>, imported_names: &HashSet<String>) {
        let Some(name) = name else {
            return;
        };
        let fully_qualified = match name {
            Node::NameFullyQualified(fully_qualified) => {
                let parts = fully_qualified.parts.as_deref().unwrap_or_default();
                if parts.len() < 2 {
                    return;
                }
                join_parts(parts)
            }
            Node::Name(qualified) => {
                let parts = qualified.parts.as_deref().unwrap_or_default();
                if let [Node::NamePart(part)] = parts {
                    self.claim(symbol, text(part.value), None);
                    return;
                }
                // written under an imported namespace
                if let Some(Node::NamePart(first)) = parts.first()
                    && imported_names.contains(&text(first.value).to_lowercase())
                {
                    return;
                }
                resolved_name(name).map(|resolved| resolved.strip_prefix('\\').unwrap_or(resolved).to_string())
            }
            _ => return,
        };
        let (Some(fully_qualified), Some(address)) = (fully_qualified, address(name)) else {
            return;
        };
        self.references.push(SymbolReference {
            symbol,
            short_name: last_segment(&fully_qualified).to_string(),
            fully_qualified,
            address,
        });
    }

    /// The addresses of the names to shorten and the imports to add, the first name of a short name winning, as
    /// Rector's pending imports.
    fn import(&self, namespace_name: &str) -> (HashSet<usize>, std::vec::Vec<(Symbol, String)>) {
        let mut claimed = self.claimed.clone();
        let mut replaced = HashSet::new();
        let mut uses = std::vec::Vec::new();
        for reference in &self.references {
            let key = (reference.symbol, reference.symbol.key(&reference.short_name));
            let is_new = !claimed.contains_key(&key);
            let bound = claimed
                .entry(key)
                .or_insert_with(|| Some(reference.fully_qualified.clone()));
            if !bound
                .as_deref()
                .is_some_and(|bound| bound.eq_ignore_ascii_case(&reference.fully_qualified))
            {
                continue;
            }
            replaced.insert(reference.address);
            if is_new && !is_in_namespace(&reference.fully_qualified, namespace_name) {
                uses.push((reference.symbol, reference.fully_qualified.clone()));
            }
        }
        (replaced, uses)
    }
}

/// Removes each short name a docblock type already writes bare without a `use` for the same class: importing
/// another class under it would change what the docblock means.
fn drop_docblock_short_names<'a>(
    arena: &'a Arena,
    root: &mut Node<'a>,
    importable: &mut HashMap<String, String>,
    existing_use_names: &HashMap<String, String>,
    namespace_name: &str,
) {
    let mut docblocks = String::new();
    commentwalk::edit(arena, root, &mut |comment| {
        if comment.starts_with("/**") {
            for line in comment.lines() {
                docblocks.push_str(tag_type(line));
                docblocks.push(' ');
            }
        }
        Edit::Keep
    });
    importable.retain(|short_name, fully_qualified| {
        let existing = existing_use_names.get(&short_name.to_lowercase());
        if existing.is_some_and(|existing| existing.eq_ignore_ascii_case(fully_qualified))
            || is_in_namespace(fully_qualified, namespace_name)
        {
            return true;
        }
        !contains_bare(docblocks.as_bytes(), short_name.as_bytes())
    });
}

/// The type after the tag a docblock line opens with, as `Repository<Lead>` of `* @extends Repository<Lead>`, empty
/// for a line without a tag.
fn tag_type(line: &str) -> &str {
    let rest = line.trim_start().trim_start_matches("/**").trim_start();
    let rest = rest.strip_prefix('*').unwrap_or(rest).trim_start();
    let Some(tag) = rest.strip_prefix('@') else {
        return "";
    };
    let rest = tag
        .trim_start_matches(|character: char| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '\\')
        })
        .trim_start();
    &rest[..type_length(rest)]
}

/// Whether name occurs in source with no `\`, word character or `$` before it
/// and no `\` or word character after it.
fn contains_bare(source: &[u8], name: &[u8]) -> bool {
    if name.is_empty() || name.len() > source.len() {
        return false;
    }
    let is_word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    (0..=source.len() - name.len()).any(|start| {
        let end = start + name.len();
        &source[start..end] == name
            && (start == 0 || !(is_word(source[start - 1]) || matches!(source[start - 1], b'\\' | b'$')))
            && (end == source.len() || !(is_word(source[end]) || source[end] == b'\\'))
    })
}

/// Whether a fully qualified class sits directly in the namespace, empty being
/// none.
fn is_in_namespace(fully_qualified: &str, namespace_name: &str) -> bool {
    if namespace_name.is_empty() {
        return false;
    }
    fully_qualified
        .rfind('\\')
        .is_some_and(|index| fully_qualified[..index].eq_ignore_ascii_case(namespace_name))
}

/// Whether the file mixes in HTML, a shebang line included, which Rector leaves unimported.
fn has_inline_html(root: &Node<'_>) -> bool {
    let mut found = false;
    nodewalk::inspect(root, &mut |node| {
        if let Node::StmtInlineHtml(html) = node
            && !html.value.unwrap_or_default().trim_ascii().is_empty()
        {
            found = true;
        }
        !found
    });
    found || starts_with_shebang(root)
}

/// Whether a `#!` line ahead of the open tag opens the file.
fn starts_with_shebang(root: &Node<'_>) -> bool {
    let mut first = None;
    nodewalk::for_each_token(root, &mut |token| {
        first.get_or_insert(token);
    });
    first
        .and_then(|token| token.free_floating)
        .and_then(<[Token<'_>]>::first)
        .is_some_and(|trivia| trivia.id == TokenId::T_COMMENT && trivia.bytes().starts_with(b"#!"))
}

/// The `declare(...)` statements opening the file.
fn leading_declare_count(statements: &[Node<'_>]) -> usize {
    statements
        .iter()
        .take_while(|statement| matches!(statement, Node::StmtDeclare(_)))
        .count()
}

/// The index of the single namespace and whether it is a braced one, none inside when there is
/// none; none at all for several namespaces.
fn single_namespace_index(statements: &[Node<'_>]) -> Option<(Option<usize>, bool)> {
    let mut found = None;
    let mut is_braced = false;
    for (index, statement) in statements.iter().enumerate() {
        let Node::StmtNamespace(namespace) = statement else {
            continue;
        };
        if found.is_some() {
            return None;
        }
        found = Some(index);
        is_braced = namespace.open_curly_bracket_tkn.is_some();
    }
    Some((found, is_braced))
}

/// The address identifying a name node.
fn address(node: &Node<'_>) -> Option<usize> {
    match node {
        Node::Name(name) => Some(&**name as *const Name<'_> as usize),
        Node::NameFullyQualified(name) => Some(&**name as *const NameFullyQualified<'_> as usize),
        _ => None,
    }
}

/// The name written as `alias`, a qualified one too, else as its last segment, with the trivia of the original.
fn new_name_as<'a>(arena: &'a Arena, node: &Node<'a>, alias: Option<&str>) -> Node<'a> {
    let (separator, parts) = match node {
        Node::NameFullyQualified(name) => (name.ns_separator_tkn, name.parts.as_deref()),
        Node::Name(name) => (None, name.parts.as_deref()),
        _ => (None, None),
    };
    let parts = parts.unwrap_or_default();
    let mut trivia: std::vec::Vec<Token<'a>> = separator
        .and_then(|token| token.free_floating)
        .unwrap_or_default()
        .to_vec();
    if let Some(Node::NamePart(first)) = parts.first() {
        trivia.extend_from_slice(
            first
                .string_tkn
                .and_then(|token| token.free_floating)
                .unwrap_or_default(),
        );
    }
    let value = match (alias, parts.last()) {
        (Some(alias), _) => alias,
        (None, Some(Node::NamePart(last))) => text(last.value),
        _ => "",
    };
    let leading: Trivia<'a> = (!trivia.is_empty()).then(|| &*arena.alloc_slice_copy(&trivia));
    let mut name_parts = Vec::new_in(arena);
    let mut separators = Vec::new_in(arena);
    for (index, segment) in value.split('\\').enumerate() {
        let mut token = tokens::token(arena, TokenId::T_STRING, segment);
        if index == 0 {
            token = tokens::with_trivia(arena, token, leading);
        } else {
            separators.push(tokens::token(arena, TokenId::T_NS_SEPARATOR, "\\"));
        }
        name_parts.push(
            NamePart {
                string_tkn: Some(token),
                value: token.value,
                ..Default::default()
            }
            .node(arena),
        );
    }
    Name {
        parts: Some(name_parts),
        separator_tkns: Some(separators),
        ..Default::default()
    }
    .node(arena)
}

/// Builds `use Some\Value\Item;`, its leading whitespace set later.
fn new_use_statement<'a>(arena: &'a Arena, fully_qualified: &str, symbol: Option<Symbol>) -> Node<'a> {
    let mut parts = Vec::new_in(arena);
    let mut separators = Vec::new_in(arena);
    let segments: std::vec::Vec<&str> = fully_qualified.split('\\').collect();
    for (index, segment) in segments.iter().enumerate() {
        let trivia = if index == 0 {
            tokens::whitespace(arena, " ")
        } else {
            None
        };
        let token = tokens::with_trivia(arena, tokens::token(arena, TokenId::T_STRING, segment), trivia);
        parts.push(
            NamePart {
                string_tkn: Some(token),
                value: token.value,
                ..Default::default()
            }
            .node(arena),
        );
        if index + 1 < segments.len() {
            separators.push(tokens::token(arena, TokenId::T_NS_SEPARATOR, "\\"));
        }
    }
    let name = Name {
        parts: Some(parts),
        separator_tkns: Some(separators),
        ..Default::default()
    }
    .node(arena);
    let mut uses = Vec::new_in(arena);
    uses.push(
        StmtUse {
            r#use: Some(name),
            ..Default::default()
        }
        .node(arena),
    );
    let r#type = symbol.map(|symbol| {
        let (id, keyword) = match symbol {
            Symbol::Function => (TokenId::T_FUNCTION, "function"),
            Symbol::Constant => (TokenId::T_CONST, "const"),
        };
        let token = tokens::with_trivia(arena, tokens::token(arena, id, keyword), tokens::whitespace(arena, " "));
        Identifier {
            identifier_tkn: Some(token),
            value: token.value,
            ..Default::default()
        }
        .node(arena)
    });
    StmtUseList {
        use_tkn: Some(tokens::token(arena, TokenId::T_USE, "use")),
        r#type,
        uses: Some(uses),
        semi_colon_tkn: Some(tokens::char_token(arena, b';')),
        ..Default::default()
    }
    .node(arena)
}

/// Adds one `use` per name: sorted in when the imports of its kind are sorted, after the last of them otherwise.
/// The block opens with a blank line.
fn insert_use_statements<'a>(
    arena: &'a Arena,
    root: &mut Node<'a>,
    block_start: usize,
    names: &[(Option<Symbol>, String)],
) {
    if names.is_empty() {
        return;
    }
    let Node::Root(file) = root else {
        return;
    };
    let statements = file.stmts.get_or_insert_with(|| Vec::new_in(arena));

    // at the top of a file the open tag leads the first statement; it moves to
    // the head of the block
    let mut open_tag: &'a [Token<'a>] = &[];
    if block_start == 0
        && let Some(first) = statements.first_mut()
        && let Some(slot) = leading_token_mut(first)
    {
        let trivia = slot.free_floating.unwrap_or_default();
        if let Some(index) = trivia.iter().position(|each| each.id == TokenId::T_OPEN_TAG) {
            open_tag = &trivia[..=index];
            *slot = tokens::with_trivia(arena, slot, Some(&trivia[index + 1..]));
        }
    }

    let block_end = block_start
        + statements[block_start.min(statements.len())..]
            .iter()
            .take_while(|statement| matches!(statement, Node::StmtUseList(_) | Node::StmtGroupUseList(_)))
            .count();

    let old = std::mem::replace(statements, Vec::new_in(arena));
    let mut existing = std::vec::Vec::new();
    let mut rest = std::vec::Vec::new();
    for (index, statement) in old.into_iter().enumerate() {
        if index < block_start {
            statements.push(statement);
        } else if index < block_end {
            existing.push(statement);
        } else {
            rest.push(statement);
        }
    }
    // the comments of the first import go to a new one placed ahead of it, as Rector's mirrorUseComments
    let mut merged = existing;
    let mut names: std::vec::Vec<&(Option<Symbol>, String)> = names.iter().collect();
    names.sort_by_key(|(symbol, name)| (symbol_order(*symbol), sort_key(name)));
    for (symbol, name) in names {
        let mut new_use = new_use_statement(arena, name, *symbol);
        let position = sorted_position(&merged, *symbol, &sort_key(name));
        if position == 0
            && let Some(comments) = merged.first_mut().and_then(|first| take_use_comments(arena, first))
            && let Some(slot) = use_token_mut(&mut new_use)
            && let Some(use_tkn) = *slot
        {
            let mut trivia = std::vec::Vec::from(tokens::whitespace(arena, "\n").unwrap_or_default());
            trivia.extend_from_slice(comments);
            if !comments.last().is_some_and(|comment| comment.bytes().ends_with(b"\n")) {
                trivia.extend_from_slice(tokens::whitespace(arena, "\n").unwrap_or_default());
            }
            *slot = Some(tokens::with_trivia(
                arena,
                use_tkn,
                Some(arena.alloc_slice_copy(&trivia)),
            ));
        }
        if position == 0
            && let Some(next) = merged.first_mut()
        {
            set_leading_whitespace(arena, next, "\n");
        }
        set_leading_whitespace(arena, &mut new_use, "\n");
        merged.insert(position, new_use);
    }

    if let Some(first) = merged.first_mut() {
        let ends_with_newline = open_tag.last().is_some_and(|tag| tag.bytes().ends_with(b"\n"));
        set_leading_whitespace(arena, first, if ends_with_newline { "\n" } else { "\n\n" });
        if !open_tag.is_empty()
            && let Some(slot) = use_token_mut(first)
            && let Some(use_tkn) = *slot
        {
            let trivia: std::vec::Vec<Token<'a>> = open_tag
                .iter()
                .chain(use_tkn.free_floating.unwrap_or_default())
                .copied()
                .collect();
            *slot = Some(tokens::with_trivia(
                arena,
                use_tkn,
                Some(arena.alloc_slice_copy(&trivia)),
            ));
        }
    }
    if !open_tag.is_empty()
        && let Some(next) = rest.first_mut()
        && let Some(slot) = leading_token_mut(next)
        && tokens::whitespace_only(slot.free_floating)
    {
        *slot = tokens::with_trivia(arena, slot, tokens::whitespace(arena, "\n\n"));
    }

    statements.extend(merged);
    statements.extend(rest);
}

/// Class imports come first, then constants, then functions.
fn symbol_order(symbol: Option<Symbol>) -> usize {
    match symbol {
        None => 0,
        Some(Symbol::Constant) => 1,
        Some(Symbol::Function) => 2,
    }
}

/// The key imports sort by, like PHP-CS-Fixer's ordered_imports: case-insensitive, `\` ahead of any letter.
fn sort_key(name: &str) -> String {
    name.trim_start_matches('\\').to_ascii_lowercase().replace('\\', " ")
}

/// Where a new import goes among the imports.
fn sorted_position(imports: &[Node<'_>], symbol: Option<Symbol>, key: &str) -> usize {
    let same_kind: std::vec::Vec<(usize, String)> = imports
        .iter()
        .enumerate()
        .filter_map(|(index, statement)| {
            let Node::StmtUseList(list) = statement else {
                return None;
            };
            let Some(Node::StmtUse(item)) = list.uses.as_deref().and_then(<[Node<'_>]>::first) else {
                return None;
            };
            (symbol_of(list.r#type.as_ref()) == symbol)
                .then(|| item.r#use.as_ref().map(|name| (index, sort_key(&name_text(name)))))
                .flatten()
        })
        .collect();
    let Some((last, _)) = same_kind.last() else {
        return if symbol.is_none() { 0 } else { imports.len() };
    };
    let sorted = same_kind.windows(2).all(|pair| pair[0].1 <= pair[1].1);
    same_kind
        .iter()
        .find(|(_, existing)| sorted && existing.as_str() > key)
        .map_or(last + 1, |(index, _)| *index)
}

/// Replaces the whitespace an import opens with.
fn set_leading_whitespace<'a>(arena: &'a Arena, statement: &mut Node<'a>, leading: &str) {
    let Some(slot) = use_token_mut(statement) else {
        return;
    };
    let Some(use_tkn) = *slot else {
        return;
    };
    let trivia = use_tkn.free_floating.unwrap_or_default();
    let rest = match trivia.first() {
        Some(first) if first.id == TokenId::T_WHITESPACE => &trivia[1..],
        _ => trivia,
    };
    let trivia: std::vec::Vec<Token<'a>> = tokens::whitespace(arena, leading)
        .unwrap_or_default()
        .iter()
        .chain(rest)
        .copied()
        .collect();
    *slot = Some(tokens::with_trivia(
        arena,
        use_tkn,
        Some(arena.alloc_slice_copy(&trivia)),
    ));
}

/// Finds the fully qualified names in the types of the docblock tags. A
/// single-segment name counts only when import_short_classes is set.
fn collect_doc_references<'a>(
    arena: &'a Arena,
    root: &mut Node<'a>,
    import_short_classes: bool,
    known: &dyn Fn(&str) -> bool,
) -> std::vec::Vec<DocReference> {
    let mut references = std::vec::Vec::new();
    for_each_doc_type(arena, root, &mut |comment, docblock, type_start, type_text| {
        for (start, end) in fully_qualified_matches(type_text) {
            if !is_type_name(type_text, start, end) {
                continue;
            }
            let fully_qualified = &type_text[start + 1..end];
            if !fully_qualified.contains('\\') && !import_short_classes {
                continue;
            }
            references.push(DocReference {
                comment,
                docblock,
                start: type_start + start,
                end: type_start + end,
                fully_qualified: fully_qualified.to_string(),
                short_name: last_segment(fully_qualified).to_string(),
                known: known(fully_qualified),
                partial: false,
            });
        }
    });
    references
}

/// Finds the names in the types of the docblock tags, however written, of classes under a partially imported
/// namespace.
fn collect_partial_doc_names<'a>(
    arena: &'a Arena,
    root: &mut Node<'a>,
    collector: &Collector<'_>,
    namespace_name: &str,
) -> std::vec::Vec<PartialDocName> {
    let mut names = std::vec::Vec::new();
    for_each_doc_type(arena, root, &mut |comment, docblock, type_start, type_text| {
        for (start, end) in name_matches(type_text) {
            if !is_type_name(type_text, start, end) {
                continue;
            }
            let written = &type_text[start..end];
            let Some(class_name) = collector.resolve_doc_name(written, namespace_name) else {
                continue;
            };
            if partial_namespace(collector.partial_imports, &class_name).is_some() {
                names.push(PartialDocName {
                    comment,
                    docblock,
                    start: type_start + start,
                    end: type_start + end,
                    class_name,
                    written: written.to_string(),
                });
            }
        }
    });
    names
}

/// Calls back with the type of each docblock tag: the address of its comment, the index of the docblock in the
/// file, the offset of the type in the comment and its text.
fn for_each_doc_type<'a>(arena: &'a Arena, root: &mut Node<'a>, visit: &mut dyn FnMut(usize, usize, usize, &str)) {
    let mut docblock = 0;
    commentwalk::edit(arena, root, &mut |comment| {
        if !comment.starts_with("/**") {
            return Edit::Keep;
        }
        docblock += 1;
        let mut line_start = 0;
        for line in comment.split_inclusive('\n') {
            if let Some(prefix) = type_tag_prefix(line) {
                let type_start = line_start + prefix;
                let rest = &line[prefix..];
                let length = if is_method_tag(line) {
                    method_length(rest)
                } else {
                    type_length(rest)
                };
                let type_text = &comment[type_start..type_start + length];
                visit(comment.as_ptr() as usize, docblock, type_start, type_text);
            }
            line_start += line.len();
        }
        Edit::Keep
    });
}

/// The `use` keyword of an import statement.
fn use_token_mut<'t, 'a>(statement: &'t mut Node<'a>) -> Option<&'t mut Option<&'a Token<'a>>> {
    match statement {
        Node::StmtUseList(use_list) => Some(&mut use_list.use_tkn),
        Node::StmtGroupUseList(group) => Some(&mut group.use_tkn),
        _ => None,
    }
}

/// Takes the comments ahead of an import, from its first to its last comment, leaving the whitespace ahead.
fn take_use_comments<'a>(arena: &'a Arena, statement: &mut Node<'a>) -> Option<&'a [Token<'a>]> {
    let slot = use_token_mut(statement)?;
    let use_tkn = (*slot)?;
    let trivia = use_tkn.free_floating.unwrap_or_default();
    let first = trivia.iter().position(is_comment)?;
    let last = trivia.iter().rposition(is_comment)?;
    *slot = Some(tokens::with_trivia(arena, use_tkn, Some(&trivia[..first])));
    Some(&trivia[first..=last])
}

/// Finds the class names of Doctrine annotations, `@\Some\Route(...)`, nested ones too. One written without the
/// leading `\\` counts only in a file without namespace, for a known class not under an imported name.
fn collect_annotation_references<'a>(
    arena: &'a Arena,
    root: &mut Node<'a>,
    without_namespace: bool,
    imported_names: &HashSet<String>,
    known: &dyn Fn(&str) -> bool,
) -> std::vec::Vec<DocReference> {
    let mut references = std::vec::Vec::new();
    let mut docblock = 0;
    commentwalk::edit(arena, root, &mut |comment| {
        if !comment.starts_with("/**") {
            return Edit::Keep;
        }
        docblock += 1;
        let bytes = comment.as_bytes();
        for (at, _) in comment.match_indices('@') {
            let start = at + 1;
            let mut end = start + usize::from(bytes.get(start) == Some(&b'\\'));
            while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || matches!(bytes[end], b'_' | b'\\')) {
                end += 1;
            }
            let is_annotation = bytes.get(end) == Some(&b'(')
                && at
                    .checked_sub(1)
                    .is_none_or(|before| matches!(bytes[before], b' ' | b'\t' | b'*' | b'=' | b'(' | b'{' | b','));
            let name = &comment[start..end];
            if !is_annotation || !name.trim_start_matches('\\').contains('\\') {
                continue;
            }
            let (fully_qualified, is_known) = match name.strip_prefix('\\') {
                Some(fully_qualified) => (fully_qualified, true),
                None => {
                    let first = name.split('\\').next().unwrap_or_default().to_lowercase();
                    if !without_namespace || imported_names.contains(&first) {
                        continue;
                    }
                    (name, known(name))
                }
            };
            references.push(DocReference {
                comment: comment.as_ptr() as usize,
                docblock,
                start,
                end,
                fully_qualified: fully_qualified.to_string(),
                short_name: last_segment(fully_qualified).to_string(),
                known: is_known,
                partial: false,
            });
        }
        Edit::Keep
    });
    references
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | b'\x0c')
}

/// The length of `\s*(/\*\*)?\s*\*?\s*@(phpstan-|psalm-)?<tag>\s+` opening the
/// line, none when it does not open with one. Template tags are left out, as
/// Rector leaves them.
fn type_tag_prefix(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let skip_spaces = |mut index: usize| {
        while index < bytes.len() && is_space(bytes[index]) {
            index += 1;
        }
        index
    };
    let mut index = skip_spaces(0);
    if line[index..].starts_with("/**") {
        index += 3;
    }
    index = skip_spaces(index);
    if bytes.get(index) == Some(&b'*') {
        index += 1;
    }
    index = skip_spaces(index);
    if bytes.get(index) != Some(&b'@') {
        return None;
    }
    index += 1;
    for vendor in ["phpstan-", "psalm-"] {
        if line[index..].starts_with(vendor) {
            index += vendor.len();
            break;
        }
    }
    let tag = TYPE_TAGS.iter().find(|tag| {
        line[index..].starts_with(**tag) && bytes.get(index + tag.len()).is_some_and(|byte| is_space(*byte))
    })?;
    Some(skip_spaces(index + tag.len()))
}

/// Whether the tag of the line is `@method`.
fn is_method_tag(line: &str) -> bool {
    line.trim_start()
        .trim_start_matches("/**")
        .trim_start()
        .trim_start_matches('*')
        .trim_start()
        .starts_with("@method")
}

/// The length of a `@method` signature: up to the close of its parameter list, else the end of the line.
fn method_length(text: &str) -> usize {
    let bytes = text.as_bytes();
    let mut depth = 0i32;
    for (index, &character) in bytes.iter().enumerate() {
        match character {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return index + 1;
                }
            }
            b'\r' | b'\n' => return index,
            b'*' if text[index..].starts_with("*/") => return index,
            _ => {}
        }
    }
    bytes.len()
}

/// The length of the type opening text: up to the first whitespace outside
/// brackets, or the docblock's closing `*/`. A callable's `: ` goes on to its return type.
fn type_length(text: &str) -> usize {
    let bytes = text.as_bytes();
    let mut depth = 0i32;
    for (index, &character) in bytes.iter().enumerate() {
        match character {
            b'<' | b'{' | b'(' | b'[' => depth += 1,
            b'>' | b'}' | b')' | b']' => depth -= 1,
            b' ' | b'\t'
                if depth <= 0 && index > 0 && bytes[index - 1] == b':' && index > 1 && bytes[index - 2] == b')' => {}
            b' ' | b'\t' | b'\r' | b'\n' if depth <= 0 => return index,
            b'*' if depth <= 0 && text[index..].starts_with("*/") => return index,
            _ => {}
        }
    }
    bytes.len()
}

/// The byte ranges of `\\[A-Za-z_][A-Za-z0-9_]*(\\[A-Za-z_][A-Za-z0-9_]*)*`
/// matches in text, leftmost first, not overlapping.
fn fully_qualified_matches(text: &str) -> std::vec::Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let starts_segment = |index: usize| {
        bytes[index] == b'\\'
            && bytes
                .get(index + 1)
                .is_some_and(|byte| byte.is_ascii_alphabetic() || *byte == b'_')
    };
    let mut matches = std::vec::Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if !starts_segment(index) {
            index += 1;
            continue;
        }
        let start = index;
        while index < bytes.len() && starts_segment(index) {
            index += 2;
            while index < bytes.len() && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'_') {
                index += 1;
            }
        }
        matches.push((start, index));
    }
    matches
}

/// The byte ranges of the names in text, plain, qualified and fully qualified.
fn name_matches(text: &str) -> std::vec::Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let is_word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    let mut matches = std::vec::Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if !is_word(bytes[index]) && bytes[index] != b'\\' {
            index += 1;
            continue;
        }
        let start = index;
        while index < bytes.len() && (is_word(bytes[index]) || bytes[index] == b'\\') {
            index += 1;
        }
        let name = text[start..index].strip_prefix('\\').unwrap_or(&text[start..index]);
        let is_name = name.split('\\').all(|segment| {
            segment
                .bytes()
                .next()
                .is_some_and(|first| first.is_ascii_alphabetic() || first == b'_')
        });
        if is_name {
            matches.push((start, index));
        }
    }
    matches
}

/// Rejects a match inside a quoted literal, after a variable sign, the tail of a
/// qualified name, or part of a constant fetch.
fn is_type_name(type_text: &str, start: usize, end: usize) -> bool {
    let bytes = type_text.as_bytes();
    if start > 0 {
        let previous = bytes[start - 1];
        if matches!(previous, b'$' | b'-' | b'\'' | b'"' | b'.') || previous.is_ascii_alphanumeric() || previous == b'_'
        {
            return false;
        }
    }
    let before = &type_text[..start];
    if before.matches('\'').count() % 2 == 1 || before.matches('"').count() % 2 == 1 {
        return false;
    }
    end >= bytes.len() || (bytes[end] != b':' && bytes[end] != b'?')
}

/// Writes each importable docblock name of a known class short, and returns the
/// references shortened.
fn shorten_doc_references<'r, 'a>(
    arena: &'a Arena,
    root: &mut Node<'a>,
    references: &'r [DocReference],
    importable: &HashMap<String, String>,
) -> std::vec::Vec<&'r DocReference> {
    let mut shortened = std::vec::Vec::new();
    let mut by_comment: HashMap<usize, std::vec::Vec<&DocReference>> = HashMap::new();
    for reference in references {
        if reference.partial
            || (reference.known && importable.get(&reference.short_name) == Some(&reference.fully_qualified))
        {
            by_comment.entry(reference.comment).or_default().push(reference);
            shortened.push(reference);
        }
    }
    if by_comment.is_empty() {
        return shortened;
    }
    commentwalk::edit(arena, root, &mut |comment| {
        let Some(comment_references) = by_comment.get_mut(&(comment.as_ptr() as usize)) else {
            return Edit::Keep;
        };
        comment_references.sort_by_key(|reference| std::cmp::Reverse(reference.start));
        let mut value = comment.to_string();
        for reference in comment_references.iter() {
            value.replace_range(reference.start..reference.end, &reference.short_name);
            // a changed annotation is printed anew, as Rector's DoctrineAnnotationTagValueNode
            let arguments = reference.start + reference.short_name.len();
            if value[..reference.start].ends_with('@')
                && let Some(normalized) = normalized_annotation_arguments(&value[arguments..])
            {
                let length = annotation_arguments_length(&value[arguments..]).unwrap_or_default();
                value.replace_range(arguments..arguments + length, &normalized);
            }
        }
        Edit::Rewrite(value)
    });
    shortened
}

/// The length of the `(...)` opening text, up to its closing parenthesis; none when it is not closed or spans lines.
fn annotation_arguments_length(text: &str) -> Option<usize> {
    if !text.starts_with('(') {
        return None;
    }
    let mut depth = 0usize;
    let mut in_string = false;
    for (index, byte) in text.bytes().enumerate() {
        match byte {
            b'\n' => return None,
            b'"' => in_string = !in_string,
            b'(' if !in_string => depth += 1,
            b')' if !in_string => {
                depth -= 1;
                if depth == 0 {
                    return Some(index + 1);
                }
            }
            _ => {}
        }
    }
    None
}

/// The `(...)` opening text as Rector prints the values of an annotation: `key=value` and items split by `, `.
fn normalized_annotation_arguments(text: &str) -> Option<String> {
    let arguments = &text[..annotation_arguments_length(text)?];
    let mut normalized = String::with_capacity(arguments.len());
    let mut in_string = false;
    let mut characters = arguments.chars().peekable();
    while let Some(character) = characters.next() {
        if character == '"' {
            in_string = !in_string;
        }
        if in_string {
            normalized.push(character);
            continue;
        }
        match character {
            ' ' | '\t' => {
                let after_opening = normalized.ends_with(['(', '{', '=', ' ']);
                let before_closing = matches!(characters.peek(), Some(')' | '}' | '=' | ',' | ' ' | '\t'));
                if !after_opening && !before_closing {
                    normalized.push(' ');
                }
            }
            ',' => {
                normalized.push_str(", ");
                while matches!(characters.peek(), Some(' ' | '\t')) {
                    characters.next();
                }
            }
            _ => normalized.push(character),
        }
    }
    Some(normalized)
}

/// A plain, relative or fully qualified name joined by `\`.
fn join_name(node: &Node<'_>) -> Option<String> {
    match node {
        Node::Name(name) => join_parts(name.parts.as_deref().unwrap_or_default()),
        Node::NameFullyQualified(name) => join_parts(name.parts.as_deref().unwrap_or_default()),
        Node::NameRelative(name) => join_parts(name.parts.as_deref().unwrap_or_default()),
        _ => None,
    }
}

fn join_parts(parts: &[Node<'_>]) -> Option<String> {
    let segments = parts
        .iter()
        .map(|part| match part {
            Node::NamePart(part) => Some(text(part.value)),
            _ => None,
        })
        .collect::<Option<std::vec::Vec<&str>>>()?;
    Some(segments.join("\\"))
}

/// The name under a prefix, alone when the prefix is empty.
fn prefixed(prefix: &str, name: String) -> String {
    if prefix.is_empty() {
        name
    } else {
        format!("{prefix}\\{name}")
    }
}

fn last_segment(fully_qualified: &str) -> &str {
    fully_qualified
        .rsplit_once('\\')
        .map_or(fully_qualified, |(_, last)| last)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::ImportFullyQualifiedNames;
    use rustor_base::testing::{assert_rule, registry};

    fn check(source: &str, expected: &str) {
        assert_rule(&ImportFullyQualifiedNames::new(), source, expected);
    }

    #[test]
    fn imports_a_fully_qualified_param_type() {
        check(
            r#"<?php

namespace App;

class Controller
{
    public function run(\Some\Value\Item $item)
    {
    }
}"#,
            r#"<?php

namespace App;

use Some\Value\Item;

class Controller
{
    public function run(Item $item)
    {
    }
}"#,
        );
    }

    #[test]
    fn imports_return_type_and_new_one_use_per_name_in_sorted_order() {
        check(
            r#"<?php

namespace App;

class Controller
{
    public function run(): \Other\Result
    {
        return new \Made\Thing();
    }
}"#,
            r#"<?php

namespace App;

use Made\Thing;
use Other\Result;

class Controller
{
    public function run(): Result
    {
        return new Thing();
    }
}"#,
        );
    }

    #[test]
    fn imports_once_when_the_same_name_is_used_twice() {
        check(
            r#"<?php

namespace App;

class Controller
{
    public function first(\Some\Value\Item $item)
    {
    }

    public function second(): \Some\Value\Item
    {
    }
}"#,
            r#"<?php

namespace App;

use Some\Value\Item;

class Controller
{
    public function first(Item $item)
    {
    }

    public function second(): Item
    {
    }
}"#,
        );
    }

    #[test]
    fn unwraps_a_nullable_param_type() {
        check(
            r#"<?php

namespace App;

class Controller
{
    public function run(?\Some\Value\Item $item)
    {
    }
}"#,
            r#"<?php

namespace App;

use Some\Value\Item;

class Controller
{
    public function run(?Item $item)
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_single_segment_root_name_alone() {
        check(
            r#"<?php

namespace App;

class Controller
{
    public function run(\Exception $exception)
    {
    }
}"#,
            r#"<?php

namespace App;

class Controller
{
    public function run(\Exception $exception)
    {
    }
}"#,
        );
    }

    #[test]
    fn imports_the_first_of_two_classes_sharing_a_short_name_as_rector_does() {
        check(
            r#"<?php

namespace App;

class Controller
{
    public function first(\A\Item $item)
    {
    }

    public function second(\B\Item $item)
    {
    }
}"#,
            r#"<?php

namespace App;

use A\Item;

class Controller
{
    public function first(Item $item)
    {
    }

    public function second(\B\Item $item)
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_name_that_collides_with_a_declared_class_alone() {
        check(
            r#"<?php

namespace App;

class Item
{
    public function run(\Some\Value\Item $item)
    {
    }
}"#,
            r#"<?php

namespace App;

class Item
{
    public function run(\Some\Value\Item $item)
    {
    }
}"#,
        );
    }

    #[test]
    fn imports_in_a_file_without_a_namespace_at_the_top() {
        check(
            r#"<?php

class Controller
{
    public function run(\Some\Value\Item $item)
    {
    }
}"#,
            r#"<?php

use Some\Value\Item;

class Controller
{
    public function run(Item $item)
    {
    }
}"#,
        );
    }

    #[test]
    fn imports_in_a_file_without_a_namespace_after_its_declare_and_beside_its_imports() {
        check(
            r#"<?php

declare(strict_types=1);

use Some\Value\Collection;

function run(Collection $items, \Some\Value\Item $item)
{
}"#,
            r#"<?php

declare(strict_types=1);

use Some\Value\Collection;
use Some\Value\Item;

function run(Collection $items, Item $item)
{
}"#,
        );
    }

    #[test]
    fn keeps_a_name_written_under_an_imported_namespace() {
        for (import, name) in [
            ("PhpParser\\Node", "Node\\Stmt\\Expression"),
            ("Doctrine\\ORM\\Mapping as ORM", "ORM\\Column"),
        ] {
            let source = format!("<?php\n\nnamespace App;\n\nuse {import};\n\nreturn {name}::class;");
            check(&source, &source);
        }
    }

    #[test]
    fn imports_a_fully_qualified_name_next_to_one_under_an_imported_namespace() {
        check(
            r#"<?php

namespace App;

use PhpParser\Node;

final class Visitor
{
    public function run(Node\Expr\Assign $assign): array
    {
        return [new \PhpParser\Node\Expr\Variable('value')];
    }
}"#,
            r#"<?php

namespace App;

use PhpParser\Node;
use PhpParser\Node\Expr\Variable;

final class Visitor
{
    public function run(Node\Expr\Assign $assign): array
    {
        return [new Variable('value')];
    }
}"#,
        );
    }

    #[test]
    fn shortens_a_class_of_the_own_namespace_without_an_import() {
        check(
            r#"<?php

namespace App;

class Controller
{
    public function run(\App\Item $item)
    {
    }
}"#,
            r#"<?php

namespace App;

class Controller
{
    public function run(Item $item)
    {
    }
}"#,
        );
    }

    #[test]
    fn imports_an_attribute_name_on_a_method() {
        check(
            r#"<?php

namespace App;

class Controller
{
    #[\Symfony\Contracts\Service\Attribute\Required]
    public function autowire()
    {
    }
}"#,
            r#"<?php

namespace App;

use Symfony\Contracts\Service\Attribute\Required;

class Controller
{
    #[Required]
    public function autowire()
    {
    }
}"#,
        );
    }

    #[test]
    fn imports_attribute_names_on_a_class_a_property_and_a_parameter() {
        check(
            r#"<?php

namespace App;

#[\Doctrine\ORM\Mapping\Entity]
class Product
{
    #[\Doctrine\ORM\Mapping\Column(type: 'string')]
    private string $name;

    public function build(#[\Symfony\Component\DependencyInjection\Attribute\Autowire] array $servers)
    {
    }
}"#,
            r#"<?php

namespace App;

use Doctrine\ORM\Mapping\Column;
use Doctrine\ORM\Mapping\Entity;
use Symfony\Component\DependencyInjection\Attribute\Autowire;

#[Entity]
class Product
{
    #[Column(type: 'string')]
    private string $name;

    public function build(#[Autowire] array $servers)
    {
    }
}"#,
        );
    }

    #[test]
    fn shares_one_import_between_an_attribute_and_a_type() {
        check(
            r#"<?php

namespace App;

class Controller
{
    #[\App\Attribute\Item]
    public function run(\App\Attribute\Item $item)
    {
    }
}"#,
            r#"<?php

namespace App;

use App\Attribute\Item;

class Controller
{
    #[Item]
    public function run(Item $item)
    {
    }
}"#,
        );
    }

    #[test]
    fn imports_the_first_written_of_two_attribute_classes_sharing_a_short_name() {
        check(
            r#"<?php

namespace App;

class Controller
{
    #[\First\Item]
    public function run(\Second\Item $item)
    {
    }
}"#,
            r#"<?php

namespace App;

use First\Item;

class Controller
{
    #[Item]
    public function run(\Second\Item $item)
    {
    }
}"#,
        );
    }

    #[test]
    fn imports_the_class_of_a_class_fetch() {
        check(
            r#"<?php

namespace App;

class Report
{
    private string $validInterface = \Mautic\ReportBundle\Builder\ReportBuilderInterface::class;
}"#,
            r#"<?php

namespace App;

use Mautic\ReportBundle\Builder\ReportBuilderInterface;

class Report
{
    private string $validInterface = ReportBuilderInterface::class;
}"#,
        );
    }

    #[test]
    fn imports_a_fully_qualified_property_type() {
        check(
            r#"<?php

namespace App;

class CampaignLeadChangeEvent
{
    private ?\Mautic\LeadBundle\Entity\Lead $lead = null;
}"#,
            r#"<?php

namespace App;

use Mautic\LeadBundle\Entity\Lead;

class CampaignLeadChangeEvent
{
    private ?Lead $lead = null;
}"#,
        );
    }

    #[test]
    fn imports_an_extends_and_an_implements_name() {
        check(
            r#"<?php

namespace App;

class Widget extends \App\Base\Component implements \App\Contract\Renderable
{
}"#,
            r#"<?php

namespace App;

use App\Base\Component;
use App\Contract\Renderable;

class Widget extends Component implements Renderable
{
}"#,
        );
    }

    #[test]
    fn imports_the_type_of_a_catch_clause() {
        check(
            r#"<?php

namespace App;

class Importer
{
    public function run()
    {
        try {
        } catch (\Doctrine\DBAL\Exception $exception) {
        }
    }
}"#,
            r#"<?php

namespace App;

use Doctrine\DBAL\Exception;

class Importer
{
    public function run()
    {
        try {
        } catch (Exception $exception) {
        }
    }
}"#,
        );
    }

    #[test]
    fn imports_the_class_of_an_instanceof() {
        check(
            r#"<?php

namespace App;

class Asset
{
    public function isUploaded($file): bool
    {
        return $file instanceof \Symfony\Component\HttpFoundation\File\UploadedFile;
    }
}"#,
            r#"<?php

namespace App;

use Symfony\Component\HttpFoundation\File\UploadedFile;

class Asset
{
    public function isUploaded($file): bool
    {
        return $file instanceof UploadedFile;
    }
}"#,
        );
    }

    #[test]
    fn imports_the_class_of_a_static_call() {
        check(
            r#"<?php

namespace App;

class ComposerHelper
{
    public function check(string $packageName): bool
    {
        return \Composer\InstalledVersions::isInstalled($packageName);
    }
}"#,
            r#"<?php

namespace App;

use Composer\InstalledVersions;

class ComposerHelper
{
    public function check(string $packageName): bool
    {
        return InstalledVersions::isInstalled($packageName);
    }
}"#,
        );
    }

    #[test]
    fn imports_both_members_of_a_union_param_type() {
        check(
            r#"<?php

namespace App;

class Repository
{
    public function save(\App\Entity\Lead|\App\Entity\Company $subject)
    {
    }
}"#,
            r#"<?php

namespace App;

use App\Entity\Company;
use App\Entity\Lead;

class Repository
{
    public function save(Lead|Company $subject)
    {
    }
}"#,
        );
    }

    #[test]
    fn imports_a_closure_return_type() {
        check(
            r#"<?php

namespace App;

class Factory
{
    public function make(): callable
    {
        return function (): \Psr\Http\Message\RequestInterface {
        };
    }
}"#,
            r#"<?php

namespace App;

use Psr\Http\Message\RequestInterface;

class Factory
{
    public function make(): callable
    {
        return function (): RequestInterface {
        };
    }
}"#,
        );
    }

    #[test]
    fn imports_an_arrow_function_return_type() {
        check(
            r#"<?php

namespace App;

class Factory
{
    public function make(): callable
    {
        return fn (): \Doctrine\ORM\QueryBuilder => $this->builder;
    }
}"#,
            r#"<?php

namespace App;

use Doctrine\ORM\QueryBuilder;

class Factory
{
    public function make(): callable
    {
        return fn (): QueryBuilder => $this->builder;
    }
}"#,
        );
    }

    #[test]
    fn sorts_new_imports_into_the_existing_ones() {
        check(
            r#"<?php

namespace App;

use App\Existing\Alpha;
use App\Existing\Zulu;

class Controller
{
    public function run(\App\Middle\Item $item)
    {
    }
}"#,
            r#"<?php

namespace App;

use App\Existing\Alpha;
use App\Existing\Zulu;
use App\Middle\Item;

class Controller
{
    public function run(Item $item)
    {
    }
}"#,
        );
    }

    #[test]
    fn adds_the_import_of_a_parameter_type_before_the_return_type_one() {
        check(
            r#"<?php

namespace App;

final class ImportNames
{
    public function run(\PhpParser\Node\Expr\Assign $assign): \PhpParser\Node\Expr
    {
        return $assign->expr;
    }
}"#,
            r#"<?php

namespace App;

use PhpParser\Node\Expr;
use PhpParser\Node\Expr\Assign;

final class ImportNames
{
    public function run(Assign $assign): Expr
    {
        return $assign->expr;
    }
}"#,
        );
    }

    #[test]
    fn sorts_a_new_import_between_the_existing_ones() {
        check(
            "<?php\n\nnamespace App;\n\nuse App\\First;\nuse Zoo\\Last;\n\nuse function App\\run;\n\nrun(new First(), new Last(), new \\Some\\Item());\n",
            "<?php\n\nnamespace App;\n\nuse App\\First;\nuse Some\\Item;\nuse Zoo\\Last;\n\nuse function App\\run;\n\nrun(new First(), new Last(), new Item());\n",
        );
    }

    #[test]
    fn adds_a_new_import_after_unsorted_ones() {
        check(
            "<?php\n\nnamespace App;\n\nuse Zoo\\Last;\nuse App\\First;\n\nrun(new First(), new Last(), new \\Some\\Item());\n",
            "<?php\n\nnamespace App;\n\nuse Zoo\\Last;\nuse App\\First;\nuse Some\\Item;\n\nrun(new First(), new Last(), new Item());\n",
        );
    }

    #[test]
    fn sorts_a_new_import_ahead_of_an_existing_one() {
        check(
            r#"<?php

namespace App;

use App\Zzz\Late;

class Controller
{
    public function run(\App\Aaa\Early $early)
    {
    }
}"#,
            r#"<?php

namespace App;

use App\Aaa\Early;
use App\Zzz\Late;

class Controller
{
    public function run(Early $early)
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_name_that_collides_case_insensitively_with_a_declared_class_alone() {
        check(
            r#"<?php

namespace App;

final class OrmException extends \Exception implements \Doctrine\ORM\ORMException
{
}"#,
            r#"<?php

namespace App;

final class OrmException extends \Exception implements \Doctrine\ORM\ORMException
{
}"#,
        );
    }

    #[test]
    fn leaves_a_name_that_a_docblock_already_uses_bare_for_a_same_namespace_class_alone() {
        check(
            r#"<?php

namespace App\Campaign;

/**
 * @extends Repository<Lead>
 */
class LeadRepository
{
    public function check(\App\Contact\Lead $lead)
    {
    }
}"#,
            r#"<?php

namespace App\Campaign;

/**
 * @extends Repository<Lead>
 */
class LeadRepository
{
    public function check(\App\Contact\Lead $lead)
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_name_that_code_already_uses_bare_for_a_same_namespace_class_alone() {
        check(
            r#"<?php

namespace App\Campaign;

class Factory
{
    public function create(\App\Contact\Lead $lead)
    {
        return new Lead();
    }
}"#,
            r#"<?php

namespace App\Campaign;

class Factory
{
    public function create(\App\Contact\Lead $lead)
    {
        return new Lead();
    }
}"#,
        );
    }

    #[test]
    fn imports_a_name_used_bare_only_through_the_same_existing_import() {
        check(
            r#"<?php

namespace App;

use Some\Value\Item;

class Controller
{
    /** @var Item */
    private $item;

    public function run(\Some\Value\Item $item)
    {
    }
}"#,
            r#"<?php

namespace App;

use Some\Value\Item;

class Controller
{
    /** @var Item */
    private $item;

    public function run(Item $item)
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_single_segment_attribute_name_alone() {
        check(
            r#"<?php

namespace App;

class Controller
{
    #[\Required]
    public function run()
    {
    }
}"#,
            r#"<?php

namespace App;

class Controller
{
    #[\Required]
    public function run()
    {
    }
}"#,
        );
    }

    #[test]
    fn removes_unused_imports() {
        let mut rule = ImportFullyQualifiedNames::new();
        rule.configure(r#"{"remove_unused_imports":true}"#).expect("configure");
        assert_rule(
            &rule,
            r#"<?php

namespace App;

use CompanyB\Queue;

$queue = app(\Illuminate\Support\Facades\Queue::class);"#,
            r#"<?php

namespace App;

use Illuminate\Support\Facades\Queue;

$queue = app(Queue::class);"#,
        );
    }

    #[test]
    fn imports_docblock_names() {
        let registry = registry(&["<?php\nnamespace Some\\Value;\n\nclass Item\n{\n}"]);
        let mut rule = ImportFullyQualifiedNames::with_registry(Arc::new(registry));
        rule.configure(r#"{"import_short_classes":true}"#).expect("configure");
        assert_rule(
            &rule,
            r#"<?php

namespace App;

class Controller
{
    /**
     * @param \DateTime $date
     * @param \Some\Value\Item $item
     * @return \Some\Value\Missing
     */
    public function run($date, $item)
    {
    }
}"#,
            r#"<?php

namespace App;

use DateTime;
use Some\Value\Item;

class Controller
{
    /**
     * @param DateTime $date
     * @param Item $item
     * @return \Some\Value\Missing
     */
    public function run($date, $item)
    {
    }
}"#,
        );
    }

    const SHORT_CLASSES: &str = r#"{"import_short_classes":true}"#;

    fn check_configured(configuration: &str, source: &str, expected: &str) {
        let mut rule = ImportFullyQualifiedNames::new();
        rule.configure(configuration).expect("configure");
        assert_rule(&rule, source, expected);
    }

    #[test]
    fn skips_a_reserved_short_name() {
        let source = "<?php\n\nnamespace App;\n\n$foo = new \\Cassandra\\Float(123.45);\n";
        check(source, source);
    }

    #[test]
    fn skips_a_file_opening_with_a_shebang() {
        let source = "#!/usr/bin/php -q\n<?php\n\nnew \\Monolog\\Logger;\n";
        check(source, source);
    }

    #[test]
    fn skips_inline_html_inside_a_function() {
        let source =
            "<?php\n\nnamespace App;\n\nfunction run() {\n    ?><b>html</b><?php\n    new \\Monolog\\Logger();\n}\n";
        check(source, source);
    }

    #[test]
    fn skips_a_short_name_a_bare_class_takes_in_another_case() {
        let source = "<?php\n\necho foo::class;\necho Bar\\Foo::class;\n";
        check_configured(r#"{"import_short_classes":true}"#, source, source);
    }

    #[test]
    fn leaves_docblock_names_when_configured() {
        check_configured(
            r#"{"import_doc_block_names":false}"#,
            "<?php\n\nnamespace App;\n\n/**\n * @param \\Some\\Item $item\n */\nfunction run(\\Some\\Item $item) {}\n",
            "<?php\n\nnamespace App;\n\nuse Some\\Item;\n\n/**\n * @param \\Some\\Item $item\n */\nfunction run(Item $item) {}\n",
        );
    }

    #[test]
    fn imports_a_name_a_string_or_a_description_writes_bare() {
        check_configured(
            SHORT_CLASSES,
            "<?php\n\nnamespace App;\n\n/**\n * Logs the Exception.\n */\nfunction run(\\Exception $exception) {\n    return 'Exception';\n}\n",
            "<?php\n\nnamespace App;\n\nuse Exception;\n\n/**\n * Logs the Exception.\n */\nfunction run(Exception $exception) {\n    return 'Exception';\n}\n",
        );
    }

    #[test]
    fn skips_a_short_name_an_aliased_import_ends_with() {
        let source =
            "<?php\n\nnamespace App;\n\nuse Office\\Exception as OfficeException;\n\nthrow new \\Exception();\n";
        check_configured(SHORT_CLASSES, source, source);
    }

    #[test]
    fn imports_a_native_class_in_a_docblock() {
        check_configured(
            SHORT_CLASSES,
            "<?php\n\nnamespace App;\n\n/** @var \\SimpleXMLElement $node */\n$node = load();\n",
            "<?php\n\nnamespace App;\n\nuse SimpleXMLElement;\n\n/** @var SimpleXMLElement $node */\n$node = load();\n",
        );
    }

    #[test]
    fn imports_the_code_name_when_a_docblock_names_another_class() {
        check_configured(
            SHORT_CLASSES,
            "<?php\n\nnamespace App;\n\n/**\n * @throws \\Office\\Exception\n */\nfunction run() {\n    throw new \\Exception();\n}\n",
            "<?php\n\nnamespace App;\n\nuse Exception;\n\n/**\n * @throws \\Office\\Exception\n */\nfunction run() {\n    throw new Exception();\n}\n",
        );
    }

    #[test]
    fn imports_functions_and_constants_after_the_classes() {
        check(
            "<?php\n\nnamespace App;\n\nreturn \\Lib\\Text\\split(\\Lib\\SEPARATOR, new \\Lib\\Item(), \\Lib\\Text\\split(''));\n",
            "<?php\n\nnamespace App;\n\nuse Lib\\Item;\nuse const Lib\\SEPARATOR;\nuse function Lib\\Text\\split;\n\nreturn split(SEPARATOR, new Item(), split(''));\n",
        );
    }

    #[test]
    fn shortens_a_function_of_the_namespace_without_import() {
        check(
            "<?php\n\nnamespace App;\n\nfunction run() {}\n\n\\App\\run();\n",
            "<?php\n\nnamespace App;\n\nfunction run() {}\n\nrun();\n",
        );
    }

    #[test]
    fn skips_a_global_function_and_a_short_name_a_bare_call_or_another_import_takes() {
        let source = "<?php\n\nnamespace App;\n\nuse function Other\\trim;\n\n\\strlen('');\n\\Lib\\count([]);\ncount([]);\n\\Lib\\trim('');\n";
        check(source, source);
    }

    #[test]
    fn imports_the_first_function_of_a_short_name_in_any_case() {
        check(
            "<?php\n\nnamespace App;\n\n\\urls\\Needprofile();\n\\stuff\\NeedProfile();\n",
            "<?php\n\nnamespace App;\n\nuse function urls\\Needprofile;\n\nNeedprofile();\n\\stuff\\NeedProfile();\n",
        );
    }

    #[test]
    fn reuses_a_class_of_a_group_use() {
        check(
            "<?php\n\nnamespace App;\n\nuse Lib\\{Item};\n\nnew \\Lib\\Item();\n",
            "<?php\n\nnamespace App;\n\nuse Lib\\{Item};\n\nnew Item();\n",
        );
    }

    #[test]
    fn imports_doctrine_annotations_nested_ones_too() {
        check(
            "<?php\n\nnamespace App;\n\nclass Controller\n{\n    /**\n     * @\\Symfony\\Routing\\Route(\"/first\", methods={\"GET\"})\n     * @\\Doc\\Property(items=@\\Doc\\Items(type=\"int\"))\n     */\n    public function run()\n    {\n    }\n}\n",
            "<?php\n\nnamespace App;\n\nuse Doc\\Items;\nuse Doc\\Property;\nuse Symfony\\Routing\\Route;\n\nclass Controller\n{\n    /**\n     * @Route(\"/first\", methods={\"GET\"})\n     * @Property(items=@Items(type=\"int\"))\n     */\n    public function run()\n    {\n    }\n}\n",
        );
    }

    #[test]
    fn prints_the_values_of_an_imported_annotation_as_rector_does() {
        check(
            "<?php\n\nnamespace App;\n\nclass Entity\n{\n    /**\n     * @\\Doc\\ManyToMany( targetEntity = \"Comment, one\" , cascade={\"persist\",\"remove\"})\n     * @\\Doc\\OrderBy({\"createdAt\" = \"DESC\"})\n     */\n    public $property;\n}\n",
            "<?php\n\nnamespace App;\n\nuse Doc\\ManyToMany;\nuse Doc\\OrderBy;\n\nclass Entity\n{\n    /**\n     * @ManyToMany(targetEntity=\"Comment, one\", cascade={\"persist\", \"remove\"})\n     * @OrderBy({\"createdAt\"=\"DESC\"})\n     */\n    public $property;\n}\n",
        );
    }

    #[test]
    fn skips_an_annotation_written_without_leading_backslash_in_a_namespace() {
        let source = "<?php\n\nnamespace App;\n\n/**\n * @ORM\\Table(\"name\")\n * @Some\\Mapping\\Entity()\n */\nclass Entry\n{\n}\n";
        check(source, source);
    }

    #[test]
    fn imports_docblock_names_in_sorted_order() {
        check_configured(
            SHORT_CLASSES,
            "<?php\n\nnamespace App;\n\n/**\n * @\\Sym\\Route(\"/\")\n * @return \\DateTimeImmutable\n */\nfunction run()\n{\n}\n",
            "<?php\n\nnamespace App;\n\nuse DateTimeImmutable;\nuse Sym\\Route;\n\n/**\n * @Route(\"/\")\n * @return DateTimeImmutable\n */\nfunction run()\n{\n}\n",
        );
    }

    #[test]
    fn imports_names_of_method_mixin_and_extends_tags() {
        check_configured(
            SHORT_CLASSES,
            "<?php\n\nnamespace App;\n\n/**\n * @method \\DateTimeImmutable at(\\DateTimeZone $zone, int $hour = 0) The \\Exception text\n * @mixin \\ArrayObject\n * @extends \\ArrayIterator<int, \\Stringable>\n */\nclass Day\n{\n}\n",
            "<?php\n\nnamespace App;\n\nuse ArrayIterator;\nuse ArrayObject;\nuse DateTimeImmutable;\nuse DateTimeZone;\nuse Stringable;\n\n/**\n * @method DateTimeImmutable at(DateTimeZone $zone, int $hour = 0) The \\Exception text\n * @mixin ArrayObject\n * @extends ArrayIterator<int, Stringable>\n */\nclass Day\n{\n}\n",
        );
    }

    #[test]
    fn imports_the_return_type_of_a_callable() {
        check_configured(
            SHORT_CLASSES,
            "<?php\n\nnamespace App;\n\n/**\n * @param callable(\\DateTimeZone): \\DateTimeImmutable $factory\n */\nfunction run($factory)\n{\n}\n",
            "<?php\n\nnamespace App;\n\nuse DateTimeImmutable;\nuse DateTimeZone;\n\n/**\n * @param callable(DateTimeZone): DateTimeImmutable $factory\n */\nfunction run($factory)\n{\n}\n",
        );
    }

    #[test]
    fn shortens_the_declared_class_of_the_file_namespace() {
        check(
            "<?php\n\nnamespace App;\n\nclass Response\n{\n    public static function make(): \\App\\Response\n    {\n        return new \\App\\Response();\n    }\n}\n",
            "<?php\n\nnamespace App;\n\nclass Response\n{\n    public static function make(): Response\n    {\n        return new Response();\n    }\n}\n",
        );
    }

    #[test]
    fn leaves_a_class_of_another_namespace_the_file_declares_the_name_of() {
        let source = "<?php\n\nnamespace App;\n\nclass Response\n{\n    public function make(): \\Lib\\Response\n    {\n    }\n}\n";
        check(source, source);
    }

    #[test]
    fn moves_the_comment_of_the_first_import_to_the_new_first_one() {
        check(
            "<?php\n\nnamespace App;\n\n/**\n * License\n */\n\nuse Lib\\A;\n\nnew A();\nnew \\Lib\\B();\n",
            "<?php\n\nnamespace App;\n\n/**\n * License\n */\n\nuse Lib\\A;\nuse Lib\\B;\n\nnew A();\nnew B();\n",
        );
    }

    #[test]
    fn writes_a_class_imported_under_an_alias_as_the_alias() {
        check(
            "<?php\n\nnamespace App;\n\nuse Lib\\Item as LibItem;\n\nfinal class Box extends \\Lib\\Item\n{\n}\n",
            "<?php\n\nnamespace App;\n\nuse Lib\\Item as LibItem;\n\nfinal class Box extends LibItem\n{\n}\n",
        );
    }

    #[test]
    fn imports_one_of_short_names_differing_in_case_only() {
        check(
            "<?php\n\nnamespace App;\n\n\\urls\\Needprofile::run();\n\\stuff\\NeedProfile::run();\n",
            "<?php\n\nnamespace App;\n\nuse urls\\Needprofile;\n\nNeedprofile::run();\n\\stuff\\NeedProfile::run();\n",
        );
    }

    const PARTIAL: &str =
        r#"{"remove_unused_imports": true, "import_short_classes": true, "partial_imports": ["PhpParser\\Node"]}"#;

    #[test]
    fn writes_fully_qualified_names_under_the_partially_imported_namespace() {
        check_configured(
            PARTIAL,
            "<?php\n\nnamespace App;\n\nfinal class Some\n{\n    /**\n     * @return \\PhpParser\\Node\\Expr\\Assign[]\n     */\n    public function run(\\PhpParser\\Node $node, \\PhpParser\\NodeTraverser $traverser): array\n    {\n        return [new \\PhpParser\\Node\\Expr\\Assign($node, $node)];\n    }\n}\n",
            "<?php\n\nnamespace App;\n\nuse PhpParser\\Node;\nuse PhpParser\\NodeTraverser;\n\nfinal class Some\n{\n    /**\n     * @return Node\\Expr\\Assign[]\n     */\n    public function run(Node $node, NodeTraverser $traverser): array\n    {\n        return [new Node\\Expr\\Assign($node, $node)];\n    }\n}\n",
        );
    }

    #[test]
    fn writes_imported_classes_under_the_partially_imported_namespace() {
        check_configured(
            PARTIAL,
            "<?php\n\nnamespace App;\n\nuse PhpParser\\Node\\Expr\\Assign;\nuse PhpParser\\Node\\Expr\\Variable;\n\nfinal class Some\n{\n    /**\n     * @param Variable[] $variables\n     * @return iterable<Assign>\n     */\n    public function run(array $variables): iterable\n    {\n        yield new Assign($variables[0], $variables[1]);\n    }\n}\n",
            "<?php\n\nnamespace App;\n\nuse PhpParser\\Node;\n\nfinal class Some\n{\n    /**\n     * @param Node\\Expr\\Variable[] $variables\n     * @return iterable<Node\\Expr\\Assign>\n     */\n    public function run(array $variables): iterable\n    {\n        yield new Node\\Expr\\Assign($variables[0], $variables[1]);\n    }\n}\n",
        );
    }

    #[test]
    fn writes_a_nested_partial_name_under_the_configured_namespace() {
        check_configured(
            PARTIAL,
            "<?php\n\nnamespace App;\n\nuse PhpParser\\Node\\Expr;\n\nfunction run(Expr $expr): bool\n{\n    return $expr instanceof Expr\\Assign;\n}\n",
            "<?php\n\nnamespace App;\n\nuse PhpParser\\Node;\n\nfunction run(Node\\Expr $expr): bool\n{\n    return $expr instanceof Node\\Expr\\Assign;\n}\n",
        );
    }

    #[test]
    fn writes_a_partial_name_under_the_alias_of_the_namespace() {
        check_configured(
            PARTIAL,
            "<?php\n\nnamespace App;\n\nuse PhpParser\\Node as PhpParserNode;\nuse PhpParser\\Node\\Expr\\Assign;\n\nfunction run(PhpParserNode $node): bool\n{\n    return $node instanceof Assign;\n}\n",
            "<?php\n\nnamespace App;\n\nuse PhpParser\\Node as PhpParserNode;\n\nfunction run(PhpParserNode $node): bool\n{\n    return $node instanceof PhpParserNode\\Expr\\Assign;\n}\n",
        );
    }

    #[test]
    fn keeps_partial_names_an_alias_a_conflict_or_the_namespace_gives() {
        for source in [
            "<?php\n\nnamespace App;\n\nuse PhpParser\\Node\\Expr\\Assign as AssignExpr;\n\n/**\n * @return AssignExpr[]\n */\nfunction run(AssignExpr $assign): array\n{\n    return [$assign];\n}\n",
            "<?php\n\nnamespace App;\n\nuse PhpParser\\Node;\n\n/**\n * @return iterable<Node\\Expr\\Assign>\n */\nfunction run(Node\\Expr $expr): iterable\n{\n    yield new Node\\Expr\\Assign($expr, $expr);\n}\n",
            "<?php\n\nnamespace App;\n\nuse PhpParser\\Node\\Expr\\Assign;\n\nfinal class Node\n{\n    public function run(Assign $assign): void\n    {\n    }\n}\n",
            "<?php\n\nnamespace App;\n\nuse PhpParser\\Node\\Expr\\Assign;\nuse PHPStan\\PhpDocParser\\Ast\\Node;\n\n/**\n * @return Assign[]\n */\nfunction run(Node $node, Assign $assign): array\n{\n    return [$assign];\n}\n",
            "<?php\n\nnamespace App;\n\nuse Lib\\Tree as Node;\n\nfunction run(\\PhpParser\\Node\\Expr\\Assign $assign, Node\\Leaf $leaf): void\n{\n}\n",
            "<?php\n\nnamespace PhpParser\\Node\\Expr;\n\n/**\n * @return Assign[]\n */\nfunction run(Assign $assign): array\n{\n    return [$assign];\n}\n",
            "<?php\n\nnamespace App;\n\nfunction run(\\PhpParser\\Node\\Expr\\Assign $assign, Node $node): void\n{\n}\n",
        ] {
            check_configured(PARTIAL, source, source);
        }
    }

    #[test]
    fn shortens_a_global_class_in_a_braced_namespace_without_import() {
        let configuration = r#"{"import_short_classes": true}"#;
        check_configured(
            configuration,
            "<?php\n\nnamespace\n{\n    function create()\n    {\n        return new \\DateTime();\n    }\n}\n",
            "<?php\n\nnamespace\n{\n    function create()\n    {\n        return new DateTime();\n    }\n}\n",
        );
        let source =
            "<?php\n\nnamespace App\n{\n    function create()\n    {\n        return new \\Lib\\Item();\n    }\n}\n";
        check_configured(configuration, source, source);
    }
}
