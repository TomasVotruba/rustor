//! The skips of the project's rector.php - `withSkip()`, `skip()` and `withSkipPath()` - so rustor leaves the
//! same rules and paths alone as Rector. They are read by [`rectorphp`].

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use rustor_base::rule::internal::fnmatch::fnmatch;

use crate::rectorphp::Value;

/// Rector class to rustor rule ids, `<rule-id> <Rector class FQN>[,<FQN>...]` per line.
const RECTOR_CLASSES: &str = include_str!("../scripts/rector-classes.txt");

/// The skips of a rector.php, Rector classes as written.
#[derive(Debug, Default, PartialEq)]
pub struct Skips {
    /// Rector class, with the paths it is skipped in, or None for everywhere.
    pub rules: Vec<(String, Option<Vec<String>>)>,
    /// Paths and patterns no rule touches.
    pub paths: Vec<String>,
    /// Paths and patterns where names are not imported, from `withSkip(imports: [...])`.
    pub imports: Vec<String>,
    /// Attribute classes AnnotationToAttributeRector does not convert to, from `withSkip(attributes: [...])`.
    pub attributes: Vec<String>,
}

/// The skips resolved to rustor rule names.
#[derive(Debug, Default)]
pub struct RuleSkips {
    everywhere: Vec<&'static str>,
    by_path: Vec<(&'static str, Vec<String>)>,
    paths: Vec<String>,
    imports: Vec<String>,
}

impl RuleSkips {
    /// Whether the rule is skipped in every file.
    pub fn skips_rule(&self, rule_name: &str) -> bool {
        self.everywhere.contains(&rule_name)
    }

    /// Whether no rule may touch the file.
    pub fn skips_file(&self, file: &Path) -> bool {
        let file = normalized_file(file);
        self.paths.iter().any(|pattern| matches_pattern(&file, pattern))
    }

    /// Whether names are not imported in the file.
    pub fn skips_imports(&self, file: &Path) -> bool {
        if self.imports.is_empty() {
            return false;
        }
        let file = normalized_file(file);
        self.imports.iter().any(|pattern| matches_pattern(&file, pattern))
    }

    /// Whether the rule is skipped in the file.
    pub fn skips_rule_in(&self, rule_name: &str, file: &Path) -> bool {
        let mut patterns = self
            .by_path
            .iter()
            .filter(|(name, _)| *name == rule_name)
            .flat_map(|(_, patterns)| patterns)
            .peekable();
        if patterns.peek().is_none() {
            return false;
        }
        let file = normalized_file(file);
        patterns.any(|pattern| matches_pattern(&file, pattern))
    }

    pub fn is_empty(&self) -> bool {
        self.everywhere.is_empty() && self.by_path.is_empty() && self.paths.is_empty()
    }

