//! Imports the fully qualified class names rules add, when the project prefers imports: the short name goes to the
//! code and a `use` goes to the file's imports.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use php_parser::ast::{Arena, Node};
use php_parser::token::{Token, TokenId};

use crate::classsignature::vendor::vendor_dir;
use crate::rule::internal::docblock;
use crate::rule::internal::nodeutil::{identifier_name, name_text, text};
use crate::rule::internal::nodewalk::{for_each_token, for_each_token_mut, inspect, inspect_mut};
use crate::rule::internal::tokens::{with_trivia, with_value};

/// Whether added names are imported.
pub enum ImportNames {
    Always(String),
    /// Like `Always`, but a class of one of the namespaces is written under its imported namespace, as
    /// `Node\Expr\Assign` with `use PhpParser\Node;`.
    Partially {
        reason: String,
        namespaces: Vec<String>,
    },
    Never(String),
    /// As the file does: imported when it imports classes already, fully qualified in any other, as Rector writes it.
    AsFile(String),
    /// Per namespace, by what the project's files do.
    Convention(Convention),
}

impl ImportNames {
    pub fn imports(&self, namespace: &str) -> bool {
        match self {
            ImportNames::Always(_) | ImportNames::Partially { .. } | ImportNames::AsFile(_) => true,
            ImportNames::Never(_) => false,
            ImportNames::Convention(convention) => convention.prefers_import(namespace),
        }
    }

    /// The most specific namespace to import instead of the class.
    fn partial_import(&self, class_name: &str) -> Option<&str> {
        let ImportNames::Partially { namespaces, .. } = self else {
            return None;
        };
        namespaces
            .iter()
            .map(String::as_str)
            .filter(|namespace| {
                class_name
                    .strip_prefix(namespace)
                    .is_some_and(|rest| rest.starts_with('\\'))
            })
            .max_by_key(|namespace| namespace.len())
    }

    /// The decision for the summary, one line per namespace for the convention.
    pub fn describe(&self, namespaces: &[String]) -> Vec<String> {
        match self {
            ImportNames::Always(reason) | ImportNames::Partially { reason, .. } => {
                vec![format!("import names: yes - {reason}")]
            }
            ImportNames::AsFile(reason) => vec![format!("import names: as the file - {reason}")],
            ImportNames::Never(reason) => {
                vec![format!("import names: no - {reason}")]
            }
            ImportNames::Convention(convention) => namespaces
                .iter()
                .map(|namespace| {
                    let (decided_by, imported, qualified) = convention.counts(namespace);
                    let answer = if convention.prefers_import(namespace) {
                        "yes"
                    } else {
                        "no"
                    };
                    let from = match decided_by {
                        Some(parent) if !parent.eq_ignore_ascii_case(namespace) => {
                            format!(", as its parent {parent}")
                        }
                        _ => String::new(),
                    };
                    format!(
                        "import names: {answer} - project convention for {namespace}{from} \
                         ({imported} files import it, {qualified} write it fully qualified)"
                    )
                })
                .collect(),
        }
    }
}

/// Counts, per lowercased namespace, the files importing a class from it and the files writing one fully qualified.
#[derive(Default)]
pub struct Convention {
    imported: HashMap<String, usize>,
    qualified: HashMap<String, usize>,
}

impl Convention {
    /// Records one file.
    pub fn collect(&mut self, root: &Node<'_>) {
        let mut imported = HashSet::new();
        let mut qualified = HashSet::new();
        inspect(root, &mut |node| {
            match node {
                Node::StmtUseList(list) if list.r#type.is_none() => {
                    for item in list.uses.iter().flatten() {
                        if let Node::StmtUse(item) = item
                            && let Some(name) = &item.r#use
                        {
                            imported.extend(namespace_of(&name_text(name)));
                        }
                    }
                    return false;
                }
                Node::StmtGroupUseList(list) if list.r#type.is_none() => {
                    let prefix = list.prefix.as_ref().map(name_text).unwrap_or_default();
                    for item in list.uses.iter().flatten() {
                        if let Node::StmtUse(item) = item
                            && let Some(name) = &item.r#use
                        {
                            imported.extend(namespace_of(&format!("{prefix}\\{}", name_text(name))));
                        }
                    }
                    return false;
                }
                Node::NameFullyQualified(_) => qualified.extend(namespace_of(&name_text(node))),
                _ => {}
            }
            true
        });
        for namespace in imported {
            *self.imported.entry(namespace).or_default() += 1;
        }
        for namespace in qualified {
            *self.qualified.entry(namespace).or_default() += 1;
        }
    }

    /// Folds in the counts of other files.
    pub fn merge(&mut self, other: Convention) {
        for (namespace, count) in other.imported {
            *self.imported.entry(namespace).or_default() += count;
        }
        for (namespace, count) in other.qualified {
            *self.qualified.entry(namespace).or_default() += count;
        }
    }

    /// The counts of the namespace, or of its nearest parent the files use when they use it nowhere, with the
    /// namespace they come from, as written.
    fn counts<'n>(&self, namespace: &'n str) -> (Option<&'n str>, usize, usize) {
        let mut current = namespace;
        loop {
            let key = current.to_ascii_lowercase();
            let imported = self.imported.get(&key).copied().unwrap_or_default();
            let qualified = self.qualified.get(&key).copied().unwrap_or_default();
            if imported > 0 || qualified > 0 {
                return (Some(current), imported, qualified);
            }
            match current.rsplit_once('\\') {
                Some((parent, _)) => current = parent,
                None => return (None, 0, 0),
            }
        }
    }

    /// Imported somewhere, and written fully qualified in fewer files than imported; a namespace the files use
    /// nowhere goes by its nearest parent.
    pub fn prefers_import(&self, namespace: &str) -> bool {
        let (_, imported, qualified) = self.counts(namespace);
        imported > 0 && qualified < imported
    }
}

/// The lowercased namespace of a class name, none for a global one.
fn namespace_of(name: &str) -> Option<String> {
    name.rsplit_once('\\')
        .map(|(namespace, _)| namespace.to_ascii_lowercase())
}

/// The nearest directory holding a composer.json, from the path up.
pub fn project_root(path: &Path) -> Option<PathBuf> {
    let path = fs::canonicalize(path).ok()?;
    path.ancestors()
        .find(|directory| directory.join("composer.json").is_file())
        .map(Path::to_path_buf)
}

