//! Reads what a project's rector.php runs - paths, rules, sets, levels, PHP version and imports - so plain
//! `rustor run` does what `vendor/bin/rector process` does. The config is not run, only read, see rectorskip.rs.
//! A call that changes the result and is not supported gives a warning.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use ignore::WalkBuilder;
use php_parser::ast::{Arena, Node};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::{resolve_names, resolved_name};
use php_parser::{Config, parse};
use serde_json::Value as Json;

use rustor_base::rule::internal::fnmatch::fnmatch;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect;

use crate::composer;
use crate::importnames;
use crate::rectorskip::{self, Reader, Skips, Value, normalize, short_name, variable_name};
use crate::registry::ProjectCollector;
use crate::set;

/// The rules of each `with*Level()` in level order, `<set> <Rector class>` per line.
const LEVELS: &str = include_str!("../scripts/rector-levels.txt");

/// The package versions rules need, `<Rector class> <package> <constraint>` per line.
const PACKAGE_CONSTRAINTS: &str = include_str!("../scripts/rector-package-constraints.txt");

/// The set constants of Rector and its extensions, with the rustor set. Empty when the set only configures rules.
const SET_CONSTANTS: &[(&str, &str)] = &[
    ("SetList::CODE_QUALITY", "code-quality"),
    ("SetList::CODING_STYLE", "coding-style"),
    ("SetList::DEAD_CODE", "dead-code"),
    ("SetList::NAMED_ARGS", "named-args"),
    ("SetList::RECTOR_PRESET", "rector-preset"),
    ("SetList::PRIVATIZATION", "privatization"),
    ("SetList::TYPE_DECLARATION", "type-declaration"),
    ("SetList::TYPE_DECLARATION_DOCBLOCKS", "type-declaration-docblocks"),
    ("SetList::CARBON", "datetime-to-carbon"),
    ("SetList::PHP_VERSION_BASED_SET", "php-version-based"),
    ("SetList::BEHAT_ANNOTATIONS_TO_ATTRIBUTES", ""),
    ("PHPUnitSetList::PHPUNIT_MOCK_TO_STUB", "phpunit-mock-to-stub"),
    ("PHPUnitSetList::PHPUNIT_CODE_QUALITY", "phpunit-code-quality"),
    ("PHPUnitSetList::PHPUNIT_NARROW_ASSERTS", "phpunit-narrow-asserts"),
    ("PHPUnitSetList::ANNOTATIONS_TO_ATTRIBUTES", "annotations-to-attributes"),
    ("PHPUnitSetList::COMPOSER_BASED", "phpunit-composer-based"),
    ("SymfonySetList::CONFIGS", "configs"),
    ("SymfonySetList::COMPOSER_BASED", "symfony-composer-based"),
    ("SymfonySetList::SYMFONY_CODE_QUALITY", "symfony-code-quality"),
    (
        "SymfonySetList::SYMFONY_CONSTRUCTOR_INJECTION",
        "symfony-constructor-injection",
    ),
    ("SymfonySetList::ANNOTATIONS_TO_ATTRIBUTES", ""),
    ("SymfonyInternalSetList::JMS_ANNOTATIONS_TO_ATTRIBUTES", ""),
    ("SymfonyInternalSetList::FOS_REST_ANNOTATIONS_TO_ATTRIBUTES", ""),
    ("SymfonyInternalSetList::SENSIOLABS_ANNOTATIONS_TO_ATTRIBUTES", ""),
    ("TwigSetList::COMPOSER_BASED", "twig-composer-based"),
    ("DoctrineSetList::COMPOSER_BASED", "doctrine-composer-based"),
    ("DoctrineSetList::TYPED_COLLECTIONS", "typed-collections"),
    (
        "DoctrineSetList::TYPED_COLLECTIONS_DOCBLOCKS",
        "typed-collections-docblocks",
    ),
    ("DoctrineSetList::DOCTRINE_CODE_QUALITY", "doctrine-code-quality"),
    ("DoctrineSetList::ANNOTATIONS_TO_ATTRIBUTES", ""),
    ("DoctrineSetList::GEDMO_ANNOTATIONS_TO_ATTRIBUTES", ""),
    ("DoctrineSetList::MONGODB_ANNOTATIONS_TO_ATTRIBUTES", ""),
    ("PestSetList::COMPOSER_BASED", "pest-composer-based"),
];

/// Sets that configure rules next to the ones rustor runs, with the configured Rector classes.
const CONFIGURED_IN_SETS: &[(&str, &str)] = &[
    ("code-quality", "RenameFunctionRector"),
    (
        "php-version-based",
        "RemoveFuncCallArgRector, RenameFunctionRector, RenameCastRector, StaticCallToFuncCallRector, \
         ArgumentAdderRector, RenameMethodRector, RenameClassConstFetchRector, RemoveFuncCallRector, \
         RenameConstantRector",
    ),
    (
        "annotations-to-attributes",
        "AnnotationToAttributeRector, AnnotationWithValueToAttributeRector",
    ),
    (
        "phpunit-composer-based",
        "AddParamTypeDeclarationRector, AddReturnTypeDeclarationRector, AnnotationToAttributeRector, \
         AnnotationWithValueToAttributeRector, RenameClassRector, RenameMethodRector",
    ),
    (
        "symfony-composer-based",
        "AddParamTypeDeclarationRector, AddReturnTypeDeclarationRector, AnnotationToAttributeRector, \
         ArgumentAdderRector, ArgumentRemoverRector, ChangeMethodVisibilityRector, RenameAttributeRector, \
         RenameClassConstFetchRector, RenameClassRector, RenameFunctionRector, RenameMethodRector, \
         RenamePropertyRector",
    ),
    (
        "twig-composer-based",
        "AddReturnTypeDeclarationRector, RenameClassRector, RenameMethodRector",
    ),
    (
        "doctrine-composer-based",
        "AddParamTypeDeclarationRector, AddReturnTypeDeclarationRector, AnnotationToAttributeRector, \
         ArgumentRemoverRector, NestedAnnotationToAttributeRector, RenameAttributeRector, \
         RenameClassConstFetchRector, RenameClassRector, RenameMethodRector",
    ),
    (
        "downgrade-php80",
        "DowngradeAttributeToAnnotationRector, RemoveInterfacesRector",
    ),
    ("downgrade-php81", "RenameFunctionRector, RenameMethodRector"),
    ("downgrade-php85", "RenameClassConstFetchRector, RenameMethodRector"),
];

/// Parameters of `withPreparedSets()` in order, with their set constants. Empty when Rector no longer applies it.
const PREPARED_SETS: &[(&str, &str)] = &[
    ("deadCode", "SetList::DEAD_CODE"),
    ("codeQuality", "SetList::CODE_QUALITY"),
    ("codingStyle", "SetList::CODING_STYLE"),
    ("typeDeclarations", "SetList::TYPE_DECLARATION"),
    ("typeDeclarationDocblocks", "SetList::TYPE_DECLARATION_DOCBLOCKS"),
    ("privatization", "SetList::PRIVATIZATION"),
    ("naming", ""),
    ("namedArgs", "SetList::NAMED_ARGS"),
    ("instanceOf", ""),
    ("if", ""),
    ("earlyReturn", ""),
    ("carbon", "SetList::CARBON"),
    ("rectorPreset", "SetList::RECTOR_PRESET"),
    ("phpunitCodeQuality", "PHPUnitSetList::PHPUNIT_CODE_QUALITY"),
    ("phpunitNarrowAsserts", "PHPUnitSetList::PHPUNIT_NARROW_ASSERTS"),
    ("phpunitMockToStub", "PHPUnitSetList::PHPUNIT_MOCK_TO_STUB"),
    ("doctrineCodeQuality", "DoctrineSetList::DOCTRINE_CODE_QUALITY"),
    ("symfonyCodeQuality", "SymfonySetList::SYMFONY_CODE_QUALITY"),
    ("symfonyConfigs", "SymfonySetList::CONFIGS"),
    ("laravelCodeQuality", "LaravelSetList::LARAVEL_CODE_QUALITY"),
    ("laravelCollection", "LaravelSetList::LARAVEL_COLLECTION"),
    ("laravelTypeDeclarations", "LaravelSetList::LARAVEL_TYPE_DECLARATIONS"),
    ("laravelTesting", "LaravelSetList::LARAVEL_TESTING"),
];

