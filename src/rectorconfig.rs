//! Reads what a project's rector.php runs - paths, rules, sets, levels, PHP version and imports - so plain
//! `rustor run` does what `vendor/bin/rector process` does. The config is not run, only read, see rectorphp.rs.
//! A call that changes the result and is not supported gives a warning.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ignore::WalkBuilder;
use php_parser::version::Version;
use serde_json::Value as Json;

use rustor_base::rule::internal::fnmatch::fnmatch;
use rustor_base::servicemap::ServiceMap;

use crate::composer;
use crate::importnames;
use crate::rectorphp::{self, Call, ConfiguredCall, Value};
use crate::rectorskip::{self, Skips, normalize, short_name};
use crate::registry::ProjectCollector;
use crate::rule::fixture;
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
    ("SetList::CARBON_COMPOSER_BASED", "carbon-composer-based"),
    ("SetList::PHP_VERSION_BASED_SET", "php-version-based"),
    ("SetList::BEHAT_ANNOTATIONS_TO_ATTRIBUTES", ""),
    ("SetList::BEHAT_COMPOSER_BASED", ""),
    ("PHPUnitSetList::PHPUNIT_MOCK_TO_STUB", "phpunit-mock-to-stub"),
    ("PHPUnitSetList::PHPUNIT_CODE_QUALITY", "phpunit-code-quality"),
    ("PHPUnitSetList::PHPUNIT_NARROW_ASSERTS", "phpunit-narrow-asserts"),
    ("PHPUnitSetList::ANNOTATIONS_TO_ATTRIBUTES", "annotations-to-attributes"),
    ("PHPUnitSetList::COMPOSER_BASED", "phpunit-composer-based"),
    ("CodeceptionSetList::COMPOSER_BASED", "codeception-composer-based"),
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
    (
        "DoctrineSetList::ANNOTATIONS_TO_ATTRIBUTES",
        "doctrine-annotations-to-attributes",
    ),
    ("DoctrineSetList::GEDMO_ANNOTATIONS_TO_ATTRIBUTES", ""),
    ("DoctrineSetList::MONGODB_ANNOTATIONS_TO_ATTRIBUTES", ""),
    ("PestSetList::COMPOSER_BASED", "pest-composer-based"),
    ("PestSetList::PEST_CODE_QUALITY", "pest-code-quality"),
    ("PestSetList::PEST_ASSERT_TO_EXPECT", "pest-assert-to-expect"),
    ("PestSetList::PEST_USES_TO_EXTEND", "pest-uses-to-extend"),
];

/// The Rector sets that configure rules rustor runs, with their config files, each read as a rector.php. A set
/// another one loads comes first, as Rector registers it.
pub(crate) const CONFIGURING_SETS: &[(&str, &[&str])] = &[
    (
        "annotations-to-attributes",
        &[include_str!("../scripts/rector-sets/annotations-to-attributes.php")],
    ),
    (
        "doctrine-annotations-to-attributes",
        &[include_str!(
            "../scripts/rector-sets/doctrine-annotations-to-attributes.php"
        )],
    ),
    (
        "doctrine-composer-based",
        &[include_str!("../scripts/rector-sets/doctrine-composer-based.php")],
    ),
    (
        "php-version-based",
        &[include_str!("../scripts/rector-sets/php-version-based.php")],
    ),
    (
        "phpunit-composer-based",
        &[
            include_str!("../scripts/rector-sets/annotations-to-attributes.php"),
            include_str!("../scripts/rector-sets/phpunit-composer-based.php"),
        ],
    ),
    (
        "symfony-composer-based",
        &[include_str!("../scripts/rector-sets/symfony-composer-based.php")],
    ),
    (
        "twig-composer-based",
        &[include_str!("../scripts/rector-sets/twig-composer-based.php")],
    ),
];

/// The rules the sets configure, for the PHP version and the installed package versions. A rule bound to a package is
/// left out when no version is known, as its change may not exist there yet.
pub(crate) fn configured_by_sets(
    set_names: &[String],
    root: &Path,
    php_version: Option<Version>,
) -> Vec<ConfiguredCall> {
    let mut configured = Vec::new();
    let mut read_sources: Vec<&str> = Vec::new();
    for (_, sources) in CONFIGURING_SETS
        .iter()
        .filter(|(name, _)| set_names.iter().any(|set_name| set_name == name))
    {
        // once, also when two sets load the file
        for source in *sources {
            if !read_sources.contains(source) {
                configured.extend(rectorphp::parse_source(source.as_bytes(), root).configured);
                read_sources.push(source);
            }
        }
    }
    retain_for_versions(&mut configured, &PackageConstraints::read(root), php_version);
    configured
}

/// Keeps the configured rules the installed packages and the PHP version allow.
fn retain_for_versions(
    configured: &mut Vec<ConfiguredCall>,
    package_constraints: &PackageConstraints,
    php_version: Option<Version>,
) {
    let php_id = php_version.map(|version| version.major * 10000 + version.minor * 100);
    configured.retain(|call| {
        call.package
            .as_ref()
            .is_none_or(|(package, constraint)| package_constraints.installs(package, constraint))
            && call
                .php_version
                .is_none_or(|id| php_id.is_none_or(|target| id <= target))
    });
}