/// The nearest directory whose vendor directory holds Composer's autoload maps, from the path up - in a monorepo
/// it may sit above the nearest composer.json.
pub fn vendor_root(path: &Path) -> Option<PathBuf> {
    let path = fs::canonicalize(path).ok()?;
    path.ancestors()
        .find(|directory| vendor_dir(directory).is_some())
        .map(Path::to_path_buf)
}

/// The coding standard config in the project root that enforces imports, with the setting that does.
pub fn coding_standard_import(root: &Path) -> Option<String> {
    let read = |file: &str| fs::read_to_string(root.join(file)).ok();
    for file in [".php-cs-fixer.php", ".php-cs-fixer.dist.php"] {
        if let Some(config) = read(file)
            && config.contains("fully_qualified_strict_types")
            && imports_symbols(&config)
        {
            return Some(format!("{file} sets fully_qualified_strict_types import_symbols"));
        }
    }
    if let Some(config) = read("ecs.php") {
        if config.contains("FullyQualifiedStrictTypesFixer") && imports_symbols(&config) {
            return Some("ecs.php sets FullyQualifiedStrictTypesFixer import_symbols".to_string());
        }
        if config.contains("ReferenceUsedNamesOnlySniff") {
            return Some("ecs.php uses ReferenceUsedNamesOnlySniff".to_string());
        }
    }
    for file in ["phpcs.xml", "phpcs.xml.dist", ".phpcs.xml", ".phpcs.xml.dist"] {
        if read(file).is_some_and(|config| config.contains("SlevomatCodingStandard.Namespaces.ReferenceUsedNamesOnly"))
        {
            return Some(format!(
                "{file} uses SlevomatCodingStandard.Namespaces.ReferenceUsedNamesOnly"
            ));
        }
    }
    if read("pint.json")
        .is_some_and(|config| config.contains("fully_qualified_strict_types") && imports_symbols(&config))
    {
        return Some("pint.json sets fully_qualified_strict_types import_symbols".to_string());
    }
    None
}

/// Whether a config sets `import_symbols` to true, in PHP or JSON.
fn imports_symbols(config: &str) -> bool {
    let compact: String = config.chars().filter(|character| !character.is_whitespace()).collect();
    [
        "'import_symbols'=>true",
        "\"import_symbols\"=>true",
        "\"import_symbols\":true",
    ]
    .iter()
    .any(|setting| compact.contains(setting))
}

/// What importing did in one file.
#[derive(Debug, Default, PartialEq)]
pub struct FileImports {
    /// Namespaces of the names the rules added, as written.
    pub namespaces: Vec<String>,
    /// Why names to import stayed fully qualified.
    pub skipped: Vec<String>,
}

/// Whether the file imports a class.
pub fn imports_classes(root: &Node<'_>) -> bool {
    let mut imports = false;
    inspect(root, &mut |node| {
        imports |= match node {
            Node::StmtUseList(list) => list.r#type.is_none(),
            Node::StmtGroupUseList(list) => list.r#type.is_none(),
            _ => false,
        };
        matches!(node, Node::Root(_) | Node::StmtNamespace(_))
    });
    imports
}

/// Shortens the fully qualified class names the rules added - in name nodes, type tokens and new docblocks, whose
/// tokens are not in the source. A name the file already imports, or one of the file's namespace, always goes short;
/// others are imported when the decision says so and the short name is free.
pub fn import_added_names<'a>(
    arena: &'a Arena,
    root: &mut Node<'a>,
    source: &[u8],
    decision: &ImportNames,
) -> FileImports {
    let mut result = FileImports::default();
    let added = added_names(root, source);
    let mut any_wanted = false;
    for name in &added {
        let Some((namespace, _)) = name.rsplit_once('\\') else {
            continue;
        };
        if !result.namespaces.iter().any(|seen| seen == namespace) {
            result.namespaces.push(namespace.to_string());
        }
        any_wanted |= decision.imports(namespace);
    }
    if added.is_empty() {
        return result;
    }

    let Node::Root(file) = &*root else {
        return result;
    };
    let statements = file.stmts.as_deref().unwrap_or_default();
    let namespace_names: Vec<String> = statements
        .iter()
        .filter_map(|statement| match statement {
            Node::StmtNamespace(namespace) => Some(namespace.name.as_ref().map(name_text).unwrap_or_default()),
            _ => None,
        })
        .collect();
    let braced = statements.iter().any(
        |statement| matches!(statement, Node::StmtNamespace(namespace) if namespace.open_curly_bracket_tkn.is_some()),
    );
    let has_imports = statements
        .iter()
        .any(|statement| matches!(statement, Node::StmtUseList(_) | Node::StmtGroupUseList(_)));
    if namespace_names.len() > 1 || braced {
        if any_wanted {
            result.skipped.push("several or braced namespaces".to_string());
        }
        return result;
    }
    if namespace_names.is_empty() && !has_imports {
        if any_wanted {
            result.skipped.push("no namespace and no imports".to_string());
        }
        return result;
    }
    let current_namespace = namespace_names.first().map(|name| name.to_ascii_lowercase());

    let file_scope = FileScope::read(root, source);
    let mut short_names = HashMap::new();
    let mut to_add = Vec::new();
    // lowercased short names given out here, with the lowercased class each stands for
    let mut given: HashMap<String, String> = HashMap::new();
    for name in added {
        let lowered = name.to_ascii_lowercase();
        let Some((namespace, short)) = name.rsplit_once('\\') else {
            continue;
        };
        let short = short.to_string();
        let lowered_short = short.to_ascii_lowercase();
        if let Some(alias) = file_scope.alias_of(&lowered) {
            short_names.insert(name, alias);
        } else if current_namespace.as_deref() == Some(namespace.to_ascii_lowercase().as_str())
            && !file_scope.aliases.contains(&lowered_short)
            && given.get(&lowered_short).is_none_or(|class| *class == lowered)
        {
            given.insert(lowered_short, lowered);
            short_names.insert(name, short);
        } else if let Some(relative) = file_scope.relative_name(&name, current_namespace.as_deref()) {
            short_names.insert(name, relative);
        } else if let Some(import) = decision.partial_import(&name) {
            let lowered_import = import.to_ascii_lowercase();
            let import_short = import.rsplit('\\').next().unwrap_or(import);
            let key = import_short.to_ascii_lowercase();
            let imported_name = if let Some(alias) = file_scope.alias_of(&lowered_import) {
                alias
            } else if given.get(&key) == Some(&lowered_import) {
                import_short.to_string()
            } else if file_scope.taken.contains(&key) || given.contains_key(&key) {
                result
                    .skipped
                    .push(format!("{import_short} is already taken, {name} stays fully qualified"));
                continue;
            } else {
                given.insert(key, lowered_import);
                to_add.push(import.to_string());
                import_short.to_string()
            };
            let partial_name = format!("{imported_name}{}", &name[import.len()..]);
            short_names.insert(name, partial_name);
        } else if given.get(&lowered_short) == Some(&lowered) {
            short_names.insert(name, short);
        } else if !decision.imports(namespace) {
            continue;
        } else if file_scope.taken.contains(&lowered_short) || given.contains_key(&lowered_short) {
            result
                .skipped
                .push(format!("{short} is already taken, {name} stays fully qualified"));
        } else {
            given.insert(lowered_short, lowered);
            short_names.insert(name.clone(), short);
            to_add.push(name);
        }
    }
    if short_names.is_empty() {
        return result;
    }

    shorten(arena, root, source, &short_names);
    if !to_add.is_empty() {
        insert_imports(arena, root, to_add);
    }
    result
}