/// Parameters of `withAttributesSets()` in order.
const ATTRIBUTES_SETS: &[(&str, &str)] = &[
    ("symfony", "SymfonySetList::ANNOTATIONS_TO_ATTRIBUTES"),
    ("doctrine", "DoctrineSetList::ANNOTATIONS_TO_ATTRIBUTES"),
    ("mongoDb", "DoctrineSetList::MONGODB_ANNOTATIONS_TO_ATTRIBUTES"),
    ("gedmo", "DoctrineSetList::GEDMO_ANNOTATIONS_TO_ATTRIBUTES"),
    ("phpunit", "PHPUnitSetList::ANNOTATIONS_TO_ATTRIBUTES"),
    ("fosRest", "SymfonyInternalSetList::FOS_REST_ANNOTATIONS_TO_ATTRIBUTES"),
    ("jms", "SymfonyInternalSetList::JMS_ANNOTATIONS_TO_ATTRIBUTES"),
    (
        "sensiolabs",
        "SymfonyInternalSetList::SENSIOLABS_ANNOTATIONS_TO_ATTRIBUTES",
    ),
    ("behat", "SetList::BEHAT_ANNOTATIONS_TO_ATTRIBUTES"),
    ("all", "all"),
    ("symfonyRoute", ""),
    ("symfonyValidator", ""),
];

/// Parameters of `withComposerBased()` in order.
const COMPOSER_BASED_SETS: &[(&str, &str)] = &[
    ("twig", "TwigSetList::COMPOSER_BASED"),
    ("doctrine", "DoctrineSetList::COMPOSER_BASED"),
    ("phpunit", "PHPUnitSetList::COMPOSER_BASED"),
    ("symfony", "SymfonySetList::COMPOSER_BASED"),
    ("netteUtils", ""),
    ("laravel", "LaravelSetList::COMPOSER_BASED"),
    ("drupal", "DrupalSetList::COMPOSER_BASED"),
    ("pest", "PestSetList::COMPOSER_BASED"),
];

/// The versions of `withPhpSets()` in parameter order.
const PHP_SETS: &[(&str, Version)] = &[
    ("php83", Version::new(8, 3)),
    ("php82", Version::new(8, 2)),
    ("php81", Version::new(8, 1)),
    ("php80", Version::new(8, 0)),
    ("php74", Version::new(7, 4)),
    ("php73", Version::new(7, 3)),
    ("php72", Version::new(7, 2)),
    ("php71", Version::new(7, 1)),
    ("php70", Version::new(7, 0)),
    ("php56", Version::new(5, 6)),
    ("php55", Version::new(5, 5)),
    ("php54", Version::new(5, 4)),
    ("php53", Version::new(5, 3)),
    ("php84", Version::new(8, 4)),
    ("php85", Version::new(8, 5)),
    ("php86", Version::new(8, 6)),
];

/// Parameters of `withDowngradeSets()` in order.
const DOWNGRADE_SETS: &[(&str, &str)] = &[
    ("php84", "84"),
    ("php83", "83"),
    ("php82", "82"),
    ("php81", "81"),
    ("php80", "80"),
    ("php74", "74"),
    ("php73", "73"),
    ("php72", "72"),
    ("php71", "71"),
];

/// The downgrade sets, newest first, as `down-to-php*.php` sets import them.
const DOWNGRADES: &[(&str, &str)] = &[
    ("86", "downgrade-php86"),
    ("85", "downgrade-php85"),
    ("84", "downgrade-php84"),
    ("83", "downgrade-php83"),
    ("82", "downgrade-php82"),
    ("81", "downgrade-php81"),
    ("80", "downgrade-php80"),
    ("74", "downgrade-php74"),
    ("73", "downgrade-php73"),
    ("72", "downgrade-php72"),
];

/// Rules a polyfill package lets run on a PHP older than they need.
const POLYFILLED_RULES: &[(&str, &str)] = &[
    ("array-key-first-last", "symfony/polyfill-php73"),
    ("array-keys-to-key-first-last", "symfony/polyfill-php73"),
    ("is-countable", "symfony/polyfill-php73"),
    ("get-debug-type", "symfony/polyfill-php80"),
    ("strpos-to-str-starts-with", "symfony/polyfill-php80"),
    ("substr-to-str-ends-with", "symfony/polyfill-php80"),
    ("strpos-to-str-contains", "symfony/polyfill-php80"),
    ("mb-strpos-to-str-contains", "symfony/polyfill-php80"),
    ("json-validate", "symfony/polyfill-php83"),
    ("foreach-to-array-all", "symfony/polyfill-php84"),
    ("foreach-to-array-any", "symfony/polyfill-php84"),
    ("foreach-to-array-find", "symfony/polyfill-php84"),
    ("foreach-to-array-find-key", "symfony/polyfill-php84"),
];

/// Calls that do not change which files, rules or output Rector gives.
const WITHOUT_EFFECT: &[&str] = &[
    "withCache",
    "withParallel",
    "withoutParallel",
    "withNoDiffs",
    "withMemoryLimit",
    "withRealPathReporting",
    "reportUnusedSkips",
    "withEditorUrl",
    "parallel",
    "disableParallel",
    "noDiffs",
    "memoryLimit",
    "cacheDirectory",
    "containerCacheDirectory",
    "reportingRealPath",
    "editorUrl",
];

/// What the rector.php of a project runs.
#[derive(Debug, Default)]
pub struct RectorConfig {
    /// The config file itself.
    pub file: PathBuf,
    pub paths: Vec<PathBuf>,
    /// Rustor rules in run order.
    pub rules: Vec<String>,
    /// The rules of those that run at another PHP version, as a polyfill package or `withPhpSets()` lets them.
    pub polyfilled_rules: Vec<String>,
    pub polyfilled_php_version: Option<Version>,
    pub php_version: Option<Version>,
    /// The config call the PHP version comes from, none for composer.json.
    pub php_version_source: Option<&'static str>,
    pub import_names: Option<bool>,
    /// The namespaces to import instead of their classes.
    pub partial_imports: Vec<String>,
    pub skips: Skips,
    /// What the config asks for and rustor does not do.
    pub warnings: Vec<String>,
}

/// Reads the rector.php, else rector.dist.php, of the working directory, else of the project of the first path.
pub fn read(paths: &[PathBuf]) -> Result<RectorConfig, String> {
    let cwd = std::env::current_dir().map_err(|error| format!("working directory: {error}"))?;
    let file = find(&cwd, paths).ok_or_else(|| {
        format!(
            "no rector.php in {}, add one or pass --set or --rule with paths",
            cwd.display()
        )
    })?;
    read_file(&file, &cwd)
}