/// The set files of Rector extensions, from the package directory, with their set constants.
const SET_FILES: &[(&str, &str)] = &[
    (
        "rector-doctrine/config/sets/composer-based.php",
        "DoctrineSetList::COMPOSER_BASED",
    ),
    (
        "rector-doctrine/config/sets/attributes/doctrine.php",
        "DoctrineSetList::ANNOTATIONS_TO_ATTRIBUTES",
    ),
    (
        "rector-doctrine/config/sets/typed-collections.php",
        "DoctrineSetList::TYPED_COLLECTIONS",
    ),
    (
        "rector-doctrine/config/sets/typed-collections-docblocks.php",
        "DoctrineSetList::TYPED_COLLECTIONS_DOCBLOCKS",
    ),
    (
        "rector-doctrine/config/sets/doctrine-code-quality.php",
        "DoctrineSetList::DOCTRINE_CODE_QUALITY",
    ),
    (
        "rector-pest/config/sets/composer-based.php",
        "PestSetList::COMPOSER_BASED",
    ),
    (
        "rector-pest/config/sets/pest-code-quality.php",
        "PestSetList::PEST_CODE_QUALITY",
    ),
    (
        "rector-pest/config/sets/pest-assert-to-expect.php",
        "PestSetList::PEST_ASSERT_TO_EXPECT",
    ),
    (
        "rector-pest/config/sets/pest-uses-to-extend.php",
        "PestSetList::PEST_USES_TO_EXTEND",
    ),
    (
        "rector-phpunit/config/sets/composer-based.php",
        "PHPUnitSetList::COMPOSER_BASED",
    ),
    (
        "rector-symfony/config/sets/symfony/composer-based.php",
        "SymfonySetList::COMPOSER_BASED",
    ),
    (
        "rector-symfony/config/sets/twig/composer-based.php",
        "TwigSetList::COMPOSER_BASED",
    ),
];

