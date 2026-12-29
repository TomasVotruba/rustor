//! Reads the classes a project does not declare from the files Composer autoloads, one file at a time, when a
//! lookup first asks for one. The files are only read, never changed.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use elsa::sync::FrozenMap;
use php_parser::ast::{Arena, Node};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolve_names;
use php_parser::{Config, parse};

use super::{Class, Collector, Method};

/// The directories Composer installs to: its default one, and the one Nextcloud commits.
const VENDOR_DIRS: &[&str] = &["vendor", "3rdparty"];

/// The first directory under root that holds Composer's autoload maps.
pub fn vendor_dir(root: &Path) -> Option<PathBuf> {
    VENDOR_DIRS
        .iter()
        .map(|directory| root.join(directory))
        .find(|directory| directory.join("composer/autoload_psr4.php").is_file())
}

/// Composer's class map and PSR-4 prefixes.
#[derive(Debug)]
pub struct Autoload {
    /// Lowercased class name -> file
    classmap: HashMap<String, PathBuf>,
    /// Lowercased namespace prefix -> directories, longest prefix first
    psr4: Vec<(String, Vec<PathBuf>)>,
}

impl Autoload {
    /// The autoload maps of the vendor directory under root, none when Composer did not write them.
    pub fn read(root: &Path) -> Option<Autoload> {
        let vendor_dir = vendor_dir(root)?;
        let composer = vendor_dir.join("composer");
        // a class name may hold bytes that are no UTF-8, as Symfony's `\xA9` value wrapper
        let read = |file: &str| Some(String::from_utf8_lossy(&fs::read(composer.join(file)).ok()?).into_owned());
        let classmap_source = read("autoload_classmap.php")?;
        let psr4_source = read("autoload_psr4.php")?;
        // a composer.json inside the vendor directory, with `"vendor-dir": "."`
        let root = match psr4_source.contains("$baseDir = $vendorDir;") {
            true => &vendor_dir,
            false => root,
        };
        let classmap = entries(&classmap_source, root, &vendor_dir)
            .into_iter()
            .filter_map(|(class, mut files)| Some((class.to_lowercase(), files.pop()?)))
            .collect();
        let mut psr4: Vec<(String, Vec<PathBuf>)> = entries(&psr4_source, root, &vendor_dir)
            .into_iter()
            .map(|(prefix, directories)| (prefix.to_lowercase(), directories))
            .collect();
        psr4.sort_by(|(left, _), (right, _)| right.len().cmp(&left.len()).then_with(|| left.cmp(right)));
        Some(Autoload { classmap, psr4 })
    }

    /// The file that autoloads the class: from the class map, else under the longest matching PSR-4 prefix.
    pub fn file(&self, key: &str) -> Option<PathBuf> {
        if let Some(file) = self.classmap.get(key) {
            return Some(file.clone());
        }
        for (prefix, directories) in &self.psr4 {
            let Some(relative) = key.strip_prefix(prefix.as_str()) else {
                continue;
            };
            let segments: Vec<&str> = relative.split('\\').collect();
            if let Some(file) = directories.iter().find_map(|directory| find_file(directory, &segments)) {
                return Some(file);
            }
        }
        None
    }
}

/// The methods of a trait by lowercased name, and the traits it uses.
pub(super) type VendorTrait = (HashMap<String, Method>, Vec<String>);

/// The autoload maps, with the classes read so far.
#[derive(Debug)]
pub(super) struct Vendor {
    autoload: Autoload,
    /// Lowercased class name -> its declaration, none when no autoloaded file declares it
    classes: FrozenMap<String, Box<Option<Class>>>,
    /// Lowercased trait name -> its methods and the traits it uses, none when no autoloaded file declares it
    trait_methods: FrozenMap<String, Box<Option<VendorTrait>>>,
}

impl Vendor {
    /// The autoload maps of root/vendor/composer, none when Composer did not write them.
    pub(super) fn read(root: &Path) -> Option<Vendor> {
        Some(Vendor {
            autoload: Autoload::read(root)?,
            classes: FrozenMap::new(),
            trait_methods: FrozenMap::new(),
        })
    }