fn find(cwd: &Path, paths: &[PathBuf]) -> Option<PathBuf> {
    [
        Some(cwd.to_path_buf()),
        paths.first().and_then(|path| importnames::project_root(path)),
    ]
    .into_iter()
    .flatten()
    .flat_map(|directory| [directory.join("rector.php"), directory.join("rector.dist.php")])
    .find(|file| file.is_file())
}

fn read_file(file: &Path, cwd: &Path) -> Result<RectorConfig, String> {
    let root = file.parent().unwrap_or(cwd);
    let source = fs::read(file).map_err(|error| format!("{}: {error}", file.display()))?;
    let unparsed = || format!("{} does not parse", file.display());
    let calls = read_calls(&source, root).ok_or_else(unparsed)?;
    let mut selection = Selection {
        root: root.to_path_buf(),
        warnings: calls.warnings,
        ..Selection::default()
    };
    for call in &calls.calls {
        selection.apply(call)?;
    }
    let mut config = selection.resolve()?;
    config.file = file.to_path_buf();
    config.skips = rectorskip::parse_skips(&source, root).ok_or_else(unparsed)?;
    // shown relative in diffs, as paths given on the command line
    for path in &mut config.paths {
        if let Ok(relative) = path.strip_prefix(cwd) {
            *path = if relative.as_os_str().is_empty() {
                PathBuf::from(".")
            } else {
                relative.to_path_buf()
            };
        }
    }
    Ok(config)
}

/// A method call on the config, arguments evaluated.
#[derive(Debug, PartialEq)]
struct Call {
    name: String,
    arguments: Vec<(Option<String>, Value)>,
}

impl Call {
    /// The argument at the position or with the name.
    fn argument(&self, position: usize, name: &str) -> Option<&Value> {
        self.arguments
            .iter()
            .enumerate()
            .find(|(index, (argument_name, _))| match argument_name {
                Some(argument_name) => argument_name == name,
                None => *index == position,
            })
            .map(|(_, (_, value))| value)
    }
}

/// The calls on the config, in the order they run.
#[derive(Default)]
struct Calls {
    reader: Reader,
    config_variables: HashSet<String>,
    calls: Vec<Call>,
    warnings: Vec<String>,
}

fn read_calls(source: &[u8], root: &Path) -> Option<Calls> {
    let arena = Arena::new();
    let config = Config {
        version: Some(Version::new(8, 4)),
    };
    let result = parse(&arena, source, config).ok()?;
    if !result.errors.is_empty() {
        return None;
    }
    let mut root_node = result.root?;
    resolve_names(&arena, &mut root_node);
    let mut calls = Calls::default();
    calls.reader.dir = root.to_string_lossy().into_owned();
    calls.visit(&root_node);
    Some(calls)
}

impl Calls {
    fn visit(&mut self, node: &Node<'_>) {
        inspect(node, &mut |node| match node {
            Node::ExprAssign(assign) => {
                let Some(expr) = &assign.expr else {
                    return true;
                };
                if self.is_config(expr) {
                    self.visit(expr);
                    if let Some(name) = variable_name(assign.var.as_ref()) {
                        self.config_variables.insert(name.to_string());
                    }
                    return false;
                }
                match assign.var.as_ref() {
                    // $paths[] = ... is not evaluated, the variable is no longer known
                    Some(Node::ExprArrayDimFetch(fetch)) => self.forget(fetch.var.as_ref()),
                    variable => {
                        if let Some(name) = variable_name(variable) {
                            let value = self.reader.evaluate(expr);
                            self.reader.variables.insert(name.to_string(), value);
                        }
                    }
                }
                true
            }
            Node::ExprAssignPlus(assign) => {
                self.forget(assign.var.as_ref());
                true
            }
            Node::ExprAssignConcat(assign) => {
                self.forget(assign.var.as_ref());
                true
            }
            Node::StmtForeach(foreach) => {
                let Some(body) = &foreach.stmt else {
                    return false;
                };
                let items = foreach.expr.as_ref().map(|expr| self.reader.evaluate(expr));
                match (items, variable_name(foreach.var.as_ref())) {
                    (Some(Value::Array(items)), Some(item_name)) => {
                        for (_, item) in items {
                            self.reader.variables.insert(item_name.to_string(), item);
                            self.visit(body);
                        }
                    }
                    _ => self.skip_conditional(body, "foreach"),
                }
                false
            }
            Node::StmtIf(_) => {
                self.skip_conditional(node, "if");
                false
            }
            Node::StmtFor(_) | Node::StmtWhile(_) | Node::StmtDo(_) | Node::StmtSwitch(_) | Node::StmtTry(_) => {
                self.skip_conditional(node, "a loop, switch or try");
                false
            }
            Node::ExprTernary(_) | Node::ExprMatch(_) => {
                self.skip_conditional(node, "a condition");
                false
            }
            Node::Parameter(parameter) => {
                if let (Some(class_name), Some(name)) = (
                    parameter.r#type.as_ref().and_then(resolved_name),
                    variable_name(parameter.var.as_ref()),
                ) && class_name == r"Rector\Config\RectorConfig"
                {
                    self.config_variables.insert(name.to_string());
                }
                true
            }
            Node::ExprMethodCall(_) if self.is_config(node) => {
                self.add_chain(node);
                false
            }
            _ => true,
        });
    }

    /// Whether the expression is the config: `RectorConfig::configure()`, a variable holding it or a call on it.
    fn is_config(&self, expr: &Node<'_>) -> bool {
        match expr {
            Node::ExprMethodCall(call) => call.var.as_ref().is_some_and(|var| self.is_config(var)),
            Node::ExprVariable(_) => variable_name(Some(expr)).is_some_and(|name| self.config_variables.contains(name)),
            Node::ExprStaticCall(call) => {
                call.class.as_ref().and_then(resolved_name) == Some(r"Rector\Config\RectorConfig")
                    && identifier_name(call.call.as_ref()) == Some("configure")
            }
            _ => false,
        }
    }

    /// Adds the calls of a chain, the innermost runs first.
    fn add_chain(&mut self, node: &Node<'_>) {
        let Node::ExprMethodCall(call) = node else {
            return;
        };
        if let Some(var) = &call.var {
            self.add_chain(var);
        }
        let arguments = call
            .args
            .iter()
            .flatten()
            .filter_map(|argument| match argument {
                Node::Argument(argument) => {
                    let value = match &argument.expr {
                        Some(expr) if argument.variadic_tkn.is_none() => self.reader.evaluate(expr),
                        _ => Value::Other,
                    };
                    Some((identifier_name(argument.name.as_ref()).map(str::to_string), value))
                }
                _ => None,
            })
            .collect();
        self.calls.push(Call {
            name: identifier_name(call.method.as_ref()).unwrap_or("?").to_string(),
            arguments,
        });
    }

    fn forget(&mut self, variable: Option<&Node<'_>>) {
        if let Some(name) = variable_name(variable) {
            self.reader.variables.insert(name.to_string(), Value::Other);
        }
    }

    /// Warns about config calls in code that may not run, and forgets the variables it sets.
    fn skip_conditional(&mut self, node: &Node<'_>, place: &str) {
        let mut branch = Calls {
            config_variables: self.config_variables.clone(),
            ..Calls::default()
        };
        inspect(node, &mut |node| {
            match node {
                Node::ExprAssign(assign) => match assign.var.as_ref() {
                    Some(Node::ExprArrayDimFetch(fetch)) => self.forget(fetch.var.as_ref()),
                    variable => self.forget(variable),
                },
                Node::ExprMethodCall(_) if branch.is_config(node) => {
                    branch.add_chain(node);
                    return false;
                }
                _ => {}
            }
            true
        });
        for call in branch.calls {
            if !WITHOUT_EFFECT.contains(&call.name.as_str()) {
                self.warnings
                    .push(format!("{}() inside {place} is not read", call.name));
            }
        }
    }
}