    /// One line on what is skipped, for the run summary.
    pub fn describe(&self) -> String {
        format!(
            "skips: {} rules everywhere, {} rules in some paths, {} paths - from rector.php",
            self.everywhere.len(),
            self.by_path.len(),
            self.paths.len()
        )
    }
}

impl Skips {
    /// Resolves the Rector classes to the rustor rules of known_rules, dropping classes rustor has no rule for.
    pub fn resolve(&self, known_rules: &[&'static str]) -> RuleSkips {
        let ported = ported_ids();
        let mut resolved = RuleSkips {
            paths: self.paths.clone(),
            imports: self.imports.clone(),
            ..RuleSkips::default()
        };
        for (class_name, paths) in &self.rules {
            // the rule named as the class is skipped too, next to the ported ids
            let short = short_name(class_name);
            let mut wanted = normalized_ids(class_name, &ported);
            wanted.push(class_id(short));
            for rule_name in known_rules
                .iter()
                .copied()
                .filter(|rule| wanted.contains(&normalize(rule)))
            {
                match paths {
                    None => resolved.everywhere.push(rule_name),
                    Some(paths) => resolved.by_path.push((rule_name, paths.clone())),
                }
            }
        }
        resolved
    }

    /// Takes the items of a `withSkip()` array as Rector reads them.
    pub(crate) fn add(&mut self, items: Vec<(Option<Value>, Value)>) {
        for (key, value) in items {
            match (key, value) {
                (None, Value::String(element)) if is_class_name(&element) => self.rules.push((element, None)),
                (None, Value::String(path)) => self.paths.push(path),
                (Some(Value::String(class_name)), paths @ Value::Array(_)) => {
                    self.rules.push((class_name, Some(paths.strings())));
                }
                (Some(Value::String(class_name)), _) => self.rules.push((class_name, None)),
                _ => {}
            }
        }
    }
}

/// Whether a skip element names a rule rather than a path, as `'Rector\...\SomeRector'`.
fn is_class_name(element: &str) -> bool {
    !element.contains('/') && !element.contains('*') && element.ends_with("Rector")
}

/// Short Rector class name to the rustor ids ported from it.
pub(crate) fn ported_ids() -> HashMap<&'static str, Vec<&'static str>> {
    let mut ids: HashMap<&str, Vec<&str>> = HashMap::new();
    for line in RECTOR_CLASSES.lines().filter(|line| !line.starts_with('#')) {
        let mut fields = line.split_whitespace();
        let (Some(rule_id), Some(class_names), None) = (fields.next(), fields.next(), fields.next()) else {
            continue;
        };
        for class_name in class_names.split(',') {
            ids.entry(short_name(class_name)).or_default().push(rule_id);
        }
    }
    ids
}

/// The normalized ids of a Rector class: the ported ones, else its name without "Rector".
pub(crate) fn normalized_ids(class_name: &str, ported: &HashMap<&str, Vec<&str>>) -> Vec<String> {
    let short = short_name(class_name);
    match ported.get(short) {
        Some(ids) => ids.iter().map(|id| normalize(id)).collect(),
        None => vec![class_id(short)],
    }
}

/// The rustor rules of a Rector class.
pub(crate) fn rule_names(
    class_name: &str,
    known_rules: &[&'static str],
    ported: &HashMap<&str, Vec<&str>>,
) -> Vec<&'static str> {
    let wanted = normalized_ids(class_name, ported);
    known_rules
        .iter()
        .copied()
        .filter(|rule| wanted.contains(&normalize(rule)))
        .collect()
}

/// The rustor rules of a Rector rule named as its class, FQN or short, or as the class without "Rector" in dashes,
/// e.g. `add-void-return-type-where-no-return`. Empty when rustor has no port of it.
pub fn rector_rule_names(rector_rule: &str, known_rules: &[&'static str]) -> Vec<&'static str> {
    let wanted = class_id(short_name(rector_rule));
    if let Some(rule) = known_rules.iter().find(|rule| normalize(rule) == wanted) {
        return vec![*rule];
    }
    let ported = ported_ids();
    let Some(class_name) = ported.keys().find(|class_name| class_id(class_name) == wanted) else {
        return Vec::new();
    };
    rule_names(class_name, known_rules, &ported)
}

/// Whether scripts/rector-classes.txt lists the rustor rule as a port of a Rector rule, or a Rector class
/// it lists is named as the rule.
pub fn is_ported_from_rector(rule_name: &str) -> bool {
    let ported = ported_ids();
    ported.values().flatten().any(|rule| *rule == rule_name)
        || ported
            .keys()
            .any(|class_name| class_id(class_name) == normalize(rule_name))
}

pub(crate) fn short_name(class_name: &str) -> &str {
    class_name.rsplit('\\').next().unwrap_or(class_name)
}

/// The normalized id a short Rector class name gives: without "Rector".
fn class_id(short: &str) -> String {
    normalize(short.strip_suffix("Rector").unwrap_or(short))
}

pub(crate) fn normalize(rule: &str) -> String {
    rule.replace('-', "").to_lowercase()
}

/// The absolute path Rector compares, symlinks resolved when the file exists.
fn normalized_file(file: &Path) -> String {
    let absolute = fs::canonicalize(file).unwrap_or_else(|_| {
        std::env::current_dir()
            .map(|dir| dir.join(file))
            .unwrap_or_else(|_| PathBuf::from(file))
    });
    absolute.to_string_lossy().replace('\\', "/")
}

/// Whether the file matches a skipped path or pattern, as Rector's FileInfoMatcher does.
fn matches_pattern(file: &str, pattern: &str) -> bool {
    let pattern = pattern.replace('\\', "/");
    if file == pattern {
        return true;
    }
    let pattern = if pattern.starts_with('*') || pattern.ends_with('*') {
        format!("*{}*", pattern.trim_matches('*'))
    } else if pattern.contains("..") {
        match fs::canonicalize(&pattern) {
            Ok(real) => real.to_string_lossy().into_owned(),
            Err(_) => return false,
        }
    } else {
        pattern
    };
    if pattern.is_empty() {
        return false;
    }
    if file.starts_with(&pattern) || file.ends_with(&pattern) {
        return true;
    }
    if fnmatch(pattern.as_bytes(), file.as_bytes()) || fnmatch(format!("*/{pattern}").as_bytes(), file.as_bytes()) {
        return true;
    }
    let Ok(real) = fs::canonicalize(&pattern) else {
        return false;
    };
    let real = real.to_string_lossy();
    file == real || file.starts_with(&format!("{}/", real.trim_end_matches('/')))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{Skips, matches_pattern};

    fn parse_skips(source: &[u8], root: &Path) -> Option<Skips> {
        Some(crate::rectorphp::parse_source(source, root).skips)
    }

    #[test]
    fn reads_skips() {
        let source = br#"<?php
use Rector\Config\RectorConfig;
use Rector\DeadCode\Rector\ClassMethod\RemoveUnusedPrivateMethodRector;
use Rector\CodeQuality\Rector\Include_\AbsolutizeRequireAndIncludePathRector;
use Rector\Php73\Rector\String_\SensitiveHereNowDocRector;

$skippedPaths = [
    __DIR__ . '/src/Dumper.php',
    __DIR__ . '/tests/Fixtures',
];

$config = RectorConfig::configure()
    ->withSkip([
        'Rector\PHPUnit\CodeQuality\Rector\ClassMethod\BareCreateMockAssignToDirectUseRector',
        AbsolutizeRequireAndIncludePathRector::class,
        RemoveUnusedPrivateMethodRector::class => [
            __DIR__ . '/src/Git.php',
        ],
        SensitiveHereNowDocRector::class => null,
        '*/Generated/*',
    ]);

foreach ($skippedPaths as $skippedPath) {
    $config = $config->withSkipPath($skippedPath);
}

return $config;
"#;
        let skips = parse_skips(source, Path::new("/project")).expect("parses");
        assert_eq!(
            skips,
            Skips {
                rules: vec![
                    (
                        r"Rector\PHPUnit\CodeQuality\Rector\ClassMethod\BareCreateMockAssignToDirectUseRector"
                            .to_string(),
                        None
                    ),
                    (
                        r"Rector\CodeQuality\Rector\Include_\AbsolutizeRequireAndIncludePathRector".to_string(),
                        None
                    ),
                    (
                        r"Rector\DeadCode\Rector\ClassMethod\RemoveUnusedPrivateMethodRector".to_string(),
                        Some(vec!["/project/src/Git.php".to_string()])
                    ),
                    (
                        r"Rector\Php73\Rector\String_\SensitiveHereNowDocRector".to_string(),
                        None
                    ),
                ],
                paths: vec![
                    "*/Generated/*".to_string(),
                    "/project/src/Dumper.php".to_string(),
                    "/project/tests/Fixtures".to_string(),
                ],
                ..Skips::default()
            }
        );
    }

    #[test]
    fn reads_a_skipped_path_given_through_realpath() {
        let source = br"<?php
return \Rector\Config\RectorConfig::configure()
    ->withSkip([realpath(__DIR__ . '/missing/..') . '/Git.php', realpath(__DIR__ . '/.') . '/Dumper.php']);
";
        let root = std::env::temp_dir().canonicalize().expect("temporary directory");
        let skips = parse_skips(source, &root).expect("parses");
        assert_eq!(skips.paths, [format!("{}/Dumper.php", root.display())]);
    }

    /// laravel/framework skips a list of rules in the same paths.
    #[test]
    fn reads_skips_spread_from_array_fill_keys() {
        let skips = parse_skips(
            br"<?php
$testsOnlyRules = [FirstRector::class, SecondRector::class];

return RectorConfig::configure()
    ->withSkip([
        ...array_fill_keys($testsOnlyRules, [__DIR__.'/config', __DIR__.'/src']),
    ]);",
            Path::new("/project"),
        )
        .unwrap();
        let paths = || Some(vec!["/project/config".to_string(), "/project/src".to_string()]);
        assert_eq!(
            skips.rules,
            vec![
                ("FirstRector".to_string(), paths()),
                ("SecondRector".to_string(), paths())
            ]
        );
    }

    #[test]
    fn reads_skips_next_to_named_arguments() {
        let source = br#"<?php
use Rector\Config\RectorConfig;

return RectorConfig::configure()
    ->withSkip([__DIR__ . '/lib/vendor'])
    ->withPreparedSets(typeDeclarations: true)
    ->withRules([]);
"#;
        let skips = parse_skips(source, Path::new("/project")).expect("parses");
        assert_eq!(skips.paths, vec!["/project/lib/vendor".to_string()]);
    }

    #[test]
    fn reads_skipped_imports_and_attributes_of_several_calls() {
        let source = br#"<?php
use Rector\Config\RectorConfig;

return RectorConfig::configure()
    ->withSkip([__DIR__ . '/var'], [__DIR__ . '/src/Legacy'])
    ->withSkip(attributes: ['\Doctrine\ORM\Mapping\Table'], imports: ['*/Generated/*']);
"#;
        let skips = parse_skips(source, Path::new("/project")).expect("parses");
        assert_eq!(skips.paths, vec!["/project/var".to_string()]);
        assert_eq!(
            skips.imports,
            vec!["/project/src/Legacy".to_string(), "*/Generated/*".to_string()]
        );
        assert_eq!(skips.attributes, vec![r"Doctrine\ORM\Mapping\Table".to_string()]);
    }

    #[test]
    fn resolves_skipped_imports() {
        let skips = Skips {
            imports: vec!["/project/src/Legacy".to_string()],
            ..Skips::default()
        };
        let resolved = skips.resolve(&[]);
        assert!(resolved.skips_imports(Path::new("/project/src/Legacy/Old.php")));
        assert!(!resolved.skips_imports(Path::new("/project/src/New.php")));
        assert!(!resolved.skips_file(Path::new("/project/src/Legacy/Old.php")));
    }

    #[test]
    fn reads_closure_config() {
        let source = br#"<?php
use Rector\Config\RectorConfig;

return static function (RectorConfig $rectorConfig): void {
    $rectorConfig->skip([__DIR__ . '/var']);
};
"#;
        let skips = parse_skips(source, Path::new("/project")).expect("parses");
        assert_eq!(skips.paths, vec!["/project/var".to_string()]);
    }

    #[test]
    fn resolves_rules() {
        let skips = Skips {
            rules: vec![
                (
                    r"Rector\DeadCode\Rector\ClassMethod\RemoveUnusedPrivateMethodRector".to_string(),
                    Some(vec!["/project/src/Git.php".to_string()]),
                ),
                (
                    r"Rector\CodeQuality\Rector\Include_\AbsolutizeRequireAndIncludePathRector".to_string(),
                    None,
                ),
                (r"App\Rector\UnknownRector".to_string(), None),
            ],
            ..Skips::default()
        };
        let resolved = skips.resolve(&["remove-unused-private-method", "absolutize-require-and-include-path"]);
        assert!(resolved.skips_rule("absolutize-require-and-include-path"));
        assert!(!resolved.skips_rule("remove-unused-private-method"));
        assert!(resolved.skips_rule_in("remove-unused-private-method", Path::new("/project/src/Git.php")));
        assert!(!resolved.skips_rule_in("remove-unused-private-method", Path::new("/project/src/Other.php")));
    }

    #[test]
    fn resolves_a_rule_named_as_the_class_next_to_its_ported_ids() {
        let skips = Skips {
            rules: vec![(
                r"Rector\TypeDeclaration\Rector\ClassLike\AddVoidReturnTypeWhereNoReturnRector".to_string(),
                Some(vec!["/project/src/Cache.php".to_string()]),
            )],
            ..Skips::default()
        };
        let resolved = skips.resolve(&[
            "add-private-method-void-return-type",
            "add-void-return-type-where-no-return",
        ]);
        assert!(resolved.skips_rule_in(
            "add-private-method-void-return-type",
            Path::new("/project/src/Cache.php")
        ));
        assert!(resolved.skips_rule_in(
            "add-void-return-type-where-no-return",
            Path::new("/project/src/Cache.php")
        ));
    }

    #[test]
    fn matches_patterns() {
        let file = "/project/tests/Fixtures/Some.php";
        assert!(matches_pattern(file, "/project/tests/Fixtures"));
        assert!(matches_pattern(file, "/project/tests/Fixtures/Some.php"));
        assert!(matches_pattern(file, "*/Fixtures/*"));
        assert!(matches_pattern(file, "tests/*/Some.php"));
        assert!(matches_pattern(file, "Fixtures/Some.php"));
        assert!(!matches_pattern(file, "/project/src"));
        assert!(!matches_pattern(file, "*/Source/*"));
    }
}