    /// The class by lowercased name, reading the file that autoloads it on the first lookup.
    pub(super) fn class(&self, key: &str) -> Option<&Class> {
        if let Some(known) = self.classes.get(key) {
            return known.as_ref();
        }
        if let Some(collector) = self.autoload.file(key).and_then(|file| collect(&file)) {
            for (name, declared) in collector.classes {
                if !declared.ambiguous {
                    self.classes.insert(name, Box::new(Some(declared)));
                }
            }
        }
        self.classes.insert(key.to_string(), Box::new(None)).as_ref()
    }

    /// The methods of the trait by lowercased name, reading the file that autoloads it on the first lookup.
    pub(super) fn trait_methods(&self, key: &str) -> Option<&HashMap<String, Method>> {
        self.trait_declaration(key).map(|(methods, _)| methods)
    }

    /// The methods of the trait by lowercased name, with the traits it uses, lowercased.
    pub(super) fn trait_declaration(&self, key: &str) -> Option<&VendorTrait> {
        if let Some(known) = self.trait_methods.get(key) {
            return known.as_ref();
        }
        let declaration = self
            .autoload
            .file(key)
            .and_then(|file| collect(&file))
            .and_then(|mut collector| {
                let methods = collector.trait_methods.remove(key)??;
                let (_, used) = collector.trait_constants.remove(key)??;
                Some((methods, used))
            });
        self.trait_methods
            .insert(key.to_string(), Box::new(declaration))
            .as_ref()
    }
}

/// The classes, interfaces and functions the file declares, none when it does not parse.
fn collect(file: &Path) -> Option<Collector> {
    let mut collector = Collector::new();
    with_file(file, |root| collector.collect(root))?;
    Some(collector)
}

/// Hands the parsed file, names resolved, to visit; none when it does not parse.
pub fn with_file(file: &Path, visit: impl FnOnce(&Node<'_>)) -> Option<()> {
    with_source(&fs::read(file).ok()?, visit)
}

/// The vendor classes known when the project does not install them, read on the first lookup.
pub(super) fn stub_class(key: &str) -> Option<&'static Class> {
    static STUBS: OnceLock<HashMap<String, Class>> = OnceLock::new();
    STUBS
        .get_or_init(|| {
            let mut collector = Collector::new();
            with_source(include_bytes!("stubs.php"), |root| collector.collect(root));
            collector.classes
        })
        .get(key)
}

fn with_source(source: &[u8], visit: impl FnOnce(&Node<'_>)) -> Option<()> {
    let arena = Arena::new();
    let config = Config {
        version: Some(Version::new(8, 4)),
    };
    let result = parse(&arena, source, config).ok()?;
    if !result.errors.is_empty() {
        return None;
    }
    let mut root = result.root?;
    resolve_names(&arena, &mut root);
    visit(&root);
    Some(())
}

/// The file `segments.php` under directory, each segment matched ignoring case, as class names are lowercased.
fn find_file(directory: &Path, segments: &[&str]) -> Option<PathBuf> {
    let (last, parents) = segments.split_last()?;
    let mut path = directory.to_path_buf();
    for segment in parents {
        path = find_entry(&path, segment)?;
    }
    find_entry(&path, &format!("{last}.php")).filter(|file| file.is_file())
}

fn find_entry(directory: &Path, lowercased: &str) -> Option<PathBuf> {
    fs::read_dir(directory).ok()?.flatten().find_map(|entry| {
        let name = entry.file_name();
        (name.to_string_lossy().to_lowercase() == lowercased).then(|| entry.path())
    })
}

/// The `'key' => path` or `'key' => array(path, ...)` lines of a file Composer generates, each path a single
/// quoted string after `$vendorDir . ` or `$baseDir . `, or alone.
fn entries(source: &str, root: &Path, vendor_dir: &Path) -> Vec<(String, Vec<PathBuf>)> {
    source
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            let (key, rest) = single_quoted(line)?;
            let rest = rest.trim_start().strip_prefix("=>")?.trim_start();
            let mut rest = rest.strip_prefix("array(").unwrap_or(rest);
            let mut paths = Vec::new();
            loop {
                rest = rest.trim_start_matches([' ', ',']);
                let base = if let Some(after) = rest.strip_prefix("$vendorDir") {
                    rest = after.trim_start().strip_prefix('.')?.trim_start();
                    Some(vendor_dir)
                } else if let Some(after) = rest.strip_prefix("$baseDir") {
                    rest = after.trim_start().strip_prefix('.')?.trim_start();
                    Some(root)
                } else {
                    None
                };
                let Some((path, after)) = single_quoted(rest) else {
                    break;
                };
                rest = after;
                paths.push(match base {
                    Some(base) => base.join(path.trim_start_matches('/')),
                    None => PathBuf::from(path),
                });
            }
            (!paths.is_empty()).then_some((key, paths))
        })
        .collect()
}