/// What the calls select, before it is matched with the rules of rustor.
#[derive(Default)]
struct Selection {
    root: PathBuf,
    paths: Vec<String>,
    sets: Vec<&'static str>,
    /// Rector classes.
    rules: Vec<String>,
    php_version: Option<Version>,
    /// Whether `withPhpSets()` is used, and the version it names.
    php_sets: Option<Option<Version>>,
    import_names: Option<bool>,
    partial_imports: Vec<String>,
    warnings: Vec<String>,
}

/// The namespaces of an array of strings, without the outer `\\`.
fn namespaces(value: &Value) -> Option<Vec<String>> {
    let Value::Array(items) = value else {
        return None;
    };
    items
        .iter()
        .map(|(_, item)| match item {
            Value::String(namespace) => Some(namespace.trim_matches('\\').to_string()),
            _ => None,
        })
        .collect()
}

impl Selection {
    fn apply(&mut self, call: &Call) -> Result<(), String> {
        match call.name.as_str() {
            "withPaths" | "paths" => {
                self.paths = self.strings(call, "paths", &|value| match value {
                    Value::String(path) => Some(path.clone()),
                    _ => None,
                });
            }
            "withRootFiles" => self.paths.extend(root_files(&self.root)),
            "withRules" | "rules" => {
                let rules = self.strings(call, "rules", &|value| match value {
                    Value::String(class_name) => Some(class_name.clone()),
                    _ => None,
                });
                self.rules.extend(rules);
            }
            "rule" => match call.argument(0, "rectorClass") {
                Some(Value::String(class_name)) => self.rules.push(class_name.clone()),
                _ => self.unreadable(call),
            },
            "withSets" | "sets" => {
                let sets = self.strings(call, "sets", &|value| match value {
                    Value::Constant(class_name, name) => Some(format!("{class_name}::{name}")),
                    _ => None,
                });
                for constant in sets {
                    self.add_set(&constant);
                }
            }
            "withPreparedSets" => {
                let flags = self.flags(call, PREPARED_SETS);
                self.add_flagged_sets(call, flags);
            }
            "withAttributesSets" => {
                let mut flags = self.flags(call, ATTRIBUTES_SETS);
                if call.arguments.is_empty() || flags.iter().any(|(name, _)| *name == "all") {
                    flags.retain(|(_, constant)| constant.is_empty());
                    flags.extend(ATTRIBUTES_SETS.iter().filter(|(_, constant)| !constant.is_empty()));
                }
                flags.retain(|(name, _)| *name != "all");
                self.add_flagged_sets(call, flags);
            }
            // rules of packages that are not installed are dropped later, so no argument takes every set
            "withComposerBased" if call.arguments.is_empty() => {
                let installed = composer::installed_packages(&self.root).unwrap_or_default();
                for (name, constant) in COMPOSER_BASED_SETS {
                    let is_unsupported_and_unused = match *name {
                        "laravel" => !installed.contains_key("laravel/framework"),
                        "drupal" => !installed.contains_key("drupal/core"),
                        name => name == "netteUtils",
                    };
                    if !is_unsupported_and_unused {
                        self.add_set(constant);
                    }
                }
            }
            "withComposerBased" => {
                let flags = self.flags(call, COMPOSER_BASED_SETS);
                self.add_flagged_sets(call, flags);
            }
            "withPhpSets" => {
                let picked = self.flags(call, PHP_SETS);
                if picked.len() > 1 || self.php_sets.is_some() {
                    return Err("rector.php: pick only one version in withPhpSets() and call it once".to_string());
                }
                if !picked.is_empty()
                    || call
                        .arguments
                        .iter()
                        .all(|(_, value)| matches!(value, Value::Scalar(Json::Bool(_))))
                {
                    self.php_sets = Some(picked.first().map(|(_, version)| *version));
                    self.sets.push("php-version-based");
                }
            }
            "withDowngradeSets" => {
                let picked = self.flags(call, DOWNGRADE_SETS);
                let [(_, version)] = picked[..] else {
                    return Err("rector.php: pick exactly one version in withDowngradeSets()".to_string());
                };
                self.add_downgrades(version);
            }
            "withPhpVersion" | "phpVersion" => match call.argument(0, "phpVersion").and_then(php_version) {
                Some(version) => self.php_version = Some(version),
                None => self.unreadable(call),
            },
            "withTypeCoverageLevel" => self.add_level(call, "type-declaration"),
            "withTypeCoverageDocblockLevel" => self.add_level(call, "type-declaration-docblocks"),
            "withDeadCodeLevel" => self.add_level(call, "dead-code"),
            "withCodeQualityLevel" => {
                self.add_level(call, "code-quality");
                self.warn_configured_rules("code-quality");
            }
            "withCodingStyleLevel" => self.add_level(call, "coding-style"),
            "withPhpLevel" => self.add_level(call, "php-version-based"),
            "withImportNames" | "importNames" => {
                let position = if call.name == "importNames" { 2 } else { 4 };
                if let Some(value) = call.argument(position, "partialImports") {
                    match namespaces(value) {
                        Some(namespaces) => self.partial_imports = namespaces,
                        None => self.unreadable(call),
                    }
                }
                match call.argument(0, "importNames") {
                    None | Some(Value::Scalar(Json::Bool(true))) => {
                        self.import_names = Some(true);
                        self.warn(format!(
                            "{}() imports only the names rules add, names already in the files and unused imports stay",
                            call.name
                        ));
                    }
                    Some(Value::Scalar(Json::Bool(false))) => self.import_names = Some(false),
                    _ => self.unreadable(call),
                }
            }
            // read by rectorskip.rs
            "withSkip" | "skip" | "withSkipPath" => {
                if call.arguments.iter().any(|(_, value)| has_unreadable(value)) {
                    self.unreadable(call);
                }
            }
            // read by rectorconfigured.rs
            "withConfiguredRule" | "ruleWithConfiguration" => {}
            "withComposerBasedRule" => {
                let rule = match call.argument(0, "rectorClass") {
                    Some(Value::String(class_name)) => short_name(class_name),
                    _ => "the rule",
                };
                self.warn(format!(
                    "{}() is not supported, {rule} is not run with its configuration",
                    call.name
                ));
            }
            name if WITHOUT_EFFECT.contains(&name) || is_default(call) => {}
            name => self.warn(format!("{name}() is not supported")),
        }
        Ok(())
    }

    fn warn(&mut self, warning: String) {
        if !self.warnings.contains(&warning) {
            self.warnings.push(warning);
        }
    }

    fn unreadable(&mut self, call: &Call) {
        self.warn(format!(
            "{}() is not fully read, write its arguments as plain values",
            call.name
        ));
    }

    /// The items of the array argument, with a warning when some are not readable.
    fn strings(&mut self, call: &Call, name: &str, read: &dyn Fn(&Value) -> Option<String>) -> Vec<String> {
        let Some(Value::Array(items)) = call.argument(0, name) else {
            self.unreadable(call);
            return Vec::new();
        };
        let strings: Vec<String> = items.iter().filter_map(|(_, item)| read(item)).collect();
        if strings.len() < items.len() {
            self.unreadable(call);
        }
        strings
    }