/// The fully qualified class names rules added, in order, each once: name nodes whose tokens a rule allocated, names
/// in type tokens a rule allocated, and names in docblocks a rule allocated that the source does not hold.
fn added_names(root: &Node<'_>, source: &[u8]) -> Vec<String> {
    let mut names = Vec::new();
    let functions = function_names(root);
    inspect(root, &mut |node| {
        if let Node::NameFullyQualified(_) = node
            && is_added(node, source)
            && !functions.contains(&address(node))
        {
            let name = name_text(node);
            if name.contains('\\') && !names.contains(&name) {
                names.push(name);
            }
        }
        true
    });
    for_each_token(root, &mut |token| {
        for (text, in_docblock) in added_texts(token, source) {
            for (start, end) in qualified_names(text) {
                if in_docblock && source_holds(source, &text[start..end]) {
                    continue;
                }
                let name = &text[start + 1..end];
                if !names.iter().any(|seen| seen == name) {
                    names.push(name.to_string());
                }
            }
        }
    });
    names
}

/// The names of called functions and fetched constants, which a class import does not cover.
fn function_names(root: &Node<'_>) -> HashSet<usize> {
    let mut names = HashSet::new();
    inspect(root, &mut |node| {
        match node {
            Node::ExprFunctionCall(call) => names.extend(call.function.as_ref().map(address)),
            Node::ExprConstFetch(fetch) => names.extend(fetch.r#const.as_ref().map(address)),
            _ => {}
        }
        true
    });
    names
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

/// The texts of a token a rule allocated that may name classes, each with whether it is a docblock: its own value
/// when it is a type identifier, and new docblocks among its trivia.
fn added_texts<'a>(token: &Token<'a>, source: &[u8]) -> Vec<(&'a str, bool)> {
    let mut texts = Vec::new();
    if is_added_type(token, source) {
        texts.push((text(token.value), false));
    }
    for trivia in token.free_floating.unwrap_or_default() {
        if is_added_doc_comment(trivia, source) {
            texts.push((text(trivia.value), true));
        }
    }
    texts
}

fn is_allocated(token: &Token<'_>, source: &[u8]) -> bool {
    token
        .value
        .is_some_and(|value| !source.as_ptr_range().contains(&value.as_ptr()))
}

/// A `T_STRING` a rule allocated holding a type, e.g. `?\App\Photo`.
fn is_added_type(token: &Token<'_>, source: &[u8]) -> bool {
    token.id == TokenId::T_STRING && is_allocated(token, source) && text(token.value).contains('\\')
}

fn is_added_doc_comment(token: &Token<'_>, source: &[u8]) -> bool {
    token.id == TokenId::T_DOC_COMMENT && is_allocated(token, source)
}

/// The byte ranges of the fully qualified names in a text, leading `\` included, at least two parts each; in a
/// docblock, the caller leaves out names the source holds, as the rule may have copied them.
fn qualified_names(text: &str) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let is_name_byte = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80;
    let mut ranges = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'\\' || (index > 0 && (is_name_byte(bytes[index - 1]) || bytes[index - 1] == b'\\')) {
            index += 1;
            continue;
        }
        let start = index;
        let mut parts = 0;
        while index < bytes.len()
            && bytes[index] == b'\\'
            && bytes
                .get(index + 1)
                .is_some_and(|byte| is_name_byte(*byte) && !byte.is_ascii_digit())
        {
            index += 1;
            while index < bytes.len() && is_name_byte(bytes[index]) {
                index += 1;
            }
            parts += 1;
        }
        if parts >= 2 && bytes.get(index) != Some(&b'\\') {
            ranges.push((start, index));
        }
        index = index.max(start + 1);
    }
    ranges
}

/// Whether the source holds the name, leading `\` included, as a whole name.
fn source_holds(source: &[u8], name: &str) -> bool {
    let needle = name.as_bytes();
    source.windows(needle.len()).enumerate().any(|(index, window)| {
        window.eq_ignore_ascii_case(needle)
            && source
                .get(index + needle.len())
                .is_none_or(|byte| !(byte.is_ascii_alphanumeric() || *byte == b'_' || *byte >= 0x80 || *byte == b'\\'))
    })
}