/// The value of the single quoted string text starts with, and the text after it.
fn single_quoted(text: &str) -> Option<(String, &str)> {
    let mut characters = text.strip_prefix('\'')?.char_indices();
    let mut value = String::new();
    while let Some((index, character)) = characters.next() {
        match character {
            '\\' => match characters.next() {
                Some((_, escaped @ ('\\' | '\''))) => value.push(escaped),
                Some((_, other)) => {
                    value.push('\\');
                    value.push(other);
                }
                None => return None,
            },
            '\'' => return Some((value, &text[index + 2..])),
            _ => value.push(character),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::with_root;

    /// A project dir under the temp dir with the files given, removed again on drop.
    struct Project(PathBuf);

    impl Project {
        fn new(name: &str, files: &[(&str, &str)]) -> Self {
            let root = std::env::temp_dir().join(format!("rustor-vendor-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            for (path, content) in files {
                let file = root.join(path);
                fs::create_dir_all(file.parent().expect("parent")).expect("create dir");
                fs::write(file, content).expect("write");
            }
            Project(root)
        }
    }

    impl Drop for Project {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const CLASSMAP: &str = "<?php\n\n// autoload_classmap.php @generated by Composer\n\n$vendorDir = dirname(__DIR__);\n$baseDir = dirname($vendorDir);\n\nreturn array(\n    'Composer\\\\InstalledVersions' => $vendorDir . '/composer/InstalledVersions.php',\n    'Yii' => $vendorDir . '/yiisoft/yii2/Yii.php',\n);\n";

    const PSR4: &str = "<?php\n\n// autoload_psr4.php @generated by Composer\n\n$vendorDir = dirname(__DIR__);\n$baseDir = dirname($vendorDir);\n\nreturn array(\n    'yii\\\\' => array($vendorDir . '/yiisoft/yii2'),\n    'yii\\\\helpers\\\\' => array($vendorDir . '/missing', $vendorDir . '/yiisoft/helpers'),\n    'app\\\\' => array($baseDir . '/src'),\n);\n";

    #[test]
    fn reads_the_autoload_maps() {
        let root = Path::new("/project");
        let vendor_dir = root.join("vendor");
        assert_eq!(
            entries(CLASSMAP, root, &vendor_dir),
            vec![
                (
                    "Composer\\InstalledVersions".to_string(),
                    vec![PathBuf::from("/project/vendor/composer/InstalledVersions.php")]
                ),
                (
                    "Yii".to_string(),
                    vec![PathBuf::from("/project/vendor/yiisoft/yii2/Yii.php")]
                ),
            ]
        );
        assert_eq!(
            entries(PSR4, root, &vendor_dir),
            vec![
                ("yii\\".to_string(), vec![PathBuf::from("/project/vendor/yiisoft/yii2")]),
                (
                    "yii\\helpers\\".to_string(),
                    vec![
                        PathBuf::from("/project/vendor/missing"),
                        PathBuf::from("/project/vendor/yiisoft/helpers")
                    ]
                ),
                ("app\\".to_string(), vec![PathBuf::from("/project/src")]),
            ]
        );
    }

    #[test]
    fn reads_nothing_without_the_autoload_maps() {
        let project = Project::new("missing", &[("vendor/composer/autoload_psr4.php", PSR4)]);
        assert!(Vendor::read(&project.0).is_none());
    }

    #[test]
    fn reads_the_autoload_maps_of_3rdparty() {
        let maps = |map: &str| map.replace("dirname($vendorDir)", "$vendorDir");
        let project = Project::new(
            "3rdparty",
            &[
                ("3rdparty/composer/autoload_classmap.php", &maps(CLASSMAP)),
                ("3rdparty/composer/autoload_psr4.php", &maps(PSR4)),
                ("3rdparty/src/Kernel.php", "<?php namespace app; class Kernel {}"),
            ],
        );
        let autoload = Autoload::read(&project.0).expect("autoload maps");
        assert_eq!(
            autoload.file("yii"),
            Some(project.0.join("3rdparty/yiisoft/yii2/Yii.php"))
        );
        assert_eq!(
            autoload.file("app\\kernel"),
            Some(project.0.join("3rdparty/src/Kernel.php"))
        );
    }

    #[test]
    fn resolves_a_method_declared_in_an_autoloaded_ancestor() {
        let project = Project::new(
            "ancestor",
            &[
                ("vendor/composer/autoload_classmap.php", CLASSMAP),
                ("vendor/composer/autoload_psr4.php", PSR4),
                (
                    "vendor/yiisoft/yii2/Yii.php",
                    "<?php class Yii extends \\yii\\BaseYii {}",
                ),
                (
                    "vendor/yiisoft/yii2/BaseYii.php",
                    "<?php namespace yii; class BaseYii { public static function configure($object, $properties): string {} }",
                ),
                (
                    "vendor/yiisoft/helpers/BaseJson.php",
                    "<?php namespace yii\\helpers; class BaseJson { public static function decode($json) {} }",
                ),
            ],
        );
        let mut collector = Collector::new();
        with_root("<?php class Craft extends Yii {}", |_, root| collector.collect(root));
        assert!(collector.method("Craft", "configure").is_none());

        collector.autoload_vendor(&project.0);
        let method = collector.method("Craft", "configure").expect("configure");
        assert!(method.is_static);
        assert_eq!(method.visibility, "public");
        assert_eq!(method.return_type.text, "string");
        assert!(collector.is_class("yii\\helpers\\BaseJson"));
        assert!(collector.declared_method("YII\\Helpers\\basejson", "decode").is_some());
        assert!(!collector.is_class("yii\\helpers\\Missing"));
        assert!(collector.method("Craft", "missing").is_none());
    }

    #[test]
    fn tells_whether_an_autoloaded_class_declares_or_inherits_a_method() {
        let project = Project::new(
            "declares",
            &[
                ("vendor/composer/autoload_classmap.php", CLASSMAP),
                ("vendor/composer/autoload_psr4.php", PSR4),
                (
                    "vendor/yiisoft/yii2/Yii.php",
                    "<?php class Yii extends \\yii\\BaseYii { public function own() {} }",
                ),
                (
                    "vendor/yiisoft/yii2/BaseYii.php",
                    "<?php namespace yii; class BaseYii extends \\ArrayObject { public function inherited() {} }",
                ),
                (
                    "vendor/yiisoft/yii2/UsesTrait.php",
                    "<?php namespace yii; class UsesTrait { use Configures; public function own() {} }",
                ),
                (
                    "vendor/yiisoft/yii2/Orphan.php",
                    "<?php namespace yii; class Orphan extends \\NotInstalled { public function own() {} }",
                ),
            ],
        );
        let mut collector = Collector::new();
        assert_eq!(collector.declares_or_inherits_method("Yii", "own"), None);

        collector.autoload_vendor(&project.0);
        for method in ["own", "INHERITED", "count"] {
            assert_eq!(
                collector.declares_or_inherits_method("Yii", method),
                Some(true),
                "{method}"
            );
        }
        assert_eq!(collector.declares_or_inherits_method("Yii", "missing"), Some(false));
        for class in ["yii\\Orphan", "yii\\UsesTrait"] {
            assert_eq!(
                collector.declares_or_inherits_method(class, "own"),
                Some(true),
                "{class}"
            );
            assert_eq!(collector.declares_or_inherits_method(class, "missing"), None, "{class}");
        }
    }

    #[test]
    fn finds_a_parent_method_declared_in_an_autoloaded_trait() {
        let project = Project::new(
            "parent-trait",
            &[
                ("vendor/composer/autoload_classmap.php", CLASSMAP),
                ("vendor/composer/autoload_psr4.php", PSR4),
                (
                    "vendor/yiisoft/yii2/Bag.php",
                    "<?php namespace yii; class Bag { use Macroable; }",
                ),
                (
                    "vendor/yiisoft/yii2/Macroable.php",
                    "<?php namespace yii; trait Macroable { public function __call($method, $parameters) {} }",
                ),
            ],
        );
        let mut collector = Collector::new();
        with_root(
            "<?php class ChildBag extends \\yii\\Bag {} class UsesTrait { use \\yii\\Macroable; }",
            |_, root| collector.collect(root),
        );
        collector.autoload_vendor(&project.0);
        assert!(collector.has_parent_method("ChildBag", "__call"));
        assert!(!collector.has_parent_method("ChildBag", "__get"));
        // a concrete method of its own trait is overridden freely
        assert!(!collector.has_parent_method("UsesTrait", "__call"));
    }

    #[test]
    fn finds_a_parent_method_past_traits_that_do_not_declare_it() {
        let project = Project::new(
            "past-trait",
            &[
                ("vendor/composer/autoload_classmap.php", CLASSMAP),
                ("vendor/composer/autoload_psr4.php", PSR4),
                (
                    "vendor/yiisoft/yii2/File.php",
                    "<?php namespace yii; class File { public function content(): string { return ''; } }",
                ),
                (
                    "vendor/yiisoft/yii2/Macroable.php",
                    "<?php namespace yii; trait Macroable { use Nested; public function __call($method, $parameters) {} }",
                ),
                (
                    "vendor/yiisoft/yii2/Nested.php",
                    "<?php namespace yii; trait Nested { public function name(): int { return 1; } }",
                ),
            ],
        );
        let mut collector = Collector::new();
        with_root(
            "<?php trait Own {}
            class Upload extends \\yii\\File { use \\yii\\Macroable; }
            class Child extends Upload { use Own; }
            class Renamed extends \\yii\\File { use \\yii\\Macroable { __call as content; } }",
            |_, root| collector.collect(root),
        );
        collector.autoload_vendor(&project.0);
        let returned = |class: &str, method: &str| {
            collector
                .declared_method(class, method)
                .map(|method| method.return_type.source.clone())
        };
        assert_eq!(returned("Upload", "content").as_deref(), Some("string"));
        assert_eq!(returned("Child", "content").as_deref(), Some("string"));
        // a nested trait declares it, and an alias renames a trait method
        assert_eq!(returned("Upload", "name").as_deref(), Some("int"));
        assert_eq!(returned("Renamed", "content"), None);
    }

    #[test]
    fn reads_a_class_map_holding_a_class_name_that_is_no_utf8() {
        let project = Project::new(
            "no-utf8",
            &[
                ("vendor/composer/autoload_psr4.php", PSR4),
                (
                    "vendor/yiisoft/yii2/Yii.php",
                    "<?php class Yii { public function all(?string $key = null): array {} }",
                ),
            ],
        );
        let mut classmap = CLASSMAP.replace(");\n", "").into_bytes();
        classmap.extend_from_slice(b"    '\xA9' => $vendorDir . '/symfony/cache/Traits/ValueWrapper.php',\n);\n");
        fs::write(project.0.join("vendor/composer/autoload_classmap.php"), classmap).expect("write");
        let mut collector = Collector::new();
        collector.autoload_vendor(&project.0);
        let method = collector.method("Yii", "all").expect("all");
        assert_eq!(method.return_type.text, "array");
    }

    #[test]
    fn knows_the_vendor_stubs_without_a_vendor_directory() {
        let collector = Collector::new();
        assert!(collector.is_subtype_of("PhpParser\\Node\\Stmt\\If_", "PhpParser\\Node"));
        assert!(!collector.is_subtype_of("PhpParser\\Node", "PhpParser\\Node\\Stmt\\If_"));
        let presenter = "Nette\\Application\\UI\\Presenter";
        assert_eq!(collector.ancestor_declares_method(presenter, "letItGo"), Some(false));
        assert_eq!(
            collector.ancestor_declares_method(presenter, "getPresenter"),
            Some(true)
        );
        // written in from the trait SmartObject
        assert_eq!(collector.ancestor_declares_method(presenter, "__isset"), Some(true));
        let create_mock = collector
            .method("PHPUnit\\Framework\\TestCase", "createMock")
            .expect("createMock");
        assert_eq!(
            create_mock.return_type.text,
            "phpunit\\framework\\mockobject\\mockobject"
        );
    }
}
