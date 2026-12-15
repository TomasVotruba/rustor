//! Reads the skips of the project's rector.php - `withSkip()`, `skip()` and `withSkipPath()` - so rustor leaves the
//! same rules and paths alone as Rector. The config is not run: string literals, `__DIR__`, concatenation,
//! `X::class`, arrays, `array_fill_keys()` and variables holding them are evaluated, a `foreach` over such a variable
//! included.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use php_parser::ast::{Arena, Node};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::{resolve_names, resolved_name};
use php_parser::{Config, parse};

use rustor_base::rule::internal::callarg::string_value;
use rustor_base::rule::internal::nodeutil::{identifier_name, name_text, text};
use rustor_base::rule::internal::nodewalk::inspect;

/// Rector class to rustor rule ids, `<rule-id> <Rector class FQN>[,<FQN>...]` per line.
const RECTOR_CLASSES: &str = include_str!("../scripts/rector-classes.txt");

/// The skips of a rector.php, Rector classes as written.
#[derive(Debug, Default, PartialEq)]
pub struct Skips {
    /// Rector class, with the paths it is skipped in, or None for everywhere.
    pub rules: Vec<(String, Option<Vec<String>>)>,
    /// Paths and patterns no rule touches.
    pub paths: Vec<String>,
}

/// The skips resolved to rustor rule names.
#[derive(Debug, Default)]
pub struct RuleSkips {
    everywhere: Vec<&'static str>,
    by_path: Vec<(&'static str, Vec<String>)>,
    paths: Vec<String>,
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
            ..RuleSkips::default()
        };
        for (class_name, paths) in &self.rules {
            // the rule named as the class is skipped too, next to the ported ids
            let short = short_name(class_name);
            let mut wanted = normalized_ids(class_name, &ported);
            wanted.push(normalize(short.strip_suffix("Rector").unwrap_or(short)));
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
}

/// The skips of root/rector.php, None without one or when it does not parse.
pub fn read(root: &Path) -> Option<Skips> {
    let source = fs::read(root.join("rector.php")).ok()?;
    parse_skips(&source, root)
}

pub(crate) fn parse_skips(source: &[u8], root: &Path) -> Option<Skips> {
    let arena = Arena::new();
    // the PHP 8 grammar, so named arguments like withPreparedSets(deadCode: true) parse
    let config = Config {
        version: Some(Version::new(8, 4)),
    };
    let result = parse(&arena, source, config).ok()?;
    let mut root_node = result.root?;
    resolve_names(&arena, &mut root_node);
    let mut reader = Reader {
        dir: root.to_string_lossy().into_owned(),
        ..Reader::default()
    };
    reader.visit(&root_node);
    Some(reader.skips)
}

/// A value the config computes.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Value {
    String(String),
    Array(Vec<(Option<Value>, Value)>),
    Bool(bool),
    Int(u64),
    Null,
    /// A class constant, as `Rector\Set\ValueObject\SetList::DEAD_CODE`.
    Constant(String),
    Other,
}

#[derive(Default)]
pub(crate) struct Reader {
    pub(crate) dir: String,
    pub(crate) variables: HashMap<String, Value>,
    skips: Skips,
}

impl Reader {
    fn visit(&mut self, node: &Node<'_>) {
        inspect(node, &mut |node| match node {
            Node::ExprAssign(assign) => {
                if let (Some(name), Some(expr)) = (variable_name(assign.var.as_ref()), &assign.expr) {
                    let value = self.evaluate(expr);
                    self.variables.insert(name.to_string(), value);
                }
                true
            }
            Node::StmtForeach(foreach) => {
                let items = match foreach.expr.as_ref().map(|expr| self.evaluate(expr)) {
                    Some(Value::Array(items)) => items,
                    _ => Vec::new(),
                };
                let item_name = variable_name(foreach.var.as_ref()).map(str::to_string);
                for (_, item) in items {
                    if let Some(item_name) = &item_name {
                        self.variables.insert(item_name.clone(), item);
                    }
                    if let Some(body) = &foreach.stmt {
                        self.visit(body);
                    }
                }
                false
            }
            Node::ExprMethodCall(call) => {
                let argument = call
                    .args
                    .iter()
                    .flatten()
                    .find_map(|argument| match argument {
                        Node::Argument(argument) => argument.expr.as_ref(),
                        _ => None,
                    })
                    .map(|expr| self.evaluate(expr));
                match (identifier_name(call.method.as_ref()), argument) {
                    (Some("withSkip" | "skip"), Some(Value::Array(items))) => self.add_skips(items),
                    (Some("withSkipPath"), Some(Value::String(path))) => self.skips.paths.push(path),
                    _ => {}
                }
                true
            }
            _ => true,
        });
    }