/// Whether a name's first part points outside the source, into tokens a rule allocated.
fn is_added(node: &Node<'_>, source: &[u8]) -> bool {
    let parts = match node {
        Node::Name(name) => name.parts.as_deref(),
        Node::NameFullyQualified(name) => name.parts.as_deref(),
        _ => None,
    };
    let Some(Node::NamePart(part)) = parts.and_then(<[Node<'_>]>::first) else {
        return false;
    };
    part.value
        .is_some_and(|value| !source.as_ptr_range().contains(&value.as_ptr()))
}

/// The lowercased names the docblocks of the source write unqualified in the type a tag opens with: importing
/// another class under one would change what the docblock means.
fn docblock_names(source: &[u8]) -> HashSet<String> {
    let mut names = HashSet::new();
    let source = String::from_utf8_lossy(source);
    let mut rest = source.as_ref();
    while let Some(start) = rest.find("/**") {
        let end = rest[start..].find("*/").map_or(rest.len(), |end| start + end);
        for line in rest[start..end].lines() {
            let Some(tag) = docblock::parse_tag_line(line) else {
                continue;
            };
            let type_text = match tag.name.as_str() {
                "@param" | "@var" | "@return" => tag.r#type.as_str(),
                "@throws" | "@property" | "@property-read" | "@property-write" => {
                    tag.description.split_whitespace().next().unwrap_or_default()
                }
                _ => continue,
            };
            let is_name_character =
                |character: char| character.is_alphanumeric() || matches!(character, '_' | '\\' | '$');
            for name in type_text.split(|character| !is_name_character(character)) {
                if name.starts_with(|first: char| first.is_alphabetic() || first == '_') && !name.contains('\\') {
                    names.insert(name.to_ascii_lowercase());
                }
            }
        }
        rest = &rest[end..];
    }
    names
}

/// The names a new import must not clash with.
struct FileScope {
    /// Lowercased imported class name to its alias, as written.
    imports: HashMap<String, String>,
    /// Lowercased short names already in use: aliases, declared classes and unqualified names in the source and
    /// its docblock types.
    taken: HashSet<String>,
    /// Lowercased aliases of the class imports.
    aliases: HashSet<String>,
    /// Lowercased qualified names the source writes relative to the namespace, as `Laravel\Repo`.
    relative: HashSet<String>,
}

impl FileScope {
    fn read(root: &Node<'_>, source: &[u8]) -> FileScope {
        let mut scope = FileScope {
            imports: HashMap::new(),
            taken: HashSet::new(),
            aliases: HashSet::new(),
            relative: HashSet::new(),
        };
        inspect(root, &mut |node| {
            match node {
                Node::StmtUseList(list) => {
                    for item in list.uses.iter().flatten() {
                        scope.add_use(item, "", list.r#type.is_none());
                    }
                    return false;
                }
                Node::StmtGroupUseList(list) => {
                    let prefix = list.prefix.as_ref().map(name_text).unwrap_or_default();
                    for item in list.uses.iter().flatten() {
                        scope.add_use(item, &prefix, list.r#type.is_none());
                    }
                    return false;
                }
                Node::StmtClass(class) => scope.take(identifier_name(class.name.as_ref())),
                Node::StmtInterface(interface) => scope.take(identifier_name(interface.name.as_ref())),
                Node::StmtTrait(declaration) => scope.take(identifier_name(declaration.name.as_ref())),
                Node::StmtEnum(declaration) => scope.take(identifier_name(declaration.name.as_ref())),
                Node::Name(name)
                    if name.parts.as_ref().is_some_and(|parts| parts.len() == 1) && !is_added(node, source) =>
                {
                    scope.taken.insert(name_text(node).to_ascii_lowercase());
                }
                Node::Name(_) if !is_added(node, source) => {
                    scope.relative.insert(name_text(node).to_ascii_lowercase());
                }
                _ => {}
            }
            true
        });
        scope.taken.extend(docblock_names(source));
        scope
    }

    fn add_use(&mut self, item: &Node<'_>, prefix: &str, is_class: bool) {
        let Node::StmtUse(item) = item else {
            return;
        };
        let Some(name) = &item.r#use else {
            return;
        };
        let name = match prefix {
            "" => name_text(name),
            prefix => format!("{prefix}\\{}", name_text(name)),
        };
        let alias = identifier_name(item.alias.as_ref())
            .map(str::to_string)
            .unwrap_or_else(|| name.rsplit('\\').next().unwrap_or_default().to_string());
        self.taken.insert(alias.to_ascii_lowercase());
        let item_is_class = is_class && item.r#type.is_none();
        if item_is_class {
            self.aliases.insert(alias.to_ascii_lowercase());
            self.imports.insert(name.to_ascii_lowercase(), alias);
        }
    }

    fn take(&mut self, name: Option<&str>) {
        if let Some(name) = name {
            self.taken.insert(name.to_ascii_lowercase());
        }
    }

    fn alias_of(&self, lowered_name: &str) -> Option<String> {
        self.imports.get(lowered_name).cloned()
    }

    /// The name relative to the file's namespace, when the source already writes the class so, as
    /// `Laravel\Repo` in `namespace App;`, and no import takes its first part.
    fn relative_name(&self, name: &str, lowered_namespace: Option<&str>) -> Option<String> {
        let namespace = lowered_namespace?;
        let rest = name.get(namespace.len()..)?.strip_prefix('\\')?;
        let first = rest.split_once('\\')?.0;
        (name.get(..namespace.len())?.eq_ignore_ascii_case(namespace)
            && self.relative.contains(&rest.to_ascii_lowercase())
            && !self.aliases.contains(&first.to_ascii_lowercase()))
        .then(|| rest.to_string())
    }
}

/// Prints the added names with the given short names: the leading `\` and the namespace parts go, their trivia stays.
fn shorten<'a>(arena: &'a Arena, root: &mut Node<'a>, source: &[u8], short_names: &HashMap<String, String>) {
    let functions = function_names(root);
    inspect_mut(root, &mut |node| {
        if !matches!(node, Node::NameFullyQualified(_)) || !is_added(node, source) || functions.contains(&address(node))
        {
            return true;
        }
        let Some(short) = short_names.get(&name_text(node)) else {
            return true;
        };
        let Node::NameFullyQualified(name) = node else {
            return true;
        };
        if let Some(separator) = name.ns_separator_tkn {
            name.ns_separator_tkn = Some(with_value(arena, separator, ""));
        }
        if let Some(parts) = name.parts.as_mut() {
            let keep_from = parts.len().saturating_sub(1);
            parts.drain(..keep_from);
            if let Some(Node::NamePart(part)) = parts.first_mut() {
                let value: &'a str = arena.alloc_str(short);
                part.value = Some(value.as_bytes());
                part.string_tkn = part.string_tkn.map(|token| with_value(arena, token, short));
            }
        }
        if let Some(separators) = name.separator_tkns.as_mut() {
            separators.clear();
        }
        false
    });
    for_each_token_mut(root, &mut |slot| {
        let token: &'a Token<'a> = slot;
        let mut changed = false;
        let mut value = None;
        if is_added_type(token, source)
            && let Some(rewritten) = shorten_text(text(token.value), source, short_names, false)
        {
            value = Some(rewritten);
            changed = true;
        }
        let mut trivia = None;
        let free_floating = token.free_floating.unwrap_or_default();
        for (index, item) in free_floating.iter().enumerate() {
            if is_added_doc_comment(item, source)
                && let Some(rewritten) = shorten_text(text(item.value), source, short_names, true)
            {
                let items: &mut Vec<Token<'a>> = trivia.get_or_insert_with(|| free_floating.to_vec());
                items[index] = *with_value(arena, item, &rewritten);
                changed = true;
            }
        }
        if !changed {
            return;
        }
        let mut new_token = match value {
            Some(value) => with_value(arena, token, &value),
            None => token,
        };
        if let Some(trivia) = trivia {
            new_token = with_trivia(arena, new_token, Some(arena.alloc_slice_copy(&trivia)));
        }
        *slot = new_token;
    });
}

/// The text with its fully qualified names written short, none when no name changes; in a docblock, names the source
/// holds stay.
fn shorten_text(
    value: &str,
    source: &[u8],
    short_names: &HashMap<String, String>,
    in_docblock: bool,
) -> Option<String> {
    let mut output = String::new();
    let mut last = 0;
    for (start, end) in qualified_names(value) {
        if in_docblock && source_holds(source, &value[start..end]) {
            continue;
        }
        let Some(short) = short_names.get(&value[start + 1..end]) else {
            continue;
        };
        output.push_str(&value[last..start]);
        output.push_str(short);
        last = end;
    }
    if last == 0 {
        return None;
    }
    output.push_str(&value[last..]);
    Some(output)
}

/// The key imports sort by, like PHP-CS-Fixer's ordered_imports: case-insensitive, `\` ahead of any letter.
fn sort_key(name: &str) -> String {
    name.trim_start_matches('\\').to_ascii_lowercase().replace('\\', " ")
}

/// Where new imports go, relative to the top-level statements.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Anchor {
    Before(usize),
    After(usize),
}