/// The set constant of a set file path, e.g. `vendor/rector/rector-doctrine/config/sets/typed-collections.php`.
pub(crate) fn set_constant_of_file(path: &str) -> Option<&'static str> {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    let path = parts.join("/");
    SET_FILES
        .iter()
        .find(|(file, _)| path == *file || path.ends_with(&format!("/{file}")))
        .map(|(_, constant)| *constant)
}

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
    ("behat", "SetList::BEHAT_COMPOSER_BASED"),
    ("codeception", "CodeceptionSetList::COMPOSER_BASED"),
    ("livewire", "LivewireSetList::COMPOSER_BASED"),
    ("carbon", "SetList::CARBON_COMPOSER_BASED"),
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
pub(crate) const WITHOUT_EFFECT: &[&str] = &[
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
    /// The Rector rules, short class names, a rustor rule only `withRules()` picks, so it runs only their parts.
    pub rector_rules: Vec<(String, Vec<String>)>,
    /// The rules of those that run at another PHP version, as a polyfill package or `withPhpSets()` lets them.
    pub polyfilled_rules: Vec<String>,
    pub polyfilled_php_version: Option<Version>,
    pub php_version: Option<Version>,
    /// The config call the PHP version comes from, none for composer.json.
    pub php_version_source: Option<&'static str>,
    pub import_names: Option<bool>,
    /// The namespaces to import instead of their classes.
    pub partial_imports: Vec<String>,
    /// Whether a class without a namespace is imported too, true unless set.
    pub import_short_classes: Option<bool>,
    /// Whether names in docblocks are imported, true unless set.
    pub import_doc_block_names: Option<bool>,
    pub remove_unused_imports: bool,
    pub skips: Skips,
    /// The configured rules, read by rectorconfigured.rs.
    pub(crate) configured: Vec<ConfiguredCall>,
    /// The dumped container of `withSymfonyContainerXml()`.
    pub symfony_container_xml: Option<PathBuf>,
    /// The classes of `withTypeGuardedClasses()`, whose signatures the type rules keep.
    pub type_guarded_classes: Vec<String>,
    /// The services of that container, None when it is missing or does not parse.
    pub service_map: Option<Arc<ServiceMap>>,
    /// `withTreatClassesAsFinal()`: every class that is not abstract counts as final.
    pub treat_classes_as_final: bool,
    /// Rules were picked, but every one needs a package version the project does not have.
    pub only_version_bound: bool,
    /// The config registers no rule and no set at all, and all of it is read.
    pub registers_no_rule: bool,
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
    let rector_php = rectorphp::parse_source(&source, root);
    if rector_php.has_errors {
        return Err(format!("{} does not parse", file.display()));
    }
    let mut selection = Selection {
        root: root.to_path_buf(),
        warnings: rector_php.warnings.clone(),
        ..Selection::default()
    };
    for call in &rector_php.calls {
        selection.apply(call)?;
    }
    let loading_warning = rector_php.loading_warning();
    let type_guarded_classes = rector_php.type_guarded_classes();
    let mut config = selection.resolve(rector_php.configured)?;
    config.file = file.to_path_buf();
    config.registers_no_rule &= loading_warning.is_none();
    config.warnings.extend(loading_warning);
    config.type_guarded_classes = type_guarded_classes;
    config.skips = rector_php.skips;
    if let Some(container) = &config.symfony_container_xml {
        match ServiceMap::load(container) {
            Ok(service_map) => config.service_map = Some(Arc::new(service_map)),
            Err(error) => config
                .warnings
                .push(format!("{error}, Symfony rules run without its services")),
        }
    }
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
    /// The packages of `polyfillPackages()`, read instead of composer.json.
    polyfill_packages: Option<Vec<String>>,
    import_names: Option<bool>,
    partial_imports: Vec<String>,
    import_short_classes: Option<bool>,
    import_doc_block_names: Option<bool>,
    remove_unused_imports: bool,
    symfony_container_xml: Option<PathBuf>,
    treat_classes_as_final: bool,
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
                self.paths = self.strings(call, "paths", &string);
            }
            "withRootFiles" => self.paths.extend(root_files(&self.root)),
            "withRules" | "rules" => {
                let rules = self.strings(call, "rules", &string);
                self.rules.extend(rules);
            }
            "rule" => match call.argument(0, "rectorClass") {
                Some(Value::String(class_name)) => self.rules.push(class_name.clone()),
                _ => self.unreadable(call),
            },
            "withSets" | "sets" => {
                let sets = self.strings(call, "sets", &|value| match value {
                    Value::Constant(class_name, name) => Some(format!("{class_name}::{name}")),
                    Value::String(path) => set_constant_of_file(path).map(str::to_string),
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
                        "behat" => !installed.contains_key("behat/behat"),
                        "livewire" => !installed.contains_key("livewire/livewire"),
                        name => name == "netteUtils",
                    };
                    if !is_unsupported_and_unused {
                        self.add_set(constant);
                    }
                }
            }
            "withComposerBased" => {
                let flags = self.flags(call, COMPOSER_BASED_SETS);
                let has = |wanted: &str| flags.iter().any(|(name, _)| *name == wanted);
                // Laravel always installs Carbon
                let adds_carbon = has("laravel") && !has("carbon");
                self.add_flagged_sets(call, flags);
                if adds_carbon {
                    self.add_set("SetList::CARBON_COMPOSER_BASED");
                }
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
            "polyfillPackages" => {
                let Some(Value::Array(packages)) = call.argument(0, "polyfillPackages") else {
                    self.unreadable(call);
                    return Ok(());
                };
                self.polyfill_packages = Some(
                    packages
                        .iter()
                        .filter_map(|(_, package)| polyfill_package(package))
                        .collect(),
                );
            }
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
                self.import_doc_block_names = self
                    .flag(call, 1, "importDocBlockNames")
                    .or(self.import_doc_block_names);
                if call.name == "withImportNames" {
                    // the builder sets every option, removing unused imports by default
                    self.import_short_classes = Some(self.flag(call, 2, "importShortClasses").unwrap_or(true));
                    self.remove_unused_imports = self.flag(call, 3, "removeUnusedImports").unwrap_or(true);
                }
                self.import_names = Some(self.flag(call, 0, "importNames").unwrap_or(true));
            }
            "importShortClasses" => {
                self.import_short_classes = Some(self.flag(call, 0, "importShortClasses").unwrap_or(true));
            }
            "removeUnusedImports" => {
                self.remove_unused_imports = self.flag(call, 0, "removeUnusedImports").unwrap_or(true);
            }
            "withSymfonyContainerXml" | "symfonyContainerXml" => {
                let parameter = if call.name == "symfonyContainerXml" {
                    "filePath"
                } else {
                    "symfonyContainerXmlFile"
                };
                match call.argument(0, parameter) {
                    Some(Value::String(file)) if file.ends_with(".xml") || call.name == "symfonyContainerXml" => {
                        self.symfony_container_xml = Some(PathBuf::from(file));
                    }
                    Some(Value::String(file)) => {
                        return Err(format!(
                            "rector.php: the dumped Symfony container must have \"xml\" suffix, \"{file}\" given"
                        ));
                    }
                    _ => self.unreadable(call),
                }
            }
            "withTreatClassesAsFinal" => {
                self.treat_classes_as_final = self.flag(call, 0, "isTreatClassesAsFinal").unwrap_or(true);
            }
            "treatClassesAsFinal" => {
                self.treat_classes_as_final = self.flag(call, 0, "treatClassesAsFinal").unwrap_or(true);
            }
            // read by rectorphp.rs, here only the warning
            "withSkip" | "skip" | "withSkipPath" => {
                if call.arguments.iter().any(|(_, value)| has_unreadable(value)) {
                    self.unreadable(call);
                }
            }
            // read by rectorconfigured.rs
            "withConfiguredRule"
            | "ruleWithConfiguration"
            | "withComposerBasedRule"
            | "ruleWithConfigurationComposerVersionBound" => {}
            // read by rectorphp.rs, here only the warning
            "withTypeGuardedClasses" | "typeGuardedClasses" => {
                let parameter = if call.name == "typeGuardedClasses" {
                    "classes"
                } else {
                    "typeGuardedClasses"
                };
                self.strings(call, parameter, &string);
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

    /// The bool argument, None when it is not given or not readable, with a warning then.
    fn flag(&mut self, call: &Call, position: usize, name: &str) -> Option<bool> {
        match call.argument(position, name)? {
            Value::Scalar(Json::Bool(flag)) => Some(*flag),
            _ => {
                self.unreadable(call);
                None
            }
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

    /// Matches the selection with the rules of rustor, the PHP version and the installed packages. The configured
    /// rules of rector.php come after the ones of its sets.
    fn resolve(mut self, configured_in_file: Vec<ConfiguredCall>) -> Result<RectorConfig, String> {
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

        // with a warning, the config may register rules in a way that is not read
        let registers_no_rule =
            self.rules.is_empty() && self.sets.is_empty() && configured_in_file.is_empty() && self.warnings.is_empty();
        let package_constraints = PackageConstraints::read(&self.root);
        let mut configured = Vec::new();
        let mut rules: Vec<&'static str> = Vec::new();
        let sets = std::mem::take(&mut self.sets);
        let mut read_sources: Vec<&str> = Vec::new();
        for set_name in sets {
            let set_rules = set::SETS
                .iter()
                .find(|(name, _)| *name == set_name)
                .map_or(&[][..], |(_, rules)| *rules);
            match CONFIGURING_SETS.iter().find(|(name, _)| *name == set_name) {
                Some((_, sources)) => {
                    // once, also when two sets load the file
                    for source in *sources {
                        if !read_sources.contains(source) {
                            configured.extend(rectorphp::parse_source(source.as_bytes(), &self.root).configured);
                            read_sources.push(source);
                        }
                    }
                }
                None if set_rules.iter().any(|rule| package_constraints.allow(rule)) => {
                    self.warn_configured_rules(set_name);
                }
                None => {}
            }
            rules.extend(set_rules);
        }
        let known_rules: Vec<&'static str> = set::all_rules(&ProjectCollector::default().finish())
            .iter()
            .map(|rule| rule.name())
            .collect();
        let ported = rectorskip::ported_ids();
        let mut rector_rules: Vec<(String, Vec<String>)> = Vec::new();
        for class_name in std::mem::take(&mut self.rules) {
            let names = if let Some(name) = fixture::rule_name(&class_name) {
                vec![name]
            } else if class_name.starts_with(r"Rector\") {
                rectorskip::rule_names(&class_name, &known_rules, &ported)
            } else {
                Vec::new()
            };
            if names.is_empty() {
                self.warn(format!("rule {class_name} is not run, rustor has no port of it"));
            }
            for name in &names {
                // a rule of a set runs whole
                if rules.contains(name) && !rector_rules.iter().any(|(rule, _)| rule == name) {
                    continue;
                }
                let short = short_name(&class_name).to_string();
                match rector_rules.iter_mut().find(|(rule, _)| rule == name) {
                    Some((_, classes)) => classes.push(short),
                    None => rector_rules.push((name.to_string(), vec![short])),
                }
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
        let only_version_bound = selected > 0 && rules.is_empty();
        configured.extend(configured_in_file);
        // the version picked in withPhpSets() is the target of its rules, even above the one of the project
        retain_for_versions(&mut configured, &package_constraints, ceiling.or(php_version));
        let mut seen = HashSet::new();
        rules.retain(|rule| seen.insert(*rule));

        let required = self
            .polyfill_packages
            .take()
            .unwrap_or_else(|| composer::required_packages(&self.root));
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
            rector_rules,
            polyfilled_rules,
            polyfilled_php_version: ceiling,
            php_version,
            php_version_source,
            import_names: self.import_names,
            partial_imports: self.partial_imports,
            import_short_classes: self.import_short_classes,
            import_doc_block_names: self.import_doc_block_names,
            remove_unused_imports: self.remove_unused_imports,
            skips: Skips::default(),
            configured,
            symfony_container_xml: self.symfony_container_xml,
            type_guarded_classes: Vec::new(),
            service_map: None,
            treat_classes_as_final: self.treat_classes_as_final,
            only_version_bound,
            registers_no_rule,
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
            constraints
                .iter()
                .all(|(package, constraint)| self.installs(package, constraint))
        })
    }

    /// Whether the package is installed in a version the constraint allows.
    fn installs(&self, package: &str, constraint: &str) -> bool {
        self.installed
            .as_ref()
            .and_then(|installed| installed.get(package))
            .is_some_and(|version| composer::satisfies(*version, constraint))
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

fn string(value: &Value) -> Option<String> {
    match value {
        Value::String(string) => Some(string.clone()),
        _ => None,
    }
}

fn integer(value: &Value) -> Option<u64> {
    match value {
        Value::Scalar(number) => number.as_u64(),
        _ => None,
    }
}

/// Reads `PolyfillPackage::PHP_80` or `'symfony/polyfill-php80'`.
fn polyfill_package(value: &Value) -> Option<String> {
    match value {
        Value::String(package) => Some(package.clone()),
        Value::Constant(class, name) if short_name(class) == "PolyfillPackage" => {
            Some(format!("symfony/polyfill-php{}", name.strip_prefix("PHP_")?))
        }
        _ => None,
    }
}

/// Reads `PhpVersion::PHP_82`, `80200` or `PhpVersion::PHP_80 - 1`.
fn php_version(value: &Value) -> Option<Version> {
    let id = match value {
        Value::Scalar(_) => integer(value).filter(|id| *id >= 50000),
        Value::Constant(class_name, name) => rectorphp::php_version_id(class_name, name),
        _ => None,
    }?;
    Some(Version::new(id / 10000, id / 100 % 100))
}

/// Whether an unsupported call only repeats the default of Rector.
fn is_default(call: &Call) -> bool {
    let first = call.arguments.first().map(|(_, value)| value);
    match call.name.as_str() {
        "withFluentCallNewLine" | "newLineOnFluentCall" => first == Some(&Value::Scalar(Json::Bool(false))),
        "withAutoloadPaths" | "autoloadPaths" | "withBootstrapFiles" | "bootstrapFiles" | "withPHPStanConfigs"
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
    use std::mem::DropGuard;

    use super::*;

    /// A project directory, removed at the end of the test.
    struct Project(DropGuard<PathBuf, fn(PathBuf)>);

    impl Project {
        fn new(name: &str, files: &[(&str, &str)]) -> Self {
            let root = std::env::temp_dir().join(format!("rustor-config-{name}-{}", std::process::id()));
            let root: DropGuard<PathBuf, fn(PathBuf)> = DropGuard::new(root, |root| {
                let _ = fs::remove_dir_all(root);
            });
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
    fn reads_a_rule_of_rectors_own_tests_by_its_full_name() {
        let config = configure(
            "fixture-rules",
            "->withRules([\\Rector\\Tests\\Issues\\IndexedStmt\\Source\\RemoveIndex1Rector::class, \\App\\RemoveIndex1Rector::class])",
        )
        .expect("reads");
        assert_eq!(config.rules, ["remove-index1"]);
        assert_eq!(
            config.warnings,
            [r"rule App\RemoveIndex1Rector is not run, rustor has no port of it"]
        );
        assert!(!config.registers_no_rule);
    }

    #[test]
    fn tells_a_config_without_rules_and_sets() {
        let config = configure("no-rules", "->withPaths([__DIR__ . '/src'])").expect("reads");
        assert!(config.registers_no_rule);
        assert_eq!(config.rules, Vec::<String>::new());

        let config = configure(
            "unported-rule",
            "->withRules([\\App\\Rector\\RemoveDeadLoopRector::class])",
        )
        .expect("reads");
        assert!(!config.registers_no_rule);
    }

    #[test]
    fn keeps_the_rector_rules_a_rule_is_picked_for() {
        let config = configure(
            "rector-rules",
            r"->withRules([\Rector\TypeDeclaration\Rector\Class_\PropertyTypeFromStrictSetterGetterRector::class])",
        )
        .expect("reads");
        assert_eq!(config.rules, ["add-private-property-type"]);
        assert_eq!(
            config.rector_rules,
            [(
                "add-private-property-type".to_string(),
                vec!["PropertyTypeFromStrictSetterGetterRector".to_string()]
            )]
        );

        let config = configure(
            "rector-rules-of-set",
            r"->withPreparedSets(typeDeclarations: true)
            ->withRules([\Rector\TypeDeclaration\Rector\Class_\PropertyTypeFromStrictSetterGetterRector::class])",
        )
        .expect("reads");
        assert!(config.rules.iter().any(|rule| rule == "add-private-property-type"));
        assert_eq!(config.rector_rules, Vec::<(String, Vec<String>)>::new());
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
                "loads other config files with import() or sets on line 11, rules configured there are not read",
            ]
        );
    }

    #[test]
    fn reads_the_rules_the_doctrine_attributes_set_configures() {
        let config = configure(
            "doctrine-attributes-set",
            "->withSets([\\Rector\\Doctrine\\Set\\DoctrineSetList::ANNOTATIONS_TO_ATTRIBUTES])",
        )
        .expect("reads");
        let rules: Vec<&str> = config
            .configured
            .iter()
            .filter_map(|call| call.class.as_deref())
            .map(short_name)
            .collect();
        assert_eq!(
            rules,
            ["NestedAnnotationToAttributeRector", "AnnotationToAttributeRector"]
        );
        assert!(config.configured.iter().all(|call| call.configuration.is_ok()));
        assert!(config.warnings.is_empty(), "{:?}", config.warnings);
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
    fn reads_polyfill_packages() {
        let source = "<?php return static function (\\Rector\\Config\\RectorConfig $rectorConfig): void {
    $rectorConfig->rule(\\Rector\\Php80\\Rector\\Identical\\StrStartsWithRector::class);
    $rectorConfig->phpVersion(\\Rector\\ValueObject\\PhpVersion::PHP_74);
    $rectorConfig->polyfillPackages([\\Rector\\ValueObject\\PolyfillPackage::PHP_80]);
};";
        let config = Project::new("polyfill-packages", &[("rector.php", source)])
            .read()
            .expect("reads");
        assert_eq!(config.polyfilled_rules, ["strpos-to-str-starts-with"]);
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
        assert!(picked.warnings.is_empty(), "{:?}", picked.warnings);
        assert!(!picked.configured.is_empty());
        let all = project("attributes-all", "->withAttributesSets()");
        assert_eq!(all.rules, picked.rules);
        assert_eq!(all.warnings.len(), 7);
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
    fn reads_set_files_of_rector_extensions() {
        assert_eq!(
            set_constant_of_file(
                "/app/vendor/rector/rector/vendor/rector/rector-doctrine/config/sets/composer-based.php"
            ),
            Some("DoctrineSetList::COMPOSER_BASED")
        );
        assert_eq!(
            set_constant_of_file("/rector-doctrine/tests/Set/config/../../../config/sets/typed-collections.php"),
            Some("DoctrineSetList::TYPED_COLLECTIONS")
        );
        assert_eq!(set_constant_of_file("/app/config/sets/typed-collections.php"), None);

        let file = configure(
            "set-file",
            "->withSets([__DIR__ . '/vendor/rector/rector-doctrine/config/sets/typed-collections.php'])",
        )
        .expect("reads");
        let constant = configure(
            "set-constant",
            "->withSets([\\Rector\\Doctrine\\Set\\DoctrineSetList::TYPED_COLLECTIONS])",
        )
        .expect("reads");
        assert!(!file.rules.is_empty());
        assert_eq!(file.rules, constant.rules);
        assert!(file.warnings.is_empty(), "{:?}", file.warnings);
    }

    #[test]
    fn takes_configured_composer_based_rules_of_installed_versions() {
        let read = |name: &str, calls: &str| {
            Project::new(
                name,
                &[
                    (
                        "rector.php",
                        &format!("<?php return \\Rector\\Config\\RectorConfig::configure(){calls};"),
                    ),
                    ("composer.json", r#"{"type": "project", "require": {"php": ">=8.2"}}"#),
                    (
                        "vendor/composer/installed.json",
                        r#"{"packages": [{"name": "doctrine/dbal", "version_normalized": "3.6.0.0"}]}"#,
                    ),
                ],
            )
            .read()
            .expect("reads")
        };
        let config = read(
            "composer-based-rule",
            r"->withComposerBasedRule(\Rector\Renaming\Rector\Name\RenameClassRector::class, ['A' => 'B'], 'doctrine/dbal', '>=3.0')
            ->withComposerBasedRule(\Rector\Renaming\Rector\Name\RenameClassRector::class, ['C' => 'D'], 'doctrine/dbal', '>=4.0')
            ->withComposerBasedRule(\Rector\Renaming\Rector\Name\RenameClassRector::class, ['E' => 'F'], 'doctrine/orm', '>=2.0')",
        );
        let packages: Vec<_> = config.configured.iter().map(|call| call.package.clone()).collect();
        assert_eq!(packages, [Some(("doctrine/dbal".to_string(), ">=3.0".to_string()))]);
        assert!(config.warnings.is_empty(), "{:?}", config.warnings);

        // the set configures its rules by the installed versions too
        let set = read(
            "composer-based-set",
            "->withSets([\\Rector\\Doctrine\\Set\\DoctrineSetList::COMPOSER_BASED])",
        );
        assert!(!set.configured.is_empty());
        assert!(set.configured.iter().all(|call| call.configuration.is_ok()));
        assert!(set.configured.iter().all(|call| {
            call.package
                .as_ref()
                .is_some_and(|(package, _)| package == "doctrine/dbal")
        }));
    }

    #[test]
    fn reads_the_rules_every_set_configures() {
        for (set_name, sources) in CONFIGURING_SETS {
            for source in *sources {
                let set_php = rectorphp::parse_source(source.as_bytes(), Path::new("/project"));
                assert!(!set_php.has_errors, "{set_name}");
                assert!(!set_php.configured.is_empty(), "{set_name}");
                for call in &set_php.configured {
                    assert!(call.class.is_some(), "{set_name}:{}", call.line);
                    assert!(call.configuration.is_ok(), "{set_name}:{}", call.line);
                }
            }
        }
    }

    #[test]
    fn takes_the_configured_rules_of_php_sets_up_to_the_version() {
        let versions = |name: &str, calls: &str| -> Vec<u64> {
            let config = configure(name, calls).expect("reads");
            assert!(config.warnings.is_empty(), "{:?}", config.warnings);
            config.configured.iter().filter_map(|call| call.php_version).collect()
        };
        let from_composer = versions("php-sets-configured", "->withPhpSets()");
        assert!(from_composer.contains(&80000));
        assert!(from_composer.iter().all(|id| *id <= 80200), "{from_composer:?}");
        // the picked version is the target, even above the one of composer.json
        assert!(versions("php-sets-configured-higher", "->withPhpSets(php85: true)").contains(&80500));
        let lower = versions("php-sets-configured-lower", "->withPhpSets(php74: true)");
        assert!(lower.iter().all(|id| *id <= 70400), "{lower:?}");
    }

    #[test]
    fn takes_the_configured_rules_of_the_phpunit_sets_of_the_installed_version() {
        let read = |name: &str, version: &str| {
            let installed =
                format!(r#"{{"packages": [{{"name": "phpunit/phpunit", "version_normalized": "{version}"}}]}}"#);
            Project::new(
                name,
                &[
                    (
                        "rector.php",
                        "<?php return \\Rector\\Config\\RectorConfig::configure()\n\
                         ->withSets([\\Rector\\PHPUnit\\Set\\PHPUnitSetList::COMPOSER_BASED])\n\
                         ->withAttributesSets(phpunit: true);",
                    ),
                    ("vendor/composer/installed.json", &installed),
                ],
            )
            .read()
            .expect("reads")
        };
        let constraints = |config: &RectorConfig| -> Vec<String> {
            let packages = config.configured.iter().filter_map(|call| call.package.clone());
            packages.map(|(_, constraint)| constraint).collect()
        };
        let old = read("phpunit-composer-based-9", "9.6.0.0");
        assert!(old.warnings.is_empty(), "{:?}", old.warnings);
        assert!(constraints(&old).contains(&">=9.1".to_string()));
        assert!(!constraints(&old).contains(&">=10.0".to_string()));
        // the annotation set it loads is configured first, and once
        let new = read("phpunit-composer-based-10", "10.5.0.0");
        assert_eq!(
            new.configured[0].class.as_deref().map(short_name),
            Some("AnnotationWithValueToAttributeRector")
        );
        assert!(constraints(&new).contains(&">=10.0".to_string()));
        let annotation_rules = |config: &RectorConfig| {
            let classes = config.configured.iter().filter_map(|call| call.class.as_deref());
            classes
                .filter(|class| short_name(class) == "AnnotationToAttributeRector")
                .count()
        };
        assert_eq!(annotation_rules(&new), 2);
        // InvocationMocker was replaced by InvocationStubber in PHPUnit 12.1
        let before_rename = read("phpunit-composer-based-12-0", "12.0.10.0");
        assert!(!constraints(&before_rename).contains(&">=12.1".to_string()));
        let after_rename = read("phpunit-composer-based-12-1", "12.1.0.0");
        assert!(constraints(&after_rename).contains(&">=12.1".to_string()));
    }

    #[test]
    fn takes_the_rules_named_sets_configure_for_the_installed_version() {
        let renames = |name: &str, files: &[(&str, &str)]| {
            let project = Project::new(name, files);
            configured_by_sets(&["phpunit-composer-based".to_string()], &project.0, None)
                .iter()
                .filter(|call| {
                    call.package
                        .as_ref()
                        .is_some_and(|(_, constraint)| constraint == ">=13.2")
                })
                .count()
        };
        let installed = |version: &str| {
            format!(r#"{{"packages": [{{"name": "phpunit/phpunit", "version_normalized": "{version}"}}]}}"#)
        };
        let file = "vendor/composer/installed.json";
        assert_eq!(renames("named-set-13-5", &[(file, &installed("13.5.7.0"))]), 1);
        assert_eq!(renames("named-set-12", &[(file, &installed("12.5.0.0"))]), 0);
        // the new method may not exist in an unknown version
        assert_eq!(renames("named-set-unknown", &[("composer.json", "{}")]), 0);
        assert!(configured_by_sets(&["dead-code".to_string()], Path::new("/project"), None).is_empty());
    }

    #[test]
    fn takes_a_composer_version_bound_rule_without_a_warning() {
        let config = Project::new(
            "composer-version-bound",
            &[
                (
                    "rector.php",
                    r"<?php return static function (\Rector\Config\RectorConfig $rectorConfig): void {
                        $rectorConfig->ruleWithConfigurationComposerVersionBound(
                            \Rector\Renaming\Rector\Name\RenameClassRector::class, ['A' => 'B'], 'doctrine/dbal', '>=3.0'
                        );
                    };",
                ),
                (
                    "vendor/composer/installed.json",
                    r#"{"packages": [{"name": "doctrine/dbal", "version_normalized": "3.6.0.0"}]}"#,
                ),
            ],
        )
        .read()
        .expect("reads");
        assert_eq!(config.configured.len(), 1);
        assert!(config.warnings.is_empty(), "{:?}", config.warnings);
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
    fn reads_codeception_composer_based() {
        let read = |name: &str, version: &str, calls: &str| {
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
                        &format!(
                            r#"{{"packages": [{{"name": "codeception/codeception", "version_normalized": "{version}"}}]}}"#
                        ),
                    ),
                ],
            )
            .read()
            .expect("reads")
        };
        let rule = ["data-provider-annotation-to-codeception-attribute"];
        assert_eq!(
            read("codeception", "5.1.0.0", "->withComposerBased(codeception: true)").rules,
            rule
        );
        assert_eq!(
            read("codeception-detected", "5.1.0.0", "->withComposerBased()").rules,
            rule
        );
        assert!(
            read("codeception-old", "4.2.0.0", "->withComposerBased(codeception: true)")
                .rules
                .is_empty()
        );
        let behat = read("behat-flag", "5.1.0.0", "->withComposerBased(behat: true)");
        assert!(behat.rules.is_empty());
        assert_eq!(
            behat.warnings,
            ["set SetList::BEHAT_COMPOSER_BASED is not run, it only configures rules, which is not supported"]
        );
    }

    #[test]
    fn reads_carbon_composer_based() {
        let read = |name: &str, version: &str, calls: &str| {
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
                        &format!(r#"{{"packages": [{{"name": "nesbot/carbon", "version_normalized": "{version}"}}]}}"#),
                    ),
                ],
            )
            .read()
            .expect("reads")
            .rules
        };
        let carbon_2 = ["diff-in-explicit-absolute-int", "add-unit-string-arg-to-int"];
        let carbon_3 = ["add-unit-string-arg-to-int", "format-localized-to-translated-format"];
        for (name, calls) in [
            ("carbon", "->withComposerBased(carbon: true)"),
            ("carbon-detected", "->withComposerBased()"),
            ("carbon-laravel", "->withComposerBased(laravel: true)"),
        ] {
            assert_eq!(read(name, "2.72.0.0", calls), carbon_2, "{calls}");
            assert_eq!(read(name, "3.8.0.0", calls), carbon_3, "{calls}");
        }
    }

    #[test]
    fn warns_about_package_rules_without_vendor() {
        let config = configure("no-vendor", "->withComposerBased(phpunit: true)").expect("reads");
        assert!(config.rules.is_empty());
        assert_eq!(
            config.warnings,
            ["rules bound to a package version are not run, vendor/composer/installed.json is missing"]
        );
    }

    #[test]
    fn reads_php_version() {
        for (name, version) in [("php-version", "PhpVersion::PHP_74"), ("php-version-id", "70400")] {
            let calls = format!("->withPhpVersion({version})->withPreparedSets(deadCode: true)");
            let config = configure(name, &calls).expect("reads");
            assert_eq!(config.php_version, Some(Version::new(7, 4)));
        }
        let config = configure("php-version-minus", "->withPhpVersion(PhpVersion::PHP_80 - 1)").expect("reads");
        assert_eq!(config.php_version, Some(Version::new(7, 99)));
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
    fn reads_import_options() {
        let read = |name, calls| {
            let config = configure(name, calls).expect("reads");
            (
                config.import_short_classes,
                config.import_doc_block_names,
                config.remove_unused_imports,
            )
        };
        assert_eq!(read("options-default", "->withImportNames()"), (Some(true), None, true));
        assert_eq!(
            read(
                "options-off",
                "->withImportNames(importDocBlockNames: false, importShortClasses: false, removeUnusedImports: false)"
            ),
            (Some(false), Some(false), false)
        );
        assert_eq!(read("options-unset", ""), (None, None, false));
    }

    #[test]
    fn reads_treat_classes_as_final() {
        let read = |name: &str, calls: &str| {
            let config = configure(name, calls).expect("reads");
            assert!(config.warnings.is_empty(), "{:?}", config.warnings);
            config.treat_classes_as_final
        };
        assert!(!read("final-default", ""));
        assert!(read("final", "->withTreatClassesAsFinal()"));
        assert!(!read("final-off", "->withTreatClassesAsFinal(false)"));
        let closure = Project::new(
            "final-closure",
            &[(
                "rector.php",
                r"<?php return static function (\Rector\Config\RectorConfig $rectorConfig): void {
                    $rectorConfig->treatClassesAsFinal();
                };",
            )],
        );
        assert!(closure.read().expect("reads").treat_classes_as_final);
    }

    #[test]
    fn reads_type_guarded_classes() {
        let config = configure(
            "type-guarded",
            "->withTypeGuardedClasses([App\\Repository::class, 'App\\Model', $other])",
        )
        .expect("reads");
        assert_eq!(config.type_guarded_classes, [r"App\Repository", r"App\Model"]);
        assert_eq!(
            config.warnings,
            ["withTypeGuardedClasses() is not fully read, write its arguments as plain values"]
        );
        let config = configure("type-guarded-none", "").expect("reads");
        assert!(config.type_guarded_classes.is_empty());
    }

    #[test]
    fn warns_about_unsupported_calls_only() {
        let config = configure(
            "unsupported",
            "->withParallel()
            ->withCache('/tmp/rector')
            ->withFileExtensions(['php'])
            ->withIndent(' ', 4)
            ->withFluentCallNewLine()
            ->withConfiguredRule(RemoveUnusedVariableAssignRector::class, ['a'])
            ->withSkip([SomeRector::class => null, getcwd() . '/src'])
            ->withRules(DeadCodeLevel::RULES)
            ->withPreparedSets(deadCode: $flag)",
        )
        .expect("reads");
        assert_eq!(
            config.warnings,
            [
                "withFluentCallNewLine() is not supported",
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
    $rectorConfig->importShortClasses(false);
    $rectorConfig->removeUnusedImports();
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
        assert_eq!(config.import_short_classes, Some(false));
        assert!(config.remove_unused_imports);
        assert!(
            config.warnings.ends_with(&[
                "import() is not supported".to_string(),
                "loads other config files with import() or sets on line 14, rules configured there are not read"
                    .to_string(),
            ]),
            "{:?}",
            config.warnings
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
    fn reads_items_pushed_to_a_variable() {
        let project = Project::new(
            "push",
            &[(
                "rector.php",
                "<?php
use Rector\\Config\\RectorConfig;
use Rector\\DeadCode\\Rector\\Assign\\RemoveUnusedVariableAssignRector;
use Rector\\DeadCode\\Rector\\For_\\RemoveDeadLoopRector;

$rules = [];
array_push($rules, RemoveUnusedVariableAssignRector::class);
$rules[] = RemoveDeadLoopRector::class;
$skips = [__DIR__ . '/src/A.php'];
array_push($skips, __DIR__ . '/src/B.php');

return RectorConfig::configure()->withRules($rules)->withSkip($skips);",
            )],
        );
        let config = project.read().expect("reads");
        assert_eq!(config.rules, ["remove-unused-variable-assign", "remove-dead-loop"]);
        let root = project.0.to_string_lossy();
        assert_eq!(
            config.skips.paths,
            [format!("{root}/src/A.php"), format!("{root}/src/B.php")]
        );
        assert_eq!(config.warnings, Vec::<String>::new());
    }

    #[test]
    fn warns_about_skips_in_a_condition_and_reads_a_try() {
        let project = Project::new(
            "conditional-skip",
            &[(
                "rector.php",
                "<?php
use Rector\\Config\\RectorConfig;

$config = RectorConfig::configure();
if (getenv('CI')) {
    $config->withSkip(['*/Generated/*']);
}
try {
    $config->withDeadCodeLevel(0);
} catch (Throwable) {
    $config->withCodingStyleLevel(0);
}

return $config;",
            )],
        );
        let config = project.read().expect("reads");
        assert_eq!(config.skips.paths, ["*/Generated/*"]);
        assert_eq!(config.rules, ["remove-unused-foreach-key"]);
        assert_eq!(
            config.warnings,
            [
                "withSkip() inside if is read as if it always runs",
                "withCodingStyleLevel() inside catch is not read",
            ]
        );
    }

    #[test]
    fn reads_the_symfony_container() {
        let container = r#"<?xml version="1.0" encoding="utf-8"?>
<container xmlns="http://symfony.com/schema/dic/services">
    <services><service id="some_name" class="App\SomeType"/></services>
</container>"#;
        let project = Project::new(
            "container",
            &[
                (
                    "rector.php",
                    "<?php
return Rector\\Config\\RectorConfig::configure()
    ->withDeadCodeLevel(0)
    ->withSymfonyContainerXml(__DIR__ . '/var/container.xml');",
                ),
                ("var/container.xml", container),
            ],
        );
        let config = project.read().expect("reads");
        assert_eq!(config.symfony_container_xml, Some(project.0.join("var/container.xml")));
        let service_map = config.service_map.expect("loaded container");
        assert_eq!(service_map.service_class("some_name"), Some(r"App\SomeType"));
        assert_eq!(config.warnings, Vec::<String>::new());

        fs::remove_file(project.0.join("var/container.xml")).expect("remove container");
        let config = project.read().expect("reads");
        assert!(config.service_map.is_none());
        let [warning] = &config.warnings[..] else {
            panic!("{:?}", config.warnings);
        };
        assert!(
            warning.ends_with(
                "container.xml: No such file or directory (os error 2), Symfony rules run without its services"
            ),
            "{warning}"
        );

        let error = configure("container-suffix", "->withSymfonyContainerXml('container.php')").expect_err("fails");
        assert_eq!(
            error,
            r#"rector.php: the dumped Symfony container must have "xml" suffix, "container.php" given"#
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