    /// Takes the items of a `withSkip()` array as Rector reads them.
    fn add_skips(&mut self, items: Vec<(Option<Value>, Value)>) {
        for (key, value) in items {
            match (key, value) {
                (None, Value::String(element)) if is_class_name(&element) => self.skips.rules.push((element, None)),
                (None, Value::String(path)) => self.skips.paths.push(path),
                (Some(Value::String(class_name)), Value::Array(paths)) => {
                    let paths = paths
                        .into_iter()
                        .filter_map(|(_, path)| match path {
                            Value::String(path) => Some(path),
                            _ => None,
                        })
                        .collect();
                    self.skips.rules.push((class_name, Some(paths)));
                }
                (Some(Value::String(class_name)), _) => self.skips.rules.push((class_name, None)),
                _ => {}
            }
        }
    }

    pub(crate) fn evaluate(&self, expr: &Node<'_>) -> Value {
        match expr {
            Node::ScalarString(_) => string_value(expr)
                .map(|value| Value::String(String::from_utf8_lossy(&value).into_owned()))
                .unwrap_or(Value::Other),
            Node::ScalarMagicConstant(constant) if text(constant.value).eq_ignore_ascii_case("__DIR__") => {
                Value::String(self.dir.clone())
            }
            Node::ExprBinaryConcat(concat) => {
                match (
                    concat.left.as_ref().map(|left| self.evaluate(left)),
                    concat.right.as_ref().map(|right| self.evaluate(right)),
                ) {
                    (Some(Value::String(left)), Some(Value::String(right))) => Value::String(left + &right),
                    _ => Value::Other,
                }
            }
            Node::ExprClassConstFetch(fetch)
                if identifier_name(fetch.r#const.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("class")) =>
            {
                fetch
                    .class
                    .as_ref()
                    .and_then(resolved_name)
                    .map(|name| Value::String(name.to_string()))
                    .unwrap_or(Value::Other)
            }
            Node::ExprClassConstFetch(fetch) => {
                match (
                    fetch.class.as_ref().and_then(resolved_name),
                    identifier_name(fetch.r#const.as_ref()),
                ) {
                    (Some(class_name), Some(name)) => Value::Constant(format!("{class_name}::{name}")),
                    _ => Value::Other,
                }
            }
            Node::ExprConstFetch(fetch) => {
                let name = fetch.r#const.as_ref().map(name_text).unwrap_or_default();
                match name.to_ascii_lowercase().as_str() {
                    "true" => Value::Bool(true),
                    "false" => Value::Bool(false),
                    "null" => Value::Null,
                    _ => Value::Other,
                }
            }
            Node::ScalarLnumber(number) => text(number.value)
                .replace('_', "")
                .parse()
                .map_or(Value::Other, Value::Int),
            Node::ExprArray(array) => {
                let mut items = Vec::new();
                for item in array.items.iter().flatten() {
                    let Node::ExprArrayItem(item) = item else {
                        continue;
                    };
                    let Some(value) = item.val.as_ref().map(|value| self.evaluate(value)) else {
                        continue;
                    };
                    if item.ellipsis_tkn.is_some() {
                        match value {
                            Value::Array(spread) => items.extend(spread),
                            _ => items.push((None, Value::Other)),
                        }
                        continue;
                    }
                    items.push((item.key.as_ref().map(|key| self.evaluate(key)), value));
                }
                Value::Array(items)
            }
            Node::ExprFunctionCall(call)
                if call
                    .function
                    .as_ref()
                    .is_some_and(|function| name_text(function).eq_ignore_ascii_case("array_fill_keys")) =>
            {
                let mut arguments = call.args.iter().flatten().filter_map(|argument| match argument {
                    Node::Argument(argument) => argument.expr.as_ref().map(|expr| self.evaluate(expr)),
                    _ => None,
                });
                match (arguments.next(), arguments.next()) {
                    (Some(Value::Array(keys)), Some(value)) => {
                        Value::Array(keys.into_iter().map(|(_, key)| (Some(key), value.clone())).collect())
                    }
                    _ => Value::Other,
                }
            }
            Node::ExprVariable(_) => Some(expr)
                .and_then(|expr| variable_name(Some(expr)))
                .and_then(|name| self.variables.get(name).cloned())
                .unwrap_or(Value::Other),
            _ => Value::Other,
        }
    }
}

pub(crate) fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    match node {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()),
        _ => None,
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
        None => vec![normalize(short.strip_suffix("Rector").unwrap_or(short))],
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
    let short = short_name(rector_rule);
    let wanted = normalize(short.strip_suffix("Rector").unwrap_or(short));
    if let Some(rule) = known_rules.iter().find(|rule| normalize(rule) == wanted) {
        return vec![*rule];
    }
    let ported = ported_ids();
    let Some(class_name) = ported
        .keys()
        .find(|class_name| normalize(class_name.strip_suffix("Rector").unwrap_or(class_name)) == wanted)
    else {
        return Vec::new();
    };
    rule_names(class_name, known_rules, &ported)
}

/// Whether scripts/rector-classes.txt lists the rustor rule as a port of a Rector rule, or a Rector class
/// it lists is named as the rule.
pub fn is_ported_from_rector(rule_name: &str) -> bool {
    let ported = ported_ids();
    ported.values().flatten().any(|rule| *rule == rule_name)
        || ported.keys().any(|class_name| {
            normalize(class_name.strip_suffix("Rector").unwrap_or(class_name)) == normalize(rule_name)
        })
}

pub(crate) fn short_name(class_name: &str) -> &str {
    class_name.rsplit('\\').next().unwrap_or(class_name)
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

/// fnmatch() without flags: `*` matches any run of bytes, `/` included, `?` any one byte.
pub(crate) fn fnmatch(pattern: &[u8], subject: &[u8]) -> bool {
    let (mut p, mut s) = (0, 0);
    let mut backtrack: Option<(usize, usize)> = None;
    while s < subject.len() {
        match pattern.get(p) {
            Some(b'*') => {
                backtrack = Some((p, s));
                p += 1;
            }
            Some(&byte) if byte == b'?' || byte == subject[s] => {
                p += 1;
                s += 1;
            }
            _ => match backtrack {
                Some((star, matched)) => {
                    p = star + 1;
                    s = matched + 1;
                    backtrack = Some((star, matched + 1));
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|&byte| byte == b'*')
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{Skips, fnmatch, matches_pattern, parse_skips};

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
            }
        );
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
            paths: Vec::new(),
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
                r"Rector\DeadCode\Rector\ClassMethod\RemoveUselessReturnTagRector".to_string(),
                Some(vec!["/project/src/Cache.php".to_string()]),
            )],
            paths: Vec::new(),
        };
        let resolved = skips.resolve(&["remove-redundant-tags", "remove-useless-return-tag"]);
        assert!(resolved.skips_rule_in("remove-redundant-tags", Path::new("/project/src/Cache.php")));
        assert!(resolved.skips_rule_in("remove-useless-return-tag", Path::new("/project/src/Cache.php")));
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

    #[test]
    fn fnmatches() {
        assert!(fnmatch(b"*/a/*.php", b"/x/y/a/b.php"));
        assert!(fnmatch(b"a?c", b"abc"));
        assert!(!fnmatch(b"a*d", b"abc"));
        assert!(fnmatch(b"*", b""));
    }
}