    /// The parameters passed as true, in parameter order.
    fn flags<T: Copy>(&mut self, call: &Call, parameters: &[(&'static str, T)]) -> Vec<(&'static str, T)> {
        let is_known = |(index, (name, value)): (usize, &(Option<String>, Value))| {
            matches!(value, Value::Scalar(Json::Bool(_)))
                && match name {
                    Some(name) => parameters.iter().any(|(parameter, _)| parameter == name),
                    None => index < parameters.len(),
                }
        };
        if !call.arguments.iter().enumerate().all(is_known) {
            self.unreadable(call);
        }
        parameters
            .iter()
            .enumerate()
            .filter(|(index, (name, _))| call.argument(*index, name) == Some(&Value::Scalar(Json::Bool(true))))
            .map(|(_, parameter)| *parameter)
            .collect()
    }

    fn add_flagged_sets(&mut self, call: &Call, flags: Vec<(&'static str, &'static str)>) {
        for (name, constant) in flags {
            if constant.is_empty() {
                self.warn(format!(
                    "{}({name}: true) is deprecated in Rector and enables nothing",
                    call.name
                ));
            } else {
                self.add_set(constant);
            }
        }
    }

    /// Adds the set of a constant, e.g. `Rector\Set\ValueObject\SetList::DEAD_CODE`.
    fn add_set(&mut self, constant: &str) {
        let constant = short_name(constant);
        if let Some(version) = constant.strip_prefix("DowngradeLevelSetList::DOWN_TO_PHP_") {
            return self.add_downgrades(version);
        }
        if let Some((_, set_name)) = constant
            .strip_prefix("DowngradeSetList::PHP_")
            .and_then(|version| DOWNGRADES.iter().find(|(known, _)| *known == version))
        {
            return self.sets.push(set_name);
        }
        if constant.starts_with("LevelSetList::") {
            return self.warn(format!(
                "{constant} is deprecated and empty in Rector, use withPhpSets() instead"
            ));
        }
        match SET_CONSTANTS.iter().find(|(known, _)| *known == constant) {
            Some((_, "")) => self.warn(format!(
                "set {constant} is not run, it only configures rules, which is not supported"
            )),
            Some((_, set_name)) => self.sets.push(set_name),
            None => self.warn(format!("set {constant} is not supported")),
        }
    }

    /// Adds the downgrade sets of every version above the target.
    fn add_downgrades(&mut self, version: &str) {
        let sets = DOWNGRADES
            .iter()
            .filter(|(above, _)| *above > version)
            .map(|(_, set_name)| *set_name);
        self.sets.extend(sets);
    }

    fn add_level(&mut self, call: &Call, set_name: &'static str) {
        let Some(level) = call.argument(0, "level").and_then(integer) else {
            return self.unreadable(call);
        };
        let level = usize::try_from(level).unwrap_or(usize::MAX);
        let rules = level_rules(set_name);
        // the rules a set configures come after the last plain one
        if set_name == "php-version-based" && level >= rules.len() {
            self.warn_configured_rules(set_name);
        }
        self.rules.extend(
            rules
                .iter()
                .take(level.saturating_add(1))
                .map(|rule| format!(r"Rector\{rule}")),
        );
    }

    fn warn_configured_rules(&mut self, set_name: &str) {
        if let Some((_, rules)) = CONFIGURED_IN_SETS.iter().find(|(known, _)| *known == set_name) {
            self.warn(format!(
                "{set_name} configures rules that are not run, configuration is not supported: {rules}"
            ));
        }
    }

    /// Matches the selection with the rules of rustor, the PHP version and the installed packages.
    fn resolve(mut self) -> Result<RectorConfig, String> {
        let project_php = composer::min_php_version_with_source(&self.root);
        let project_php_version = project_php.map(|(version, _)| version);
        if self.php_sets == Some(None) && project_php_version.is_none() {
            return Err(
                "rector.php: withPhpSets() takes the PHP version of composer.json, add require.php or config.platform.php there".to_string(),
            );
        }
        if self.php_sets.is_some() {
            self.sets.push("php-polyfills");
        }
        let ceiling = self.php_sets.flatten();
        let mut php_version = self.php_version.or(project_php_version);
        let mut php_version_source = match self.php_version {
            Some(_) => Some("withPhpVersion() in rector.php"),
            None => project_php.map(|(_, source)| source),
        };
        if let Some(ceiling) = ceiling
            && php_version.is_none_or(|version| ceiling < version)
        {
            php_version = Some(ceiling);
            php_version_source = Some("withPhpSets() in rector.php");
        }

        let package_constraints = PackageConstraints::read(&self.root);
        let mut rules: Vec<&'static str> = Vec::new();
        let sets = std::mem::take(&mut self.sets);
        for set_name in sets {
            let set_rules = set::SETS
                .iter()
                .find(|(name, _)| *name == set_name)
                .map_or(&[][..], |(_, rules)| *rules);
            if set_rules.iter().any(|rule| package_constraints.allow(rule)) {
                self.warn_configured_rules(set_name);
            }
            rules.extend(set_rules);
        }
        let known_rules: Vec<&'static str> = set::all_rules(&ProjectCollector::default().finish())
            .iter()
            .map(|rule| rule.name())
            .collect();
        let ported = rectorskip::ported_ids();
        for class_name in std::mem::take(&mut self.rules) {
            let names = if class_name.starts_with(r"Rector\") {
                rectorskip::rule_names(&class_name, &known_rules, &ported)
            } else {
                Vec::new()
            };
            if names.is_empty() {
                self.warn(format!("rule {class_name} is not run, rustor has no port of it"));
            }
            rules.extend(names);
        }
        let selected = rules.len();
        rules.retain(|rule| package_constraints.allow(rule));
        if package_constraints.installed.is_none() && rules.len() < selected {
            self.warn(
                "rules bound to a package version are not run, vendor/composer/installed.json is missing".to_string(),
            );
        }
        let mut seen = HashSet::new();
        rules.retain(|rule| seen.insert(*rule));

        let required = composer::required_packages(&self.root);
        let polyfilled_rules = POLYFILLED_RULES
            .iter()
            .filter(|(rule, package)| {
                rules.contains(rule) && (ceiling.is_some() || required.iter().any(|name| name == package))
            })
            .map(|(rule, _)| rule.to_string())
            .collect();
        Ok(RectorConfig {
            file: PathBuf::new(),
            paths: self.paths.iter().flat_map(|path| expand_glob(path)).collect(),
            rules: rules.into_iter().map(str::to_string).collect(),
            polyfilled_rules,
            polyfilled_php_version: ceiling,
            php_version,
            php_version_source,
            import_names: self.import_names,
            partial_imports: self.partial_imports,
            skips: Skips::default(),
            warnings: self.warnings,
        })
    }
}

/// Rules that run only with some package versions installed.
pub struct PackageConstraints {
    /// Package and constraint per normalized rustor rule, all must hold.
    constraints: HashMap<String, Vec<(&'static str, &'static str)>>,
    installed: Option<HashMap<String, composer::Release>>,
}

impl PackageConstraints {
    fn read(root: &Path) -> Self {
        let ported = rectorskip::ported_ids();
        let mut constraints: HashMap<String, Vec<_>> = HashMap::new();
        for line in PACKAGE_CONSTRAINTS.lines().filter(|line| !line.starts_with('#')) {
            let mut fields = line.splitn(3, ' ');
            if let (Some(class_name), Some(package), Some(constraint)) = (fields.next(), fields.next(), fields.next()) {
                for rule in rectorskip::normalized_ids(class_name, &ported) {
                    constraints.entry(rule).or_default().push((package, constraint));
                }
            }
        }
        PackageConstraints {
            constraints,
            installed: composer::installed_packages(root),
        }
    }

    /// None without vendor/composer/installed.json, so nothing is known about the versions.
    pub fn with_installed_packages(root: &Path) -> Option<Self> {
        Some(Self::read(root)).filter(|constraints| constraints.installed.is_some())
    }

    pub fn allow(&self, rule: &str) -> bool {
        self.constraints.get(&normalize(rule)).is_none_or(|constraints| {
            constraints.iter().all(|(package, constraint)| {
                self.installed
                    .as_ref()
                    .and_then(|installed| installed.get(*package))
                    .is_some_and(|version| composer::satisfies(*version, constraint))
            })
        })
    }
}

/// The Rector classes of a level method, in level order.
fn level_rules(set_name: &str) -> Vec<&'static str> {
    LEVELS
        .lines()
        .filter_map(|line| line.split_once(' '))
        .filter(|(name, _)| *name == set_name)
        .map(|(_, rule)| rule)
        .collect()
}

fn integer(value: &Value) -> Option<u64> {
    match value {
        Value::Scalar(number) => number.as_u64(),
        _ => None,
    }
}

/// Reads `PhpVersion::PHP_82` or `80200`.
fn php_version(value: &Value) -> Option<Version> {
    match value {
        Value::Scalar(_) => integer(value)
            .filter(|id| *id >= 50000)
            .map(|id| Version::new(id / 10000, id / 100 % 100)),
        Value::Constant(class_name, name) if short_name(class_name) == "PhpVersion" => {
            let version = name.strip_prefix("PHP_")?;
            let (major, minor) = version.split_at_checked(1)?;
            match version {
                "10" => Some(Version::new(10, 0)),
                _ => Some(Version::new(major.parse().ok()?, minor.parse().ok()?)),
            }
        }
        _ => None,
    }
}

/// Whether an unsupported call only repeats the default of Rector.
fn is_default(call: &Call) -> bool {
    let first = call.arguments.first().map(|(_, value)| value);
    match call.name.as_str() {
        "withFluentCallNewLine"
        | "newLineOnFluentCall"
        | "withTreatClassesAsFinal"
        | "treatClassesAsFinal"
        | "removeUnusedImports" => first == Some(&Value::Scalar(Json::Bool(false))),
        "withTypeGuardedClasses"
        | "typeGuardedClasses"
        | "withAutoloadPaths"
        | "autoloadPaths"
        | "withBootstrapFiles"
        | "bootstrapFiles"
        | "withPHPStanConfigs"
        | "phpstanConfigs" => first == Some(&Value::Array(Vec::new())),
        "withFileExtensions" | "fileExtensions" => {
            first == Some(&Value::Array(vec![(None, Value::String("php".to_string()))]))
        }
        "withIndent" | "indent" => call
            .arguments
            .iter()
            .all(|(_, value)| *value == Value::String(" ".to_string()) || *value == Value::Scalar(4.into())),
        _ => false,
    }
}

fn has_unreadable(value: &Value) -> bool {
    match value {
        Value::Other | Value::Constant(..) | Value::Object(..) => true,
        Value::Array(items) => items
            .iter()
            .any(|(key, item)| key.as_ref().is_some_and(has_unreadable) || has_unreadable(item)),
        _ => false,
    }
}

/// The PHP files right in the root, hidden ones included, as `withRootFiles()` takes them.
fn root_files(root: &Path) -> Vec<String> {
    let walker = WalkBuilder::new(root)
        .hidden(false)
        .ignore(false)
        .require_git(false)
        .max_depth(Some(1))
        .sort_by_file_name(Ord::cmp)
        .build();
    walker
        .flatten()
        .filter(|entry| {
            let name = entry.file_name().to_string_lossy();
            entry.file_type().is_some_and(|file_type| file_type.is_file())
                && name.ends_with(".php")
                && name != ".phpstorm.meta.php"
        })
        .map(|entry| entry.path().to_string_lossy().into_owned())
        .collect()
}

/// The existing paths a pattern such as `/project/packages/*/src` matches, else the path itself.
fn expand_glob(path: &str) -> Vec<PathBuf> {
    if !path.contains('*') {
        return vec![PathBuf::from(path)];
    }
    let mut found = vec![PathBuf::from(if path.starts_with('/') { "/" } else { "" })];
    for part in path.split('/').filter(|part| !part.is_empty()) {
        if !part.contains('*') {
            found = found.into_iter().map(|directory| directory.join(part)).collect();
            continue;
        }
        let mut matched = Vec::new();
        for directory in found {
            let listed = if directory.as_os_str().is_empty() {
                Path::new(".")
            } else {
                &directory
            };
            for entry in fs::read_dir(listed).into_iter().flatten().flatten() {
                let name = entry.file_name();
                let bytes = name.as_encoded_bytes();
                if (part.starts_with('.') || !bytes.starts_with(b".")) && fnmatch(part.as_bytes(), bytes) {
                    matched.push(directory.join(&name));
                }
            }
        }
        matched.sort();
        found = matched;
    }
    found.retain(|path| path.exists());
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A project directory, removed at the end of the test.
    struct Project(PathBuf);

    impl Project {
        fn new(name: &str, files: &[(&str, &str)]) -> Self {
            let root = std::env::temp_dir().join(format!("rustor-config-{name}-{}", std::process::id()));
            for (file, content) in files {
                let file = root.join(file);
                fs::create_dir_all(file.parent().expect("parent")).expect("create directory");
                fs::write(file, content).expect("write file");
            }
            Project(root)
        }

        fn read(&self) -> Result<RectorConfig, String> {
            read_file(&self.0.join("rector.php"), &self.0)
        }
    }

    impl Drop for Project {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const COMPOSER: &str = r#"{"require": {"php": ">=8.2"}}"#;

    /// Reads `RectorConfig::configure()` followed by the calls, in a PHP 8.2 project.
    fn configure(name: &str, calls: &str) -> Result<RectorConfig, String> {
        let source = format!(
            "<?php
use Rector\\Config\\RectorConfig;
use Rector\\DeadCode\\Rector\\Assign\\RemoveUnusedVariableAssignRector;
use Rector\\DowngradePhp81\\SomeRector;
use Rector\\PHPUnit\\Set\\PHPUnitSetList;
use Rector\\Set\\ValueObject\\{{DowngradeLevelSetList, LevelSetList, SetList}};
use Rector\\Symfony\\Set\\SymfonySetList;
use Rector\\ValueObject\\PhpVersion;

return RectorConfig::configure(){calls};
"
        );
        Project::new(name, &[("rector.php", &source), ("composer.json", COMPOSER)]).read()
    }

    fn set_rules(names: &[&str]) -> Vec<String> {
        let mut rules: Vec<String> = Vec::new();
        for name in names {
            let (_, set_rules) = set::SETS.iter().find(|(known, _)| known == name).expect("known set");
            for rule in *set_rules {
                if !rules.iter().any(|known| known == rule) {
                    rules.push(rule.to_string());
                }
            }
        }
        rules
    }

    #[test]
    fn reads_paths() {
        let project = Project::new(
            "paths",
            &[
                (
                    "rector.php",
                    "<?php
$paths = [__DIR__ . '/src', __DIR__ . '/packages/*/src'];
return \\Rector\\Config\\RectorConfig::configure()->withPaths($paths)->withRootFiles();",
                ),
                (".gitignore", "ignored.php"),
                (".hidden.php", ""),
                ("ignored.php", ""),
                ("src/A.php", ""),
                ("packages/a/src/A.php", ""),
                ("packages/b/src/B.php", ""),
                ("packages/c/tests/C.php", ""),
            ],
        );
        let config = project.read().expect("reads");
        assert_eq!(
            config.paths,
            ["src", "packages/a/src", "packages/b/src", ".hidden.php", "rector.php"].map(PathBuf::from)
        );
        assert_eq!(config.warnings, Vec::<String>::new());
    }

    #[test]
    fn reads_rules() {
        let config = configure(
            "rules",
            "->withRules([RemoveUnusedVariableAssignRector::class, \\App\\Rector\\RemoveDeadLoopRector::class])",
        )
        .expect("reads");
        assert_eq!(config.rules, ["remove-unused-variable-assign"]);
        assert_eq!(
            config.warnings,
            [r"rule App\Rector\RemoveDeadLoopRector is not run, rustor has no port of it"]
        );
    }

    #[test]
    fn reads_sets() {
        let config = configure(
            "sets",
            "->withSets([SetList::DEAD_CODE, PHPUnitSetList::PHPUNIT_NARROW_ASSERTS])
            ->withSets([LevelSetList::UP_TO_PHP_82, SymfonySetList::ANNOTATIONS_TO_ATTRIBUTES, \\App\\SetList::OWN])",
        )
        .expect("reads");
        assert_eq!(config.rules, set_rules(&["dead-code", "phpunit-narrow-asserts"]));
        assert_eq!(
            config.warnings,
            [
                "LevelSetList::UP_TO_PHP_82 is deprecated and empty in Rector, use withPhpSets() instead",
                "set SymfonySetList::ANNOTATIONS_TO_ATTRIBUTES is not run, it only configures rules, \
                 which is not supported",
                "set SetList::OWN is not supported",
            ]
        );
    }

    #[test]
    fn reads_partial_imports() {
        let config = configure(
            "partial-imports",
            "->withImportNames(partialImports: ['PhpParser\\Node', '\\\\Doctrine\\\\ORM'])",
        )
        .expect("reads");
        assert_eq!(config.import_names, Some(true));
        assert_eq!(config.partial_imports, ["PhpParser\\Node", "Doctrine\\ORM"]);

        let config = configure("partial-unread", "->withImportNames(partialImports: namespaces())").expect("reads");
        assert!(config.partial_imports.is_empty());
        assert!(config.warnings.iter().any(|warning| warning.contains("not fully read")));
    }

    #[test]
    fn reads_prepared_sets_by_name_and_position() {
        let named = configure(
            "prepared-named",
            "->withPreparedSets(codingStyle: true, deadCode: true)",
        )
        .expect("reads");
        assert_eq!(named.rules, set_rules(&["dead-code", "coding-style"]));
        let positional = configure("prepared-positional", "->withPreparedSets(true, false, true)").expect("reads");
        assert_eq!(positional.rules, named.rules);

        let deprecated = configure(
            "prepared-deprecated",
            "->withPreparedSets(privatization: true, naming: true)",
        );
        assert_eq!(
            deprecated.expect("reads").warnings,
            ["withPreparedSets(naming: true) is deprecated in Rector and enables nothing"]
        );
    }

    #[test]
    fn warns_about_rules_a_set_configures() {
        let config = configure("configured-in-set", "->withPreparedSets(codeQuality: true)").expect("reads");
        assert_eq!(
            config.warnings,
            ["code-quality configures rules that are not run, configuration is not supported: RenameFunctionRector"]
        );
    }

    #[test]
    fn reads_php_sets() {
        let from_composer = configure("php-sets", "->withPhpSets()").expect("reads");
        assert_eq!(from_composer.rules, set_rules(&["php-version-based", "php-polyfills"]));
        assert_eq!(from_composer.php_version, Some(Version::new(8, 2)));
        assert_eq!(from_composer.polyfilled_rules, Vec::<String>::new());

        // a picked version lowers the version of every rule, and raises the polyfilled ones
        let lower = configure("php-sets-lower", "->withPhpSets(php80: true)").expect("reads");
        assert_eq!(lower.php_version, Some(Version::new(8, 0)));
        let higher = configure("php-sets-higher", "->withPhpSets(php84: true)").expect("reads");
        assert_eq!(higher.php_version, Some(Version::new(8, 2)));
        assert_eq!(higher.polyfilled_php_version, Some(Version::new(8, 4)));
        assert_eq!(higher.polyfilled_rules.len(), POLYFILLED_RULES.len());

        assert!(configure("php-sets-two", "->withPhpSets(php80: true, php81: true)").is_err());
        let without_composer = Project::new(
            "php-sets-no-composer",
            &[(
                "rector.php",
                "<?php return \\Rector\\Config\\RectorConfig::configure()->withPhpSets();",
            )],
        );
        assert!(without_composer.read().is_err());
    }

    #[test]
    fn raises_rules_of_required_polyfills() {
        let project = Project::new(
            "polyfills",
            &[
                (
                    "rector.php",
                    "<?php return \\Rector\\Config\\RectorConfig::configure()->withPhpSets();",
                ),
                (
                    "composer.json",
                    r#"{"require": {"php": "^8.1", "symfony/polyfill-php83": "^1.0"}}"#,
                ),
            ],
        );
        let config = project.read().expect("reads");
        assert_eq!(config.polyfilled_rules, ["json-validate"]);
        assert_eq!(config.polyfilled_php_version, None);
    }

    #[test]
    fn reads_attributes_sets() {
        let project = |name, calls: &str| {
            Project::new(
                name,
                &[
                    (
                        "rector.php",
                        &format!("<?php return \\Rector\\Config\\RectorConfig::configure(){calls};"),
                    ),
                    ("composer.json", COMPOSER),
                    (
                        "vendor/composer/installed.json",
                        r#"{"packages": [{"name": "phpunit/phpunit", "version_normalized": "11.5.2.0"}]}"#,
                    ),
                ],
            )
            .read()
            .expect("reads")
        };
        let picked = project("attributes-picked", "->withAttributesSets(phpunit: true)");
        assert!(picked.rules.contains(&"covers-annotation-to-attribute".to_string()));
        assert_eq!(picked.warnings.len(), 1);
        let all = project("attributes-all", "->withAttributesSets()");
        assert_eq!(all.rules, picked.rules);
        assert_eq!(all.warnings.len(), 9);
        assert_eq!(
            project("attributes-flag", "->withAttributesSets(all: true)").rules,
            all.rules
        );
    }

    #[test]
    fn reads_downgrade_sets() {
        let expected = set_rules(&[
            "downgrade-php86",
            "downgrade-php85",
            "downgrade-php84",
            "downgrade-php83",
        ]);
        let picked = configure("downgrade", "->withDowngradeSets(php82: true)").expect("reads");
        assert_eq!(picked.rules, expected);
        let constant = configure("downgrade-set", "->withSets([DowngradeLevelSetList::DOWN_TO_PHP_82])");
        assert_eq!(constant.expect("reads").rules, expected);
        assert!(configure("downgrade-none", "->withDowngradeSets()").is_err());
    }

    #[test]
    fn takes_composer_based_rules_of_installed_versions() {
        let read = |name: &str, composer: &str, calls: &str| {
            Project::new(
                name,
                &[
                    (
                        "rector.php",
                        &format!("<?php return \\Rector\\Config\\RectorConfig::configure(){calls};"),
                    ),
                    ("composer.json", composer),
                    (
                        "vendor/composer/installed.json",
                        r#"{"packages": [
                            {"name": "phpunit/phpunit", "version_normalized": "9.6.0.0"},
                            {"name": "twig/twig", "version_normalized": "dev-main"}
                        ]}"#,
                    ),
                ],
            )
            .read()
            .expect("reads")
            .rules
        };
        let installed = read("composer-based", COMPOSER, "->withComposerBased()");
        assert!(installed.contains(&"assert-regexp".to_string()));
        assert!(!installed.contains(&"static-data-provider-class-method".to_string()));
        assert!(!installed.contains(&"twig-simple-function-and-filter".to_string()));
        assert_eq!(
            read("composer-based-phpunit", COMPOSER, "->withComposerBased(phpunit: true)"),
            installed
        );

        // a library counts with the lowest version it allows
        let library = r#"{"type": "library", "require-dev": {"phpunit/phpunit": "^8.5 || ^9.0"}}"#;
        let lowest = read("composer-based-library", library, "->withComposerBased(phpunit: true)");
        assert!(!lowest.contains(&"assert-regexp".to_string()));
        assert!(lowest.contains(&"specific-assert-contains".to_string()));
    }

