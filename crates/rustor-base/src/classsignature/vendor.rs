//! Reads the classes a project does not declare from the files Composer autoloads, one file at a time, when a
//! lookup first asks for one. The files are only read, never changed.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use elsa::sync::FrozenMap;
use php_parser::ast::Arena;
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolve_names;
use php_parser::{Config, parse};

use super::{Class, Collector, Method};

/// Composer's class map and PSR-4 prefixes, with the classes read so far.
#[derive(Debug)]
pub(super) struct Vendor {
    /// Lowercased class name -> file
    classmap: HashMap<String, PathBuf>,
    /// Lowercased namespace prefix -> directories, longest prefix first
    psr4: Vec<(String, Vec<PathBuf>)>,
    /// Lowercased class name -> its declaration, none when no autoloaded file declares it
    classes: FrozenMap<String, Box<Option<Class>>>,
    /// Lowercased trait name -> its methods and the traits it uses, none when no autoloaded file declares it
    traits: FrozenMap<String, Box<Option<VendorTrait>>>,
}

/// The methods a trait declares, and the traits it uses, None when a use adapts their methods.
pub(super) type VendorTrait = (HashMap<String, Method>, Option<Vec<String>>);

impl Vendor {
    /// The autoload maps of root/vendor/composer, none when Composer did not write them.
    pub(super) fn read(root: &Path) -> Option<Vendor> {
        let composer = root.join("vendor").join("composer");
        let classmap_source = fs::read_to_string(composer.join("autoload_classmap.php")).ok()?;
        let psr4_source = fs::read_to_string(composer.join("autoload_psr4.php")).ok()?;
        let vendor_dir = root.join("vendor");
        let classmap = entries(&classmap_source, root, &vendor_dir)
            .into_iter()
            .filter_map(|(class, mut files)| Some((class.to_lowercase(), files.pop()?)))
            .collect();
        let mut psr4: Vec<(String, Vec<PathBuf>)> = entries(&psr4_source, root, &vendor_dir)
            .into_iter()
            .map(|(prefix, directories)| (prefix.to_lowercase(), directories))
            .collect();
        psr4.sort_by(|(left, _), (right, _)| right.len().cmp(&left.len()).then_with(|| left.cmp(right)));
        Some(Vendor {
            classmap,
            psr4,
            classes: FrozenMap::new(),
            traits: FrozenMap::new(),
        })
    }

    /// The class by lowercased name, reading the file that autoloads it on the first lookup.
    pub(super) fn class(&self, key: &str) -> Option<&Class> {
        if let Some(known) = self.classes.get(key) {
            return known.as_ref();
        }
        if let Some(collector) = self.file(key).and_then(|file| collect(&file)) {
            for (name, declared) in collector.classes {
                if !declared.ambiguous {
                    self.classes.insert(name, Box::new(Some(declared)));
                }
            }
        }
        self.classes.insert(key.to_string(), Box::new(None)).as_ref()
    }

    /// The trait by lowercased name, reading the file that autoloads it on the first lookup.
    pub(super) fn trait_declaration(&self, key: &str) -> Option<&VendorTrait> {
        if let Some(known) = self.traits.get(key) {
            return known.as_ref();
        }
        if let Some(mut collector) = self.file(key).and_then(|file| collect(&file)) {
            for (name, methods) in collector.trait_methods {
                if let Some(methods) = methods {
                    let uses = collector.trait_uses.remove(&name).flatten();
                    self.traits.insert(name, Box::new(Some((methods, uses))));
                }
            }
        }
        self.traits.insert(key.to_string(), Box::new(None)).as_ref()
    }

    /// The file that autoloads the class: from the class map, else under the longest matching PSR-4 prefix.
    fn file(&self, key: &str) -> Option<PathBuf> {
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

/// The classes, interfaces and functions the file declares, none when it does not parse.
fn collect(file: &Path) -> Option<Collector> {
    let source = fs::read(file).ok()?;
    let arena = Arena::new();
    let config = Config {
        version: Some(Version::new(8, 4)),
    };
    let result = parse(&arena, &source, config).ok()?;
    if !result.errors.is_empty() {
        return None;
    }
    let mut root = result.root?;
    resolve_names(&arena, &mut root);
    let mut collector = Collector::new();
    collector.collect(&root);
    Some(collector)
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
    fn resolves_a_method_an_autoloaded_trait_brings_in() {
        let project = Project::new(
            "trait",
            &[
                ("vendor/composer/autoload_classmap.php", CLASSMAP),
                ("vendor/composer/autoload_psr4.php", PSR4),
                (
                    "vendor/yiisoft/yii2/MessageTrait.php",
                    "<?php namespace yii; trait MessageTrait { public function withHeader(string $name, $value): MessageInterface {} }",
                ),
            ],
        );
        let mut collector = Collector::new();
        with_root(
            "<?php namespace app; class Response { use \\yii\\MessageTrait; }",
            |_, root| collector.collect(root),
        );
        assert!(collector.method_through_traits("app\\Response", "withHeader").is_none());

        collector.autoload_vendor(&project.0);
        let (method, own) = collector
            .method_through_traits("app\\Response", "withHeader")
            .expect("withHeader");
        assert!(own);
        assert_eq!(method.return_type.text, "yii\\messageinterface");
    }
}
