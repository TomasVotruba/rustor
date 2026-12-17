//! Reads the skips of the project's rector.php - `withSkip()`, `skip()` and `withSkipPath()` - so rustor leaves the
//! same rules and paths alone as Rector. The config is not run: string literals, `__DIR__`, concatenation,
//! `X::class`, arrays, `array_fill_keys()` and variables holding them are evaluated, a `foreach` over such a variable
//! included.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use php_parser::ast::{Arena, ExprMethodCall, Node};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::{resolve_names, resolved_name};
use php_parser::visitor::walk::for_each_child;
use php_parser::{Config, parse};

use rustor_base::rule::internal::callarg::string_value;
use rustor_base::rule::internal::fnmatch::fnmatch;
use rustor_base::rule::internal::literalvalue;
use rustor_base::rule::internal::nodeutil::{identifier_name, name_text, text};
use rustor_base::rule::internal::nodewalk::{inspect, leading_token};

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
    read_config(source, root).map(|reader| reader.skips)
}

/// The configured rules of a rector.php in the order Rector registers them, None when it does not parse.
/// With them the lines loading other config files, which are not read.
pub(crate) fn configured_calls(source: &[u8], root: &Path) -> Option<(Vec<ConfiguredCall>, Vec<i32>)> {
    read_config(source, root)
        .filter(|reader| !reader.has_errors)
        .map(|reader| (reader.configured, reader.loading_lines))
}

fn read_config(source: &[u8], root: &Path) -> Option<Reader> {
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
        has_errors: !result.errors.is_empty(),
        ..Reader::default()
    };
    reader.visit(&root_node);
    Some(reader)
}

/// A value the config computes.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Value {
    String(String),
    /// A number, bool or null.
    Scalar(serde_json::Value),
    Array(Vec<(Option<Value>, Value)>),
    /// `Class::NAME`.
    Constant(String, String),
    /// `new Class(...)` with the arguments, named or not.
    Object(String, Vec<(Option<String>, Value)>),
    Other,
}

/// A call that registers a rule with configuration.
pub(crate) struct ConfiguredCall {
    /// The Rector class, None when it is not static.
    pub class: Option<String>,
    /// The configuration, or why it is not known.
    pub configuration: Result<Value, &'static str>,
    pub line: i32,
}

#[derive(Default)]
pub(crate) struct Reader {
    pub(crate) dir: String,
    pub(crate) variables: HashMap<String, Value>,
    skips: Skips,
    configured: Vec<ConfiguredCall>,
    loading_lines: Vec<i32>,
    /// Variables whose value may differ from the one in `variables`, not to configure a rule with.
    uncertain: HashSet<String>,
    /// Whether the visited code may not run, or an unknown number of times.
    conditional: bool,
    has_errors: bool,
}