    #[test]
    fn warns_about_package_rules_without_vendor() {
        let config = configure("no-vendor", "->withComposerBased(phpunit: true)").expect("reads");
        // bound to no package version, as in Rector
        assert_eq!(config.rules, ["data-provider-annotation-to-codeception-attribute"]);
        assert_eq!(
            config.warnings,
            [
                "phpunit-composer-based configures rules that are not run, configuration is not supported: \
                 AddParamTypeDeclarationRector, AddReturnTypeDeclarationRector, AnnotationToAttributeRector, \
                 AnnotationWithValueToAttributeRector, RenameClassRector, RenameMethodRector",
                "rules bound to a package version are not run, vendor/composer/installed.json is missing",
            ]
        );
    }

    #[test]
    fn reads_php_version() {
        for (name, version) in [("php-version", "PhpVersion::PHP_74"), ("php-version-id", "70400")] {
            let calls = format!("->withPhpVersion({version})->withPreparedSets(deadCode: true)");
            let config = configure(name, &calls).expect("reads");
            assert_eq!(config.php_version, Some(Version::new(7, 4)));
        }
    }

    #[test]
    fn reads_levels() {
        for (method, set_name) in [
            ("withTypeCoverageLevel", "type-declaration"),
            ("withTypeCoverageDocblockLevel", "type-declaration-docblocks"),
            ("withDeadCodeLevel", "dead-code"),
            ("withCodeQualityLevel", "code-quality"),
            ("withCodingStyleLevel", "coding-style"),
            ("withPhpLevel", "php-version-based"),
        ] {
            let mut all = configure(method, &format!("->{method}(500)")).expect("reads").rules;
            let mut expected: Vec<String> = set_rules(&[set_name]);
            let package_constraints = PackageConstraints::read(Path::new("/nowhere"));
            expected.retain(|rule| package_constraints.allow(rule));
            all.sort();
            expected.sort();
            assert_eq!(all, expected, "{method}");
        }
        // level 0 is the first rule
        let config = configure("level", "->withDeadCodeLevel(1)").expect("reads");
        assert_eq!(
            config.rules,
            ["remove-unused-foreach-key", "remove-duplicated-array-key"]
        );
    }