/// Adds `use` lines: sorted in when the class imports are sorted, after the last one otherwise, after the namespace
/// when there is none.
fn insert_imports<'a>(arena: &'a Arena, root: &mut Node<'a>, mut names: Vec<String>) {
    let Node::Root(file) = root else {
        return;
    };
    let Some(statements) = file.stmts.as_mut() else {
        return;
    };
    names.sort_by_key(|name| sort_key(name));

    let mut class_imports = Vec::new();
    let mut first_use = None;
    let mut namespace_index = None;
    for (index, statement) in statements.iter().enumerate() {
        match statement {
            Node::StmtNamespace(_) => namespace_index = Some(index),
            Node::StmtUseList(list) => {
                first_use.get_or_insert(index);
                if list.r#type.is_none()
                    && let Some([Node::StmtUse(item)]) = list.uses.as_deref()
                    && let Some(name) = &item.r#use
                {
                    class_imports.push((index, sort_key(&name_text(name))));
                }
            }
            Node::StmtGroupUseList(_) => {
                first_use.get_or_insert(index);
            }
            _ => {}
        }
    }
    let sorted = class_imports.windows(2).all(|pair| pair[0].1 <= pair[1].1);

    let mut anchors: BTreeMap<Anchor, Vec<String>> = BTreeMap::new();
    for name in names {
        let anchor = match (class_imports.last(), first_use, namespace_index) {
            (Some(&(last, _)), _, _) if !sorted => Anchor::After(last),
            (Some(&(last, _)), _, _) => {
                let key = sort_key(&name);
                class_imports
                    .iter()
                    .find(|(_, existing)| *existing > key)
                    .map_or(Anchor::After(last), |(index, _)| Anchor::Before(*index))
            }
            (None, Some(first), _) => Anchor::Before(first),
            (None, None, Some(namespace)) => Anchor::After(namespace),
            (None, None, None) => return,
        };
        anchors.entry(anchor).or_default().push(name);
    }

    for (anchor, names) in anchors {
        let lines: Vec<String> = names.iter().map(|name| format!("use {name};")).collect();
        let lines = lines.join("\n");
        match anchor {
            Anchor::Before(index) => match &mut statements[index] {
                Node::StmtUseList(list) => {
                    if let Some(token) = list.use_tkn {
                        list.use_tkn = Some(with_value(arena, token, &format!("{lines}\n{}", text(token.value))));
                    }
                }
                Node::StmtGroupUseList(list) => {
                    if let Some(token) = list.use_tkn {
                        list.use_tkn = Some(with_value(arena, token, &format!("{lines}\n{}", text(token.value))));
                    }
                }
                _ => {}
            },
            Anchor::After(index) => match &mut statements[index] {
                Node::StmtUseList(list) => {
                    if let Some(token) = list.semi_colon_tkn {
                        list.semi_colon_tkn = Some(with_value(arena, token, &format!(";\n{lines}")));
                    }
                }
                Node::StmtNamespace(namespace) => {
                    if let Some(token) = namespace.semi_colon_tkn {
                        namespace.semi_colon_tkn = Some(with_value(arena, token, &format!(";\n\n{lines}")));
                    }
                }
                _ => {}
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;
    use php_parser::{Config, parse};

    use super::*;
    use crate::rule::internal::doctrineannotation::parse_attribute;
    use crate::rule::internal::nodeutil::fully_qualified_name;
    use crate::rule::internal::phpunit::append_attributes;
    use crate::rule::internal::{docblock, methodreturn, tokens};
    use crate::testing::print;

    /// Adds `#[\PHPUnit\Framework\Attributes\DataProvider('items')]` to every class method, imports and prints.
    fn add_attribute(source: &str, decision: &ImportNames) -> (String, FileImports) {
        let arena = Arena::new();
        let config = Config {
            version: Some(Version::new(8, 4)),
        };
        let result = parse(&arena, source.as_bytes(), config).expect("supported version");
        let mut root = result.root.expect("root node");
        inspect_mut(&mut root, &mut |node| {
            if matches!(node, Node::StmtClassMethod(_))
                && let Some(group) = parse_attribute(&arena, "\\PHPUnit\\Framework\\Attributes\\DataProvider('items')")
            {
                append_attributes(&arena, node, vec![group]);
            }
            true
        });
        let imports = import_added_names(&arena, &mut root, source.as_bytes(), decision);
        (print(&root), imports)
    }

    fn always() -> ImportNames {
        ImportNames::Always("test".to_string())
    }

    const TEST_CLASS: &str =
        "\nfinal class SomeTest extends TestCase\n{\n    public function test()\n    {\n    }\n}\n";

    #[test]
    fn imports_into_sorted_imports() {
        let source = format!(
            "<?php\n\nnamespace App;\n\nuse PHPUnit\\Framework\\TestCase;\nuse Symfony\\Request;\n{TEST_CLASS}"
        );
        let (output, imports) = add_attribute(&source, &always());
        assert_eq!(
            output,
            format!(
                "<?php\n\nnamespace App;\n\nuse PHPUnit\\Framework\\Attributes\\DataProvider;\nuse PHPUnit\\Framework\\TestCase;\nuse Symfony\\Request;\n{}",
                TEST_CLASS.replace(
                    "    public function",
                    "    #[DataProvider('items')]\n    public function"
                )
            )
        );
        assert_eq!(imports.namespaces, vec!["PHPUnit\\Framework\\Attributes".to_string()]);
    }

    fn partially(namespaces: &[&str]) -> ImportNames {
        ImportNames::Partially {
            reason: "test".to_string(),
            namespaces: namespaces.iter().map(|namespace| namespace.to_string()).collect(),
        }
    }

    #[test]
    fn imports_the_most_specific_configured_namespace() {
        let source = format!("<?php\n\nnamespace App;\n{TEST_CLASS}");
        let (output, _) = add_attribute(
            &source,
            &partially(&["PHPUnit", "PHPUnit\\Framework", "PHPUnit\\Frame"]),
        );
        assert!(output.starts_with("<?php\n\nnamespace App;\n\nuse PHPUnit\\Framework;\n\nfinal class"));
        assert!(output.contains("    #[Framework\\Attributes\\DataProvider('items')]\n"));
    }

    #[test]
    fn reuses_the_imported_namespace_and_its_alias() {
        for (import, name) in [
            ("PHPUnit\\Framework", "Framework"),
            ("PHPUnit\\Framework as PHPUnitFramework", "PHPUnitFramework"),
        ] {
            let source = format!("<?php\n\nnamespace App;\n\nuse {import};\n{TEST_CLASS}");
            let (output, _) = add_attribute(&source, &partially(&["PHPUnit\\Framework"]));
            assert_eq!(output.matches("use ").count(), 1);
            assert!(output.contains(&format!("    #[{name}\\Attributes\\DataProvider('items')]\n")));
        }
    }

    #[test]
    fn keeps_fully_qualified_name_when_the_namespace_name_is_taken() {
        let source = format!("<?php\n\nnamespace App;\n\nuse Other\\Framework;\n{TEST_CLASS}");
        let (output, imports) = add_attribute(&source, &partially(&["PHPUnit\\Framework"]));
        assert!(output.contains("#[\\PHPUnit\\Framework\\Attributes\\DataProvider('items')]"));
        assert_eq!(output.matches("use ").count(), 1);
        assert_eq!(imports.skipped.len(), 1);
    }

    #[test]
    fn keeps_fully_qualified_name_when_a_docblock_takes_the_short_name() {
        let class = TEST_CLASS.replace(
            "    public",
            "    /**\n     * @return DataProvider|null\n     */\n    public",
        );
        let source = format!("<?php\n\nnamespace App;\n{class}");
        let (output, imports) = add_attribute(&source, &always());
        assert!(output.contains("#[\\PHPUnit\\Framework\\Attributes\\DataProvider('items')]"));
        assert!(!output.contains("use "));
        assert_eq!(imports.skipped.len(), 1);
    }

    #[test]
    fn imports_the_class_outside_the_configured_namespaces() {
        let source = format!("<?php\n\nnamespace App;\n{TEST_CLASS}");
        let (output, _) = add_attribute(&source, &partially(&["PhpParser\\Node"]));
        assert!(output.contains("use PHPUnit\\Framework\\Attributes\\DataProvider;\n"));
        assert!(output.contains("    #[DataProvider('items')]\n"));
    }

    #[test]
    fn appends_to_unsorted_imports() {
        let source =
            format!("<?php\n\nnamespace App;\n\nuse Zed\\Last;\nuse PHPUnit\\Framework\\TestCase;\n{TEST_CLASS}");
        let (output, _) = add_attribute(&source, &always());
        assert!(output.contains(
            "use PHPUnit\\Framework\\TestCase;\nuse PHPUnit\\Framework\\Attributes\\DataProvider;\n\nfinal class"
        ));
    }

    #[test]
    fn imports_after_namespace() {
        let source = format!("<?php\n\nnamespace App;\n{TEST_CLASS}");
        let (output, _) = add_attribute(&source, &always());
        assert!(output.starts_with(
            "<?php\n\nnamespace App;\n\nuse PHPUnit\\Framework\\Attributes\\DataProvider;\n\nfinal class"
        ));
        assert!(output.contains("    #[DataProvider('items')]\n    public function test()"));
    }

    #[test]
    fn reuses_existing_import_and_alias() {
        let source = format!(
            "<?php\n\nnamespace App;\n\nuse PHPUnit\\Framework\\Attributes\\DataProvider as Provider;\n{TEST_CLASS}"
        );
        let (output, _) = add_attribute(&source, &always());
        assert_eq!(output.matches("use PHPUnit").count(), 1);
        assert!(output.contains("    #[Provider('items')]\n"));
    }

    #[test]
    fn keeps_fully_qualified_name_on_conflict() {
        let source = format!("<?php\n\nnamespace App;\n\nuse Other\\DataProvider;\n{TEST_CLASS}");
        let (output, imports) = add_attribute(&source, &always());
        assert!(output.contains("#[\\PHPUnit\\Framework\\Attributes\\DataProvider('items')]"));
        assert_eq!(output.matches("use ").count(), 1);
        assert_eq!(imports.skipped.len(), 1);
    }

    #[test]
    fn keeps_fully_qualified_name_without_namespace() {
        let (output, imports) = add_attribute(&format!("<?php\n{TEST_CLASS}"), &always());
        assert!(output.contains("#[\\PHPUnit\\Framework\\Attributes\\DataProvider('items')]"));
        assert_eq!(imports.skipped, vec!["no namespace and no imports".to_string()]);
    }

    #[test]
    fn imports_into_global_file_with_imports() {
        let source = format!("<?php\n\nuse PHPUnit\\Framework\\TestCase;\n{TEST_CLASS}");
        let (output, imports) = add_attribute(&source, &always());
        assert!(output.starts_with(
            "<?php\n\nuse PHPUnit\\Framework\\Attributes\\DataProvider;\nuse PHPUnit\\Framework\\TestCase;\n"
        ));
        assert!(imports.skipped.is_empty());
    }

    #[test]
    fn keeps_fully_qualified_name_when_not_wanted() {
        let source = format!("<?php\n\nnamespace App;\n{TEST_CLASS}");
        let (output, _) = add_attribute(&source, &ImportNames::Never("test".to_string()));
        assert!(output.contains("#[\\PHPUnit\\Framework\\Attributes\\DataProvider('items')]"));
        assert!(!output.contains("use "));
    }

    /// Gives every closure the return type and every class method a new `@return` docblock with the doc type,
    /// imports and prints.
    fn add_types(source: &str, type_name: &str, doc_type: Option<&str>, decision: &ImportNames) -> String {
        let arena = Arena::new();
        let config = Config {
            version: Some(Version::new(8, 4)),
        };
        let result = parse(&arena, source.as_bytes(), config).expect("supported version");
        let mut root = result.root.expect("root node");
        inspect_mut(&mut root, &mut |node| {
            match node {
                Node::ExprClosure(closure) => {
                    closure.return_type = Some(methodreturn::type_identifier(&arena, type_name));
                }
                Node::StmtClassMethod(method) => {
                    if let Some(doc_type) = doc_type
                        && let Some(slot) = docblock::leading_token_mut(method)
                    {
                        let comment = format!("/** @return {doc_type} */");
                        let mut trivia = slot.free_floating.unwrap_or_default().to_vec();
                        let at = trivia.len().saturating_sub(1);
                        trivia.insert(at, *tokens::token(&arena, TokenId::T_DOC_COMMENT, &comment));
                        *slot = with_trivia(&arena, slot, Some(arena.alloc_slice_copy(&trivia)));
                    }
                }
                _ => {}
            }
            true
        });
        import_added_names(&arena, &mut root, source.as_bytes(), decision);
        print(&root)
    }

    fn never() -> ImportNames {
        ImportNames::Never("test".to_string())
    }

    const CLOSURE_CLASS: &str = "\nfinal class C\n{\n    public function run()\n    {\n        return function () {\n            return 1;\n        };\n    }\n}\n";

    #[test]
    fn keeps_function_names_fully_qualified() {
        let source = "<?php\n\nnamespace App;\n\nrender();\n";
        let arena = Arena::new();
        let config = Config {
            version: Some(Version::new(8, 4)),
        };
        let result = parse(&arena, source.as_bytes(), config).expect("supported version");
        let mut root = result.root.expect("root node");
        inspect_mut(&mut root, &mut |node| {
            if let Node::ExprFunctionCall(call) = node {
                call.function = Some(fully_qualified_name(&arena, "Other\\render", None));
            }
            true
        });
        import_added_names(&arena, &mut root, source.as_bytes(), &always());
        let output = print(&root);
        assert!(output.contains("\\Other\\render();"));
        assert!(!output.contains("use "));
    }

    #[test]
    fn shortens_already_imported_type_without_import_preference() {
        let source = format!("<?php\n\nnamespace App;\n\nuse App\\Models\\Photo;\n{CLOSURE_CLASS}");
        let output = add_types(&source, "?\\App\\Models\\Photo", None, &never());
        assert!(output.contains("function (): ?Photo {"));
        assert_eq!(output.matches("use ").count(), 1);
    }

    #[test]
    fn sorts_an_added_type_into_the_imports_of_the_file() {
        let source = format!("<?php\n\nnamespace App;\n\nuse App\\First;\nuse Zoo\\Last;\n{CLOSURE_CLASS}");
        let decision = ImportNames::AsFile("test".to_string());
        let output = add_types(&source, "?\\App\\Models\\Photo", None, &decision);
        assert!(output.contains("function (): ?Photo {"));
        assert!(output.contains("use App\\First;\nuse App\\Models\\Photo;\nuse Zoo\\Last;\n"));
    }

    #[test]
    fn finds_class_imports() {
        let imports = |source: &str| {
            let arena = Arena::new();
            let config = Config {
                version: Some(Version::new(8, 5)),
            };
            let result = parse(&arena, source.as_bytes(), config).expect("parses");
            imports_classes(&result.root.expect("root"))
        };
        assert!(imports("<?php\nnamespace App;\nuse Zoo\\Last;\n"));
        assert!(imports("<?php\nnamespace App;\nuse Zoo\\{First, Last};\n"));
        assert!(!imports("<?php\nnamespace App;\nuse function Zoo\\last;\n"));
        assert!(!imports("<?php\nnamespace App;\nclass First { use Last; }\n"));
    }

    #[test]
    fn shortens_type_to_its_alias() {
        let source = format!("<?php\n\nnamespace App;\n\nuse App\\Models\\Photo as Picture;\n{CLOSURE_CLASS}");
        let output = add_types(&source, "\\App\\Models\\Photo|\\Closure", None, &never());
        assert!(output.contains("function (): Picture|\\Closure {"));
    }

    #[test]
    fn shortens_type_of_the_same_namespace() {
        let source = format!("<?php\n\nnamespace App\\Models;\n{CLOSURE_CLASS}");
        let output = add_types(&source, "\\App\\Models\\Photo", None, &never());
        assert!(output.contains("function (): Photo {"));
        assert!(!output.contains("use "));
    }

    #[test]
    fn writes_type_relative_to_the_namespace_as_the_source_does() {
        let source = "<?php\n\nnamespace App;\n\nfinal class C\n{\n    public function run()\n    {\n        return function () {\n            return new Laravel\\Repo();\n        };\n    }\n}\n";
        let output = add_types(source, "\\App\\Laravel\\Repo", None, &always());
        assert!(output.contains("function (): Laravel\\Repo {"));
        assert!(!output.contains("use "));
    }

    #[test]
    fn imports_type_when_the_relative_first_part_is_imported() {
        let source = "<?php\n\nnamespace App;\n\nuse Other\\Laravel;\n\nfinal class C\n{\n    public function run()\n    {\n        return function () {\n            return new Laravel\\Repo();\n        };\n    }\n}\n";
        let output = add_types(source, "\\App\\Laravel\\Repo", None, &always());
        assert!(!output.contains("function (): Laravel\\Repo {"));
    }

    #[test]
    fn keeps_same_namespace_type_fully_qualified_on_clash() {
        let source = format!("<?php\n\nnamespace App\\Models;\n\nuse Other\\Photo;\n{CLOSURE_CLASS}");
        let output = add_types(&source, "\\App\\Models\\Photo", None, &always());
        assert!(output.contains("function (): \\App\\Models\\Photo {"));
        assert_eq!(output.matches("use ").count(), 1);
    }

    #[test]
    fn keeps_type_fully_qualified_when_not_wanted() {
        let source = format!("<?php\n\nnamespace App;\n{CLOSURE_CLASS}");
        let output = add_types(&source, "\\App\\Models\\Photo", None, &never());
        assert!(output.contains("function (): \\App\\Models\\Photo {"));
    }

    #[test]
    fn imports_type_when_wanted() {
        let source = format!("<?php\n\nnamespace App;\n{CLOSURE_CLASS}");
        let output = add_types(&source, "\\App\\Models\\Photo", None, &always());
        assert!(output.starts_with("<?php\n\nnamespace App;\n\nuse App\\Models\\Photo;\n"));
        assert!(output.contains("function (): Photo {"));
    }

    #[test]
    fn shortens_names_in_new_docblock() {
        let source = format!("<?php\n\nnamespace App;\n\nuse App\\Models\\Photo;\n{CLOSURE_CLASS}");
        let output = add_types(&source, "array", Some("list<\\App\\Models\\Photo>"), &never());
        assert!(output.contains("/** @return list<Photo> */\n    public function run()"));
    }

    #[test]
    fn imports_only_the_first_of_two_classes_with_one_short_name() {
        let output = add_types(
            "<?php\n\nnamespace App;\n\n$run = function () {\n};\n",
            "\\Lib\\Item|\\Lib\\Deep\\Item",
            None,
            &always(),
        );
        assert!(output.contains("use Lib\\Item;"), "{output}");
        assert!(!output.contains("use Lib\\Deep\\Item;"), "{output}");
        assert!(output.contains("Item|\\Lib\\Deep\\Item"), "{output}");
    }

    #[test]
    fn imports_no_class_named_as_an_added_one_of_the_same_namespace() {
        let output = add_types(
            "<?php\n\nnamespace App;\n\n$run = function () {\n};\n",
            "\\App\\Item|\\Lib\\Item",
            None,
            &always(),
        );
        assert!(!output.contains("use "), "{output}");
        assert!(output.contains("Item|\\Lib\\Item"), "{output}");
    }

    #[test]
    fn keeps_docblock_names_the_source_holds() {
        let source = format!(
            "<?php\n\nnamespace App;\n\nuse App\\Models\\Photo;\n\n/** @see \\App\\Models\\Photo */{CLOSURE_CLASS}"
        );
        let output = add_types(
            &source,
            "\\App\\Models\\Photo",
            Some("list<\\App\\Models\\Photo>"),
            &never(),
        );
        assert!(output.contains("/** @return list<\\App\\Models\\Photo> */"));
        assert!(output.contains("function (): Photo {"));
    }

    #[test]
    fn shortens_already_imported_name_without_import_preference() {
        let source =
            format!("<?php\n\nnamespace App;\n\nuse PHPUnit\\Framework\\Attributes\\DataProvider;\n{TEST_CLASS}");
        let (output, _) = add_attribute(&source, &never());
        assert!(output.contains("    #[DataProvider('items')]\n"));
    }

    fn convention(sources: &[&str]) -> Convention {
        let mut convention = Convention::default();
        for source in sources {
            crate::testing::with_root(source, |_, root| convention.collect(root));
        }
        convention
    }

    #[test]
    fn follows_project_convention() {
        let importing = "<?php\nnamespace A;\nuse PHPUnit\\Framework\\Attributes\\Test;\n";
        let qualifying = "<?php\nnamespace A;\n#[\\PHPUnit\\Framework\\Attributes\\Test]\nfunction a() {}\n";
        assert!(convention(&[importing]).prefers_import("PHPUnit\\Framework\\Attributes"));
        assert!(convention(&[importing, importing, qualifying]).prefers_import("PHPUnit\\Framework\\Attributes"));
        assert!(!convention(&[importing, qualifying]).prefers_import("PHPUnit\\Framework\\Attributes"));
        assert!(!convention(&[qualifying]).prefers_import("PHPUnit\\Framework\\Attributes"));
        assert!(!convention(&[importing]).prefers_import("Other"));
    }

    #[test]
    fn unused_namespace_follows_its_parent() {
        let importing = "<?php\nnamespace A;\nuse App\\Mail\\Client;\n";
        let qualifying = "<?php\nnamespace A;\nnew \\App\\Mail\\Client();\n";
        assert!(convention(&[importing]).prefers_import("App\\Mail\\Transport"));
        assert!(!convention(&[qualifying]).prefers_import("App\\Mail\\Transport"));
        assert!(!convention(&[importing]).prefers_import("Other\\Transport"));

        let decision = ImportNames::Convention(convention(&[importing]));
        assert_eq!(
            decision.describe(&["App\\Mail\\Transport".to_string(), "App\\Mail".to_string()]),
            [
                "import names: yes - project convention for App\\Mail\\Transport, as its parent App\\Mail \
                 (1 files import it, 0 write it fully qualified)",
                "import names: yes - project convention for App\\Mail (1 files import it, 0 write it fully qualified)",
            ]
        );
    }

    #[test]
    fn merge_adds_the_counts() {
        let importing = "<?php\nnamespace A;\nuse PHPUnit\\Framework\\Attributes\\Test;\n";
        let qualifying = "<?php\nnamespace A;\n#[\\PHPUnit\\Framework\\Attributes\\Test]\nfunction a() {}\n";
        let mut merged = convention(&[importing, importing]);
        merged.merge(convention(&[qualifying]));
        assert!(merged.prefers_import("PHPUnit\\Framework\\Attributes"));
        merged.merge(convention(&[qualifying]));
        assert!(!merged.prefers_import("PHPUnit\\Framework\\Attributes"));
    }

    #[test]
    fn detects_coding_standard_import() {
        let directory = std::env::temp_dir().join(format!("rustor-import-names-{}", std::process::id()));
        fs::create_dir_all(&directory).expect("temp dir");
        assert_eq!(coding_standard_import(&directory), None);

        let config = "<?php return (new Config())->setRules([\n    'fully_qualified_strict_types' => [\n        'import_symbols' => true,\n    ],\n]);";
        fs::write(directory.join(".php-cs-fixer.dist.php"), config).expect("write");
        assert!(coding_standard_import(&directory).is_some());

        fs::write(
            directory.join(".php-cs-fixer.dist.php"),
            config.replace("true", "false"),
        )
        .expect("write");
        assert_eq!(coding_standard_import(&directory), None);

        fs::write(
            directory.join("phpcs.xml"),
            "<rule ref=\"SlevomatCodingStandard.Namespaces.ReferenceUsedNamesOnly\"/>",
        )
        .expect("write");
        assert!(coding_standard_import(&directory).is_some());
        fs::remove_dir_all(&directory).expect("cleanup");
    }
}