impl Reader {
    fn visit(&mut self, node: &Node<'_>) {
        inspect(node, &mut |node| match node {
            Node::ExprAssign(assign) => {
                if let (Some(name), Some(expr)) = (variable_name(assign.var.as_ref()), &assign.expr) {
                    let value = self.evaluate(expr);
                    let certain = !self.conditional && self.is_certain(expr);
                    self.assign(name, value, certain);
                } else if let Some(var) = &assign.var {
                    self.distrust(var);
                }
                true
            }
            Node::ExprAssignReference(_)
            | Node::ExprAssignBitwiseAnd(_)
            | Node::ExprAssignBitwiseOr(_)
            | Node::ExprAssignBitwiseXor(_)
            | Node::ExprAssignCoalesce(_)
            | Node::ExprAssignConcat(_)
            | Node::ExprAssignDiv(_)
            | Node::ExprAssignMinus(_)
            | Node::ExprAssignMod(_)
            | Node::ExprAssignMul(_)
            | Node::ExprAssignPlus(_)
            | Node::ExprAssignPow(_)
            | Node::ExprAssignShiftLeft(_)
            | Node::ExprAssignShiftRight(_)
            | Node::StmtUnset(_) => {
                self.distrust(node);
                true
            }
            Node::ExprFunctionCall(call) if call.function.as_ref().is_some_and(changes_array) => {
                self.distrust(node);
                true
            }
            Node::StmtIf(_)
            | Node::StmtSwitch(_)
            | Node::StmtWhile(_)
            | Node::StmtDo(_)
            | Node::StmtFor(_)
            | Node::ExprTernary(_)
            | Node::ExprMatch(_) => {
                let conditional = std::mem::replace(&mut self.conditional, true);
                for_each_child(node, &mut |child| self.visit(child));
                self.conditional = conditional;
                false
            }
            Node::StmtForeach(foreach) => {
                let items = match foreach.expr.as_ref().map(|expr| self.evaluate(expr)) {
                    Some(Value::Array(items)) => Some(items),
                    _ => None,
                };
                let outer = self.conditional;
                let certain = !outer
                    && items.is_some()
                    && foreach.ampersand_tkn.is_none()
                    && foreach.expr.as_ref().is_some_and(|expr| self.is_certain(expr));
                self.conditional = !certain;
                if items.is_none()
                    && let Some(body) = &foreach.stmt
                {
                    self.distrust(body);
                    inspect(body, &mut |node| {
                        if let Node::ExprMethodCall(call) = node {
                            self.add_configured(call);
                        }
                        true
                    });
                }
                for (index, (key, item)) in items.into_iter().flatten().enumerate() {
                    match variable_name(foreach.var.as_ref()) {
                        Some(name) => self.assign(name, item, certain),
                        None => foreach.var.iter().for_each(|var| self.distrust(var)),
                    }
                    if let Some(name) = variable_name(foreach.key.as_ref()) {
                        let key = key.unwrap_or_else(|| Value::Scalar(index.into()));
                        self.assign(name, key, certain);
                    }
                    if let Some(body) = &foreach.stmt {
                        self.visit(body);
                    }
                }
                self.conditional = outer;
                false
            }
            Node::ExprMethodCall(call) => {
                // the calls before this one in the chain run first
                if let Some(var) = &call.var {
                    self.visit(var);
                }
                self.add_configured(call);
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
                for argument in call.args.iter().flatten() {
                    self.visit(argument);
                }
                false
            }
            _ => true,
        });
    }

    fn assign(&mut self, name: &str, value: Value, certain: bool) {
        self.variables.insert(name.to_string(), value);
        if certain {
            self.uncertain.remove(name);
        } else {
            self.uncertain.insert(name.to_string());
        }
    }

    /// Marks every variable the code names as uncertain.
    fn distrust(&mut self, node: &Node<'_>) {
        inspect(node, &mut |node| {
            if let Some(name) = variable_name(Some(node)) {
                self.uncertain.insert(name.to_string());
            }
            true
        });
    }

    fn is_certain(&self, expr: &Node<'_>) -> bool {
        let mut certain = true;
        inspect(expr, &mut |node| {
            certain &= !variable_name(Some(node)).is_some_and(|name| self.uncertain.contains(name));
            certain
        });
        certain
    }