    #[test]
    fn reads_import_names() {
        let read = |name, calls| configure(name, calls).expect("reads").import_names;
        assert_eq!(read("import", "->withImportNames()"), Some(true));
        assert_eq!(
            read("import-partial", "->withImportNames(removeUnusedImports: false)"),
            Some(true)
        );
        assert_eq!(read("import-off", "->withImportNames(importNames: false)"), Some(false));
        assert_eq!(read("import-unset", ""), None);
    }

    #[test]
    fn warns_about_unsupported_calls_only() {
        let config = configure(
            "unsupported",
            "->withParallel()
            ->withCache('/tmp/rector')
            ->withFileExtensions(['php'])
            ->withIndent(' ', 4)
            ->withTreatClassesAsFinal()
            ->withConfiguredRule(RemoveUnusedVariableAssignRector::class, ['a'])
            ->withSkip([SomeRector::class => null, getcwd() . '/src'])
            ->withRules(DeadCodeLevel::RULES)
            ->withPreparedSets(deadCode: $flag)",
        )
        .expect("reads");
        assert_eq!(
            config.warnings,
            [
                "withTreatClassesAsFinal() is not supported",
                "withSkip() is not fully read, write its arguments as plain values",
                "withRules() is not fully read, write its arguments as plain values",
                "withPreparedSets() is not fully read, write its arguments as plain values",
            ]
        );
    }

