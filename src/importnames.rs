//! Imports the fully qualified class names rules add, when the project prefers imports: the short name goes to the
//! code and a `use` goes to the file's imports.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use php_parser::ast::{Arena, Node};

use crate::rule::internal::nodeutil::{identifier_name, name_text, text};
use crate::rule::internal::nodewalk::{inspect, inspect_mut};
use crate::rule::internal::tokens::with_value;

/// Whether added names are imported.
pub enum ImportNames {
    Always(String),
    Never(String),
    /// Per namespace, by what the project's files do.
    Convention(Convention),
}

impl ImportNames {
    pub fn imports(&self, namespace: &str) -> bool {
        match self {
            ImportNames::Always(_) => true,
            ImportNames::Never(_) => false,
            ImportNames::Convention(convention) => convention.prefers_import(namespace),
        }
    }

    /// The decision for the summary, one line per namespace for the convention.
    pub fn describe(&self, namespaces: &[String]) -> Vec<String> {
        match self {
            ImportNames::Always(reason) => vec![format!("import names: yes - {reason}")],
            ImportNames::Never(reason) => vec![format!("import names: no - {reason}")],
            ImportNames::Convention(convention) => namespaces
                .iter()
                .map(|namespace| {
                    let (imported, qualified) = convention.counts(namespace);
                    let answer = if convention.prefers_import(namespace) {
                        "yes"
                    } else {
                        "no"
                    };
                    format!(
                        "import names: {answer} - project convention for {namespace} \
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

    fn counts(&self, namespace: &str) -> (usize, usize) {
        let key = namespace.to_ascii_lowercase();
        (
            self.imported.get(&key).copied().unwrap_or_default(),
            self.qualified.get(&key).copied().unwrap_or_default(),
        )
    }

    /// Imported somewhere, and written fully qualified in fewer files than imported.
    pub fn prefers_import(&self, namespace: &str) -> bool {
        let (imported, qualified) = self.counts(namespace);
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

/// Shortens the fully qualified class names the rules added - those whose tokens are not in the source - and
/// imports them, when the decision says so and the short name is free.
pub fn import_added_names<'a>(
    arena: &'a Arena,
    root: &mut Node<'a>,
    source: &[u8],
    decision: &ImportNames,
) -> FileImports {
    let mut result = FileImports::default();
    let added = added_names(root, source);
    let mut wanted = Vec::new();
    for name in &added {
        let Some((namespace, _)) = name.rsplit_once('\\') else {
            continue;
        };
        if !result.namespaces.iter().any(|seen| seen == namespace) {
            result.namespaces.push(namespace.to_string());
        }
        if decision.imports(namespace) {
            wanted.push(name.clone());
        }
    }
    if wanted.is_empty() {
        return result;
    }

    let Node::Root(file) = &*root else {
        return result;
    };
    let statements = file.stmts.as_deref().unwrap_or_default();
    let namespaces = statements
        .iter()
        .filter(|statement| matches!(statement, Node::StmtNamespace(_)))
        .count();
    let braced = statements.iter().any(
        |statement| matches!(statement, Node::StmtNamespace(namespace) if namespace.open_curly_bracket_tkn.is_some()),
    );
    let has_imports = statements
        .iter()
        .any(|statement| matches!(statement, Node::StmtUseList(_) | Node::StmtGroupUseList(_)));
    if namespaces > 1 || braced {
        result.skipped.push("several or braced namespaces".to_string());
        return result;
    }
    if namespaces == 0 && !has_imports {
        result.skipped.push("no namespace and no imports".to_string());
        return result;
    }

    let file_scope = FileScope::read(root, source);
    let mut short_names = HashMap::new();
    let mut to_add = Vec::new();
    for name in wanted {
        let lowered = name.to_ascii_lowercase();
        let short = name.rsplit('\\').next().unwrap_or_default().to_string();
        if let Some(alias) = file_scope.alias_of(&lowered) {
            short_names.insert(name, alias);
        } else if file_scope.taken.contains(&short.to_ascii_lowercase()) {
            result
                .skipped
                .push(format!("{short} is already taken, {name} stays fully qualified"));
        } else {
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

/// The fully qualified class names whose tokens a rule allocated, in order, each once.
fn added_names(root: &Node<'_>, source: &[u8]) -> Vec<String> {
    let mut names = Vec::new();
    inspect(root, &mut |node| {
        if let Node::NameFullyQualified(_) = node
            && is_added(node, source)
        {
            let name = name_text(node);
            if name.contains('\\') && !names.contains(&name) {
                names.push(name);
            }
        }
        true
    });
    names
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

/// The names a new import must not clash with.
struct FileScope {
    /// Lowercased imported class name to its alias, as written.
    imports: HashMap<String, String>,
    /// Lowercased short names already in use: aliases, declared classes and unqualified names in the source.
    taken: HashSet<String>,
}

impl FileScope {
    fn read(root: &Node<'_>, source: &[u8]) -> FileScope {
        let mut scope = FileScope {
            imports: HashMap::new(),
            taken: HashSet::new(),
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
                _ => {}
            }
            true
        });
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
}

/// Prints the added names with the given short names: the leading `\` and the namespace parts go, their trivia stays.
fn shorten<'a>(arena: &'a Arena, root: &mut Node<'a>, source: &[u8], short_names: &HashMap<String, String>) {
    inspect_mut(root, &mut |node| {
        if !matches!(node, Node::NameFullyQualified(_)) || !is_added(node, source) {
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
    use crate::rule::internal::phpunit::append_attributes;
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