    /// Takes the rule class and configuration of a call that registers a configured rule.
    fn add_configured(&mut self, call: &ExprMethodCall<'_>) {
        let version_bound = match identifier_name(call.method.as_ref()) {
            Some("withConfiguredRule" | "ruleWithConfiguration") => false,
            Some(
                "withComposerBasedRule"
                | "ruleWithConfigurationComposerVersionBound"
                | "ruleWithConfigurationPhpVersionBound",
            ) => true,
            Some("import" | "sets" | "withSets") => {
                if self.loads_other_files(call) && !self.loading_lines.contains(&line(call)) {
                    self.loading_lines.push(line(call));
                }
                return;
            }
            _ => return,
        };
        let argument = |index: usize, name: &str| {
            let arguments = call.args.as_deref().unwrap_or_default();
            let named = arguments.iter().find_map(|argument| match argument {
                Node::Argument(argument) if identifier_name(argument.name.as_ref()) == Some(name) => Some(argument),
                _ => None,
            });
            let argument = named.or_else(|| match arguments.get(index) {
                Some(Node::Argument(argument)) if argument.name.is_none() => Some(argument),
                _ => None,
            })?;
            let expr = argument.expr.as_ref().filter(|_| argument.variadic_tkn.is_none())?;
            self.is_certain(expr).then(|| self.evaluate(expr))
        };
        let class = match argument(0, "rectorClass") {
            Some(Value::String(class)) => Some(class.trim_start_matches('\\').to_string()),
            _ => None,
        };
        let configuration = if version_bound {
            Err("it is bound to a PHP or package version")
        } else if self.conditional {
            Err("it is registered in a condition or a loop of unknown length")
        } else {
            argument(1, "configuration").ok_or("it uses a variable of unknown value")
        };
        self.configured.push(ConfiguredCall {
            class,
            configuration,
            line: line(call),
        });
    }

    /// Whether the call loads a file other than the constants of Rector's own set lists.
    fn loads_other_files(&self, call: &ExprMethodCall<'_>) -> bool {
        let is_rector_set = |value: &Value| matches!(value, Value::Constant(class, _) if class.starts_with("Rector\\"));
        call.args.iter().flatten().any(|argument| {
            let Node::Argument(argument) = argument else {
                return true;
            };
            let Some(expr) = argument.expr.as_ref().filter(|expr| self.is_certain(expr)) else {
                return true;
            };
            match self.evaluate(expr) {
                Value::Array(sets) => !sets.iter().all(|(_, set)| is_rector_set(set)),
                file => !is_rector_set(&file),
            }
        })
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
                    (Some(class), Some(name)) => Value::Constant(class.to_string(), name.to_string()),
                    _ => Value::Other,
                }
            }
            Node::ScalarLnumber(_) | Node::ScalarDnumber(_) | Node::ExprUnaryMinus(_) | Node::ExprConstFetch(_) => {
                literalvalue::from_expr(expr)
                    .and_then(|value| serde_json::from_slice(&value.code).ok())
                    .map_or(Value::Other, Value::Scalar)
            }
            Node::ExprNew(new) => {
                let Some(class) = new.class.as_ref().and_then(resolved_name) else {
                    return Value::Other;
                };
                let arguments = new.args.iter().flatten().map(|argument| match argument {
                    Node::Argument(argument) if argument.variadic_tkn.is_none() => (
                        identifier_name(argument.name.as_ref()).map(str::to_string),
                        argument.expr.as_ref().map_or(Value::Other, |expr| self.evaluate(expr)),
                    ),
                    _ => (None, Value::Other),
                });
                Value::Object(class.to_string(), arguments.collect())
            }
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
                            // a number key is renumbered, as in PHP
                            Value::Array(spread) => items.extend(
                                spread
                                    .into_iter()
                                    .map(|(key, value)| (key.filter(|key| !matches!(key, Value::Scalar(_))), value)),
                            ),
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

fn line(call: &ExprMethodCall<'_>) -> i32 {
    call.method
        .as_ref()
        .and_then(leading_token)
        .and_then(|token| token.position.as_ref())
        .map_or(0, |position| position.start_line)
}

pub(crate) fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    match node {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()),
        _ => None,
    }
}

/// Whether the function changes the array passed to it.
fn changes_array(function: &Node<'_>) -> bool {
    matches!(
        name_text(function).to_ascii_lowercase().as_str(),
        "array_push" | "array_unshift" | "array_pop" | "array_shift" | "array_splice" | "array_walk"
    )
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

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{Skips, matches_pattern, parse_skips};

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
                r"Rector\TypeDeclaration\Rector\ClassLike\AddVoidReturnTypeWhereNoReturnRector".to_string(),
                Some(vec!["/project/src/Cache.php".to_string()]),
            )],
            paths: Vec::new(),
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