    #[test]
    fn reads_closure_config() {
        let project = Project::new(
            "closure",
            &[(
                "rector.php",
                "<?php
use Rector\\Config\\RectorConfig;
use Rector\\Set\\ValueObject\\SetList;

return static function (RectorConfig $rectorConfig): void {
    $rectorConfig->paths([__DIR__ . '/src']);
    $rectorConfig->sets([SetList::PRIVATIZATION]);
    $rectorConfig->rule(Rector\\DeadCode\\Rector\\For_\\RemoveDeadLoopRector::class);
    $rectorConfig->phpVersion(80100);
    $rectorConfig->importNames();
    $rectorConfig->parallel();
    $rectorConfig->import(__DIR__ . '/other.php');
    $finder->in('src');
};",
            )],
        );
        let config = project.read().expect("reads");
        assert_eq!(config.paths, [PathBuf::from("src")]);
        assert_eq!(config.rules.len(), set_rules(&["privatization"]).len() + 1);
        assert_eq!(config.rules.last().map(String::as_str), Some("remove-dead-loop"));
        assert_eq!(config.php_version, Some(Version::new(8, 1)));
        assert_eq!(config.import_names, Some(true));
        assert_eq!(
            config.warnings.last().map(String::as_str),
            Some("import() is not supported")
        );
    }

    #[test]
    fn reads_calls_on_a_variable_and_warns_about_conditional_ones() {
        let project = Project::new(
            "variable",
            &[(
                "rector.php",
                "<?php
use Rector\\Config\\RectorConfig;

$paths = ['src'];
$paths[] = getenv('EXTRA');
$config = RectorConfig::configure()->withDeadCodeLevel(0);
if (PHP_VERSION_ID > 80200) {
    $config->withCodingStyleLevel(0)->withParallel();
}
$config->withPaths($paths);

return $config;",
            )],
        );
        let config = project.read().expect("reads");
        assert_eq!(config.rules, ["remove-unused-foreach-key"]);
        assert_eq!(
            config.warnings,
            [
                "withCodingStyleLevel() inside if is not read",
                "withPaths() is not fully read, write its arguments as plain values",
            ]
        );
    }

    #[test]
    fn finds_the_config_of_the_working_directory_first() {
        let project = Project::new(
            "find",
            &[
                ("rector.dist.php", ""),
                ("app/rector.php", ""),
                ("app/composer.json", "{}"),
            ],
        );
        let app = project.0.join("app");
        assert_eq!(
            find(&project.0, std::slice::from_ref(&app)),
            Some(project.0.join("rector.dist.php"))
        );
        assert!(find(&project.0.join("nowhere"), &[app]).is_some_and(|file| file.ends_with("app/rector.php")));
        assert_eq!(find(&project.0.join("nowhere"), &[]), None);
    }
}
