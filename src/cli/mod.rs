//! The `rustor` command line: `rustor run [--dry-run] [--table] [<paths...>]` runs the project's rector.php,
//! `rustor run --set phpunit-code-quality [--rule <name>] <paths...>` the named sets and rules.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use ignore::WalkBuilder;
use php_parser::ast::{Arena, Node};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolve_names;
use php_parser::visitor::printer::Printer;
use php_parser::{Config, parse};
use rayon::prelude::*;
use similar::TextDiff;

use crate::composer;
use crate::coverage::{self, Counts, Position, Tally};
use crate::importnames::{self, Convention, FileImports, ImportNames};
use crate::rector::{Rector, Rule};
use crate::rectorconfig::{self, PackageConstraints, RectorConfig};
use crate::rectorconfigured;
use crate::rectorphp::{self, RectorPhp};
use crate::rectorskip::RuleSkips;
use crate::registry::{ProjectCollector, ProjectData};
use crate::rule::core::import_fully_qualified_names::ImportFullyQualifiedNames;
use crate::rule::core::remove_unused_imports::RemoveUnusedImports;
use crate::rule::fixture;
use crate::set;
use crate::typeguard;

/// The grammar files are parsed with.
const PHP_VERSION: Version = Version::new(8, 4);
/// The grammar for files the first one rejects: `$name{0}` or a class named `Match` is PHP 7 only.
const LEGACY_PHP_VERSION: Version = Version::new(7, 4);

#[derive(Parser)]
#[command(name = "rustor", version, about = "Fixes PHP code, a Rust port of Rector")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Applies the rules of the project's rector.php, or of the given sets and rules, to the PHP files under the paths.
    Run {
        /// Rector set to apply, e.g. dead-code, type-declaration, php-version-based, phpunit-code-quality or
        /// downgrade-php81, repeat for more
        #[arg(long = "set", requires = "paths")]
        sets: Vec<String>,
        /// Single rule to apply, rustor or Rector name, e.g. AddVoidReturnTypeWhereNoReturnRector, repeat for more.
        #[arg(long = "rule", requires = "paths")]
        rules: Vec<String>,
        /// Import the names rules add, whatever the project does.
        #[arg(long, conflicts_with = "no_import_names")]
        import_names: bool,
        /// Keep the names rules add fully qualified.
        #[arg(long)]
        no_import_names: bool,
        /// Print the diff instead of writing the files.
        #[arg(long)]
        dry_run: bool,
        /// Print a table of the applied rules and their changed files, most first, instead of the diff.
        #[arg(long)]
        table: bool,
        /// Files or directories, `vendor` directories and paths git ignores are skipped. The paths of rector.php when
        /// left out.
        paths: Vec<PathBuf>,
    },
    /// Reports native type coverage of param, return, property and constant, changes nothing.
    TypeCoverage {
        /// Files or directories, `vendor` directories and paths git ignores are skipped.
        #[arg(required = true)]
        paths: Vec<PathBuf>,
    },
}

pub fn run() -> ExitCode {
    let result = match Cli::parse().command {
        Command::Run {
            sets,
            rules,
            dry_run,
            table,
            import_names,
            no_import_names,
            paths,
        } => {
            let import_flag = match (import_names, no_import_names) {
                (true, _) => Some(true),
                (_, true) => Some(false),
                _ => None,
            };
            if sets.is_empty() && rules.is_empty() {
                run_config(import_flag, dry_run, table, paths)
            } else {
                run_sets(&sets, &rules, None, import_flag, dry_run, table, &paths)
            }
        }
        Command::TypeCoverage { paths } => type_coverage(&paths),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

/// What the rules did to one file.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// Parse errors, or the printer does not reproduce the source - the file is left alone.
    Skipped(&'static str),
    Unchanged,
    Changed {
        output: Vec<u8>,
        rules: Vec<&'static str>,
        imports: FileImports,
    },
}

/// Runs the rules of the project's rector.php.
fn run_config(import_flag: Option<bool>, dry_run: bool, table: bool, paths: Vec<PathBuf>) -> Result<(), String> {
    let config = rectorconfig::read(&paths)?;
    for warning in &config.warnings {
        eprintln!("warning: rector.php: {warning}");
    }
    let paths = if paths.is_empty() { config.paths.clone() } else { paths };
    if paths.is_empty() {
        return Err("no paths, add withPaths() to rector.php or pass them".to_string());
    }
    run_sets(&[], &config.rules, Some(&config), import_flag, dry_run, table, &paths)
}

fn run_sets(
    set_names: &[String],
    rule_names: &[String],
    config: Option<&RectorConfig>,
    import_flag: Option<bool>,
    dry_run: bool,
    table: bool,
    paths: &[PathBuf],
) -> Result<(), String> {
    let project_root = paths.first().and_then(|path| importnames::project_root(path));
    // without a config, root/rector.php still configures and skips the rules
    let rector_php = match config {
        Some(_) => None,
        None => project_root
            .as_deref()
            .and_then(|root| rectorphp::read(&root.join("rector.php"))),
    };

    let mut files = Vec::new();
    for path in paths {
        collect_php_files(path, &mut files).map_err(|error| format!("{}: {error}", path.display()))?;
    }
    files.sort();
    files.dedup();
    // as in Rector, a skipped path is never read, so it holds no project-wide data either
    let skipped_paths = match config {
        Some(config) => config.skips.resolve(&[]),
        None => rector_php
            .as_ref()
            .map(|rector_php| rector_php.skips.resolve(&[]))
            .unwrap_or_default(),
    };
    files.retain(|file| !skipped_paths.skips_file(file));

    let sources: Vec<(PathBuf, Vec<u8>)> = files
        .into_par_iter()
        .map(|path| {
            fs::read(&path)
                .map(|source| (path.clone(), source))
                .map_err(|error| format!("{}: {error}", path.display()))
        })
        .collect::<Result<_, _>>()?;

    let (php_version, php_version_source) = match config {
        Some(config) => (config.php_version, config.php_version_source),
        None => php_version_root(paths)
            .and_then(|root| composer::min_php_version_with_source(&root))
            .or_else(|| rector_php_version(paths))
            .map_or((None, None), |(version, source)| (Some(version), Some(source))),
    };
    match php_version {
        Some(version) => eprintln!(
            "php version: {version} - from {}",
            php_version_source.unwrap_or("require.php in composer.json")
        ),
        None => eprintln!(
            "php version: unrestricted - no require.php or config.platform.php in composer.json, no withPhpSets() version in rector.php"
        ),
    }
    let decided_imports = match (import_flag, config) {
        (None, Some(config)) if config.import_names == Some(true) => Some(ImportNames::Partially {
            reason: "rector.php imports names".to_string(),
            namespaces: config.partial_imports.clone(),
        }),
        (None, Some(_)) => Some(ImportNames::AsFile("rector.php does not import names".to_string())),
        _ => import_decision(import_flag, paths),
    };

    let service_map = config.and_then(|config| config.service_map.clone());
    let treats_classes_as_final = config.is_some_and(|config| config.treat_classes_as_final);

    // the rules built from empty data first, to learn which data they hold
    let needs = {
        let mut probe = ProjectCollector::default().finish();
        probe.set_php_version(php_version);
        probe.set_service_map(service_map.clone());
        probe.set_treat_classes_as_final(treats_classes_as_final);
        let rules = select_rules(
            set_names,
            rule_names,
            config,
            rector_php.as_ref(),
            paths,
            &mut probe,
            false,
        )?;
        probe.needs(&rules)
    };

    // first pass: the project-wide data the rules need, and the import convention if it decides
    // each split collects its files, merged left to right to keep the path order
    let mut project = ProjectCollector::with_needs(needs);
    let mut convention = Convention::default();
    if !needs.is_empty() || decided_imports.is_none() {
        (project, convention) = sources
            .par_iter()
            .fold(
                || (ProjectCollector::with_needs(needs), Convention::default()),
                |(mut project, mut convention), (path, source)| {
                    let arena = Arena::new();
                    if let Some(mut root) = parse_source(&arena, source) {
                        resolve_names(&arena, &mut root);
                        project.collect(path, &root);
                        convention.collect(&root);
                    }
                    (project, convention)
                },
            )
            .reduce(
                || (ProjectCollector::with_needs(needs), Convention::default()),
                |(mut project, mut convention), (later_project, later_convention)| {
                    project.merge(later_project);
                    convention.merge(later_convention);
                    (project, convention)
                },
            );
    }
    project.set_php_version(php_version);
    if let Some(root) = paths.first().and_then(|path| importnames::vendor_root(path)) {
        project.autoload_vendor(&root);
    }
    let mut data = project.finish();
    data.set_service_map(service_map);
    data.set_treat_classes_as_final(treats_classes_as_final);
    let rules = select_rules(
        set_names,
        rule_names,
        config,
        rector_php.as_ref(),
        paths,
        &mut data,
        true,
    )?;
    let known_rules: Vec<&'static str> = rules.iter().map(|rule| rule.name()).collect();
    let skips = match config {
        Some(config) => config.skips.resolve(&known_rules),
        None => rector_php
            .map(|rector_php| rector_php.skips.resolve(&known_rules))
            .unwrap_or_default(),
    };
    if !skips.is_empty() {
        eprintln!("{}", skips.describe());
    }
    let rector = Rector::new(
        rules
            .into_iter()
            .filter(|rule| !skips.skips_rule(rule.name()))
            .collect(),
    );
    let decision = decided_imports.unwrap_or(ImportNames::Convention(convention));

    // second pass: apply the rules, results stay in path order
    let outcomes: Vec<Outcome> = sources
        .par_iter()
        .map(|(path, source)| process(&rector, path, source, &decision, &skips))
        .collect();

    let mut changed_files = 0;
    let mut rule_counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut skipped = Vec::new();
    let mut namespaces: Vec<String> = Vec::new();
    let mut kept_qualified = Vec::new();
    for ((path, source), outcome) in sources.iter().zip(outcomes) {
        match outcome {
            Outcome::Skipped(reason) => skipped.push(format!("{} ({reason})", path.display())),
            Outcome::Unchanged => {}
            Outcome::Changed { output, rules, imports } => {
                changed_files += 1;
                for namespace in imports.namespaces {
                    if !namespaces.contains(&namespace) {
                        namespaces.push(namespace);
                    }
                }
                for reason in imports.skipped {
                    kept_qualified.push(format!("{} ({reason})", path.display()));
                }
                for rule in &rules {
                    *rule_counts.entry(rule).or_default() += 1;
                }
                if dry_run {
                    if !table {
                        print!("{}", unified_diff(&path.display().to_string(), source, &output));
                    }
                } else {
                    fs::write(path, &output).map_err(|error| format!("{}: {error}", path.display()))?;
                }
            }
        }
    }

    let verb = if dry_run { "would change" } else { "changed" };
    eprintln!("{changed_files} of {} files {verb}", sources.len());
    let mut counts: Vec<(&str, usize)> = rule_counts.into_iter().collect();
    counts.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    if table {
        print!("{}", rule_table(&counts, changed_files));
    } else {
        for (rule, count) in counts {
            eprintln!("{count:>6}  {rule}");
        }
    }
    namespaces.sort();
    for line in decision.describe(&namespaces) {
        eprintln!("{line}");
    }
    if !kept_qualified.is_empty() {
        eprintln!("{} files keep added names fully qualified:", kept_qualified.len());
        for file in kept_qualified {
            eprintln!("  {file}");
        }
    }
    if !skipped.is_empty() {
        eprintln!("{} files skipped:", skipped.len());
        for file in skipped {
            eprintln!("  {file}");
        }
    }
    Ok(())
}

/// The rules of rector.php, or of the sets and rule names, built from data. Reports what it leaves out when report is set.
fn select_rules(
    set_names: &[String],
    rule_names: &[String],
    config: Option<&RectorConfig>,
    rector_php: Option<&RectorPhp>,
    paths: &[PathBuf],
    data: &mut ProjectData,
    report: bool,
) -> Result<Vec<Box<dyn Rule>>, String> {
    let (rules, guarded_classes) = match config {
        Some(config) => (
            config_rules(set_names, rule_names, config, data, report)?,
            config.type_guarded_classes.clone(),
        ),
        None => (
            named_rules(set_names, rule_names, rector_php, paths, data, report)?,
            rector_php.map(RectorPhp::type_guarded_classes).unwrap_or_default(),
        ),
    };
    let mut rules = typeguard::guard(rules, &guarded_classes, data);
    if let Some(config) = config {
        rules.extend(post_rules(config, data)?);
    }
    Ok(rules)
}

/// The rules rector.php selects and configures.
fn config_rules(
    set_names: &[String],
    rule_names: &[String],
    config: &RectorConfig,
    data: &mut ProjectData,
    report: bool,
) -> Result<Vec<Box<dyn Rule>>, String> {
    let mut rule_names = rule_names.to_vec();
    let mut configured = Vec::new();
    for rule in rectorconfigured::configured_rules(config, data) {
        match rule {
            Ok(rule) => configured.push(rule),
            // not run without its configuration either
            Err(unrunnable) => {
                if report {
                    eprintln!("warning: rector.php: {}", unrunnable.reason);
                }
                rule_names.retain(|rule| Some(rule.as_str()) != unrunnable.rule);
            }
        }
    }
    // a rule of Rector's own tests is in no rule list
    configured.extend(
        rule_names
            .iter()
            .filter_map(|name| fixture::rule(name, &|| data.signatures())),
    );
    // after the plain rules, as Rector registers them
    rule_names.extend(configured.iter().map(|rule| rule.name().to_string()));
    let configured_names: Vec<&'static str> = configured.iter().map(|rule| rule.name()).collect();
    let mut rules = set::rules(set_names, &rule_names, configured, data)?;

    // as in Rector, rules of other package versions are skipped without an error
    if rules.is_empty() && !config.only_version_bound && post_rules(config, data)?.is_empty() {
        if !config.registers_no_rule {
            return Err("rector.php selects no rule rustor runs".to_string());
        }
        // as in Rector, a config without rules changes nothing and is no error
        if report {
            eprintln!("warning: register rules or sets in your rector.php config");
        }
        return Ok(rules);
    }
    if report {
        eprintln!("rules: {} - from rector.php", rules.len());
    }
    if !config.polyfilled_rules.is_empty() {
        let php_version = data.php_version;
        data.set_php_version(config.polyfilled_php_version);
        for polyfilled in set::rules(&[], &config.polyfilled_rules, Vec::new(), data)? {
            if let Some(rule) = rules.iter_mut().find(|rule| rule.name() == polyfilled.name()) {
                *rule = polyfilled;
            }
        }
        data.set_php_version(php_version);
    }
    // after the polyfilled rules are swapped in, which would drop the restriction
    for (name, rector_rules) in &config.rector_rules {
        if configured_names.contains(&name.as_str()) {
            continue;
        }
        if let Some(rule) = rules.iter_mut().find(|rule| rule.name() == name) {
            rule.only_rector_rules(rector_rules);
        }
    }
    Ok(rules)
}

/// The rules of the sets and rule names, the configurable ones as the rector.php of the project root configures them,
/// without those that need other package versions than the installed ones.
fn named_rules(
    set_names: &[String],
    rule_names: &[String],
    rector_php: Option<&RectorPhp>,
    paths: &[PathBuf],
    data: &ProjectData,
    report: bool,
) -> Result<Vec<Box<dyn Rule>>, String> {
    let mut warnings = Vec::new();
    let root = php_version_root(paths);
    let set_calls = root
        .as_deref()
        .map(|root| rectorconfig::configured_by_sets(set_names, root, data.php_version))
        .unwrap_or_default();
    let configured = rectorconfigured::named_rules(set_calls, rector_php, rule_names, data, &mut warnings)?;
    // the rules only a set configures run after the plain ones, as in a rector.php
    let mut rule_names = rule_names.to_vec();
    rule_names.extend(configured.iter().map(|rule| rule.name().to_string()));
    if report {
        for warning in warnings {
            eprintln!("warning: rector.php: {warning}");
        }
    }
    let mut rules = set::rules(set_names, &rule_names, configured, data)?;
    if let Some(constraints) = root.and_then(|root| PackageConstraints::with_installed_packages(&root)) {
        let selected = rules.len();
        rules.retain(|rule| constraints.allow(rule.name()));
        if report && rules.len() < selected {
            eprintln!(
                "rules not run: {} - they need other package versions than the project supports",
                selected - rules.len()
            );
        }
    }
    Ok(rules)
}

/// The imports of rector.php, run on every file after the rules, as Rector's post rectors.
fn post_rules(config: &RectorConfig, data: &ProjectData) -> Result<Vec<Box<dyn Rule>>, String> {
    if config.import_names == Some(true) {
        let mut rule = ImportFullyQualifiedNames::with_registry(data.registry());
        let configuration = serde_json::json!({
            "remove_unused_imports": config.remove_unused_imports,
            "import_short_classes": config.import_short_classes.unwrap_or(true),
            "import_doc_block_names": config.import_doc_block_names.unwrap_or(true),
            "partial_imports": config.partial_imports,
        });
        rule.configure(&configuration.to_string())?;
        return Ok(vec![Box::new(rule)]);
    }
    if config.remove_unused_imports {
        return Ok(vec![Box::new(RemoveUnusedImports)]);
    }
    Ok(Vec::new())
}

/// A bordered table of the rules and how many files each changed, then the changed files.
fn rule_table(counts: &[(&str, usize)], changed_files: usize) -> String {
    let total = "Changed files";
    let rule_width = counts
        .iter()
        .map(|(rule, _)| rule.len())
        .chain([total.len()])
        .max()
        .unwrap_or_default();
    let files_width = counts
        .iter()
        .map(|(_, count)| *count)
        .chain([changed_files])
        .map(|count| count.to_string().len())
        .chain(["Files".len()])
        .max()
        .unwrap_or_default();
    let border = format!("+-{}-+-{}-+\n", "-".repeat(rule_width), "-".repeat(files_width));
    let row = |rule: &str, files: &str| format!("| {rule:<rule_width$} | {files:>files_width$} |\n");

    let mut out = border.clone() + &row("Rule", "Files") + &border;
    for (rule, count) in counts {
        out += &row(rule, &count.to_string());
    }
    out + &border + &row(total, &changed_files.to_string()) + &border
}

/// Prints the type coverage of the PHP files under the paths.
fn type_coverage(paths: &[PathBuf]) -> Result<(), String> {
    let mut files = Vec::new();
    for path in paths {
        collect_php_files(path, &mut files).map_err(|error| format!("{}: {error}", path.display()))?;
    }
    files.sort();
    files.dedup();

    let measured: Vec<Option<Counts>> = files
        .par_iter()
        .map(|path| {
            let source = fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
            let arena = Arena::new();
            Ok(parse_source(&arena, &source).map(|root| coverage::measure(&root)))
        })
        .collect::<Result<_, String>>()?;

    let mut counts = Counts::default();
    let mut skipped = Vec::new();
    for (path, file_counts) in files.iter().zip(measured) {
        match file_counts {
            Some(file_counts) => counts += file_counts,
            None => skipped.push(path.display().to_string()),
        }
    }

    // typed properties are PHP 7.4+, typed constants 8.3+, below that the rows only show what cannot be typed
    let php_version = php_version_root(paths).and_then(|root| composer::min_php_version(&root));
    let reaches = |major, minor| php_version.is_none_or(|version| version >= Version::new(major, minor));

    print!("{}", coverage_report(&counts, reaches(7, 4), reaches(8, 3)));
    eprintln!("{} files measured", files.len() - skipped.len());
    if !skipped.is_empty() {
        eprintln!("{} files skipped (parse error):", skipped.len());
        for file in skipped {
            eprintln!("  {file}");
        }
    }
    Ok(())
}

/// The coverage table: each position, then its public+protected and private split.
fn coverage_report(counts: &Counts, show_property: bool, show_constant: bool) -> String {
    fn row(label: &str, tally: Tally) -> String {
        format!(
            "{label:<22} {:>6.1}%  ({}/{})\n",
            tally.percent(),
            tally.typed,
            tally.total
        )
    }
    fn position(label: &str, position: &Position) -> String {
        row(&format!("  {label}"), position.all)
            + &row("    public+protected", position.api)
            + &row("    private", position.private)
    }

    let mut report = String::from("Type coverage\n");
    report += &position("param", &counts.param);
    report += &row("  __construct param", counts.construct_param);
    report += &row("  closure param", counts.closure_param);
    report += &position("return", &counts.r#return);
    report += &row("  closure return", counts.closure_return);
    if show_property {
        report += &position("property", &counts.property);
    }
    if show_constant {
        report += &position("constant", &counts.constant);
    }
    report
}

/// The version `withPhpSets()` of the project's rector.php names, for sets run without its rules.
fn rector_php_version(paths: &[PathBuf]) -> Option<(Version, &'static str)> {
    let config = rectorconfig::read(paths).ok()?;
    Some((config.php_version?, config.php_version_source?))
}

/// The working directory when it holds a composer.json, as in Rector, else the project root of the first path.
fn php_version_root(paths: &[PathBuf]) -> Option<PathBuf> {
    let cwd = std::env::current_dir().ok();
    php_version_root_from(cwd.as_deref(), paths)
}

fn php_version_root_from(cwd: Option<&Path>, paths: &[PathBuf]) -> Option<PathBuf> {
    cwd.filter(|directory| directory.join("composer.json").is_file())
        .map(Path::to_path_buf)
        .or_else(|| paths.first().and_then(|path| importnames::project_root(path)))
}

/// The flag when given, else the coding standard of the project root. None leaves it to the convention of the files.
fn import_decision(import_flag: Option<bool>, paths: &[PathBuf]) -> Option<ImportNames> {
    match import_flag {
        Some(true) => return Some(ImportNames::Always("--import-names".to_string())),
        Some(false) => return Some(ImportNames::Never("--no-import-names".to_string())),
        None => {}
    }
    paths
        .first()
        .and_then(|path| importnames::project_root(path))
        .and_then(|root| importnames::coding_standard_import(&root))
        .map(ImportNames::Always)
}

/// Collects the `*.php` files under path, sorted later, skipping `vendor` directories and paths git ignores.
/// A file given directly is taken whatever its extension.
fn collect_php_files(path: &Path, files: &mut Vec<PathBuf>) -> std::io::Result<()> {
    if !path.is_dir() {
        fs::metadata(path)?;
        files.push(path.to_path_buf());
        return Ok(());
    }
    let walker = WalkBuilder::new(path)
        .hidden(false)
        .ignore(false)
        .require_git(false)
        .filter_entry(|entry| {
            entry.depth() == 0
                || !(entry.file_name() == "vendor" && entry.file_type().is_some_and(|file_type| file_type.is_dir()))
        })
        .build();
    for entry in walker {
        let entry = entry.map_err(std::io::Error::other)?;
        let entry_path = entry.path();
        if entry.file_type().is_some_and(|file_type| file_type.is_file())
            && entry_path.extension().is_some_and(|extension| extension == "php")
        {
            files.push(entry_path.to_path_buf());
        }
    }
    Ok(())
}

fn parse_source<'a>(arena: &'a Arena, source: &'a [u8]) -> Option<Node<'a>> {
    parse_as(arena, source, PHP_VERSION).or_else(|| parse_as(arena, source, LEGACY_PHP_VERSION))
}

fn parse_as<'a>(arena: &'a Arena, source: &'a [u8], version: Version) -> Option<Node<'a>> {
    let config = Config { version: Some(version) };
    let result = parse(arena, source, config).ok()?;
    if !result.errors.is_empty() {
        return None;
    }
    result.root
}

fn print(node: &Node<'_>) -> Vec<u8> {
    let mut out = Vec::new();
    print_into(node, &mut out);
    out
}

/// Replaces the contents of out with the printed node, empty when printing fails.
fn print_into(node: &Node<'_>, out: &mut Vec<u8>) {
    out.clear();
    if Printer::new(&mut *out).print(node).is_err() {
        out.clear();
    }
}

/// The rules `withSkip(imports: [...])` turns off, Rector's post rectors.
const IMPORT_RULES: [&str; 2] = ["import-fully-qualified-names", "remove-unused-imports"];

/// Applies the rules to the source of the file at path, but those rector.php skips, then imports the names they added
/// as decided, unless rector.php skips importing in the file.
pub fn process(rector: &Rector, path: &Path, source: &[u8], decision: &ImportNames, skips: &RuleSkips) -> Outcome {
    let arena = Arena::new();
    let Some(mut root) = parse_source(&arena, source) else {
        return Outcome::Skipped("parse error");
    };
    if print(&root) != source {
        return Outcome::Skipped("printer does not round-trip");
    }
    // without an import of its own, the file keeps every added name fully qualified
    let skips_imports = skips.skips_imports(path);
    let stays_qualified =
        skips_imports || matches!(decision, ImportNames::AsFile(_)) && !importnames::imports_classes(&root);
    let rules = rector.process_tracked(&arena, &mut root, path, source, &print_into, &|rule_name| {
        skips.skips_rule_in(rule_name, path) || (skips_imports && IMPORT_RULES.contains(&rule_name))
    });
    if rules.is_empty() {
        return Outcome::Unchanged;
    }
    let imports = if stays_qualified {
        FileImports::default()
    } else {
        importnames::import_added_names(&arena, &mut root, source, decision)
    };
    Outcome::Changed {
        output: print(&root),
        rules,
        imports,
    }
}

/// A unified diff with 3 lines of context, `--- path` and `+++ path` headers.
pub fn unified_diff(path: &str, before: &[u8], after: &[u8]) -> String {
    let before = String::from_utf8_lossy(before);
    let after = String::from_utf8_lossy(after);
    TextDiff::from_lines(before.as_ref(), after.as_ref())
        .unified_diff()
        .context_radius(3)
        .header(path, path)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rule::phpunit::assert_not_operator::AssertNotOperator;

    const SOURCE: &str = "<?php\n\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test()\n    {\n        $this->assertTrue(!$value);\n    }\n}\n";

    fn never() -> ImportNames {
        ImportNames::Never("test".to_string())
    }

    #[test]
    fn changes_file_and_names_rule() {
        let rector = Rector::new(vec![Box::new(AssertNotOperator::default())]);
        let Outcome::Changed { output, rules, .. } = process(
            &rector,
            Path::new("test.php"),
            SOURCE.as_bytes(),
            &never(),
            &RuleSkips::default(),
        ) else {
            panic!("expected a change");
        };
        assert_eq!(rules, vec!["assert-not-operator"]);
        assert_eq!(
            output,
            SOURCE
                .replace("assertTrue(!$value)", "assertFalse($value)")
                .into_bytes()
        );
    }

    fn config_rule_names(config: &RectorConfig) -> Result<Vec<&'static str>, String> {
        let mut data = ProjectCollector::default().finish();
        let rules = config_rules(&[], &config.rules, config, &mut data, false)?;
        Ok(rules.iter().map(|rule| rule.name()).collect())
    }

    #[test]
    fn runs_the_rules_of_rectors_own_tests_in_config_order() {
        let config = RectorConfig {
            rules: vec!["remove-index1".to_string(), "change-last-index1".to_string()],
            ..RectorConfig::default()
        };
        assert_eq!(
            config_rule_names(&config),
            Ok(vec!["remove-index1", "change-last-index1"])
        );

        // in no rule list
        let data = ProjectCollector::default().finish();
        assert!(set::rules(&[], &["remove-index1".to_string()], Vec::new(), &data).is_err());
    }

    #[test]
    fn runs_a_config_without_rules_and_rejects_one_with_unported_rules_only() {
        let config = RectorConfig {
            registers_no_rule: true,
            ..RectorConfig::default()
        };
        assert_eq!(config_rule_names(&config), Ok(Vec::new()));
        assert_eq!(
            config_rule_names(&RectorConfig::default()),
            Err("rector.php selects no rule rustor runs".to_string())
        );
    }

    #[test]
    fn leaves_unchanged_and_broken_files() {
        let rector = Rector::new(vec![Box::new(AssertNotOperator::default())]);
        assert_eq!(
            process(
                &rector,
                Path::new("test.php"),
                b"<?php echo 1;\n",
                &never(),
                &RuleSkips::default()
            ),
            Outcome::Unchanged
        );
        assert_eq!(
            process(
                &rector,
                Path::new("test.php"),
                b"<?php function (\n",
                &never(),
                &RuleSkips::default()
            ),
            Outcome::Skipped("parse error")
        );
    }

    #[test]
    fn parses_php7_only_syntax() {
        let arena = Arena::new();
        assert!(
            parse_source(
                &arena,
                b"<?php\nuse A\\Match;\nfunction run(Match $match) { return $name{0}; }\n"
            )
            .is_some()
        );
        assert!(parse_source(&arena, b"<?php match ($a) { 1 => $name{0} };\n").is_none());
    }

    #[test]
    fn prints_coverage_report() {
        let counts = coverage::measure(
            &parse_source(
                &Arena::new(),
                b"<?php\nclass A\n{\n    private $a;\n    public function __construct(int $b, $c) {}\n}\n$d = fn ($e): int => 1;\n",
            )
            .expect("parse"),
        );
        assert_eq!(
            coverage_report(&counts, true, false),
            "Type coverage
  param                  33.3%  (1/3)
    public+protected     50.0%  (1/2)
    private             100.0%  (0/0)
  __construct param      50.0%  (1/2)
  closure param           0.0%  (0/1)
  return                100.0%  (1/1)
    public+protected    100.0%  (0/0)
    private             100.0%  (0/0)
  closure return        100.0%  (1/1)
  property                0.0%  (0/1)
    public+protected    100.0%  (0/0)
    private               0.0%  (0/1)
"
        );
    }

    #[test]
    fn prints_rule_table() {
        assert_eq!(
            rule_table(&[("assert-not-operator", 12), ("add-void-return", 3)], 14),
            "+---------------------+-------+
| Rule                | Files |
+---------------------+-------+
| assert-not-operator |    12 |
| add-void-return     |     3 |
+---------------------+-------+
| Changed files       |    14 |
+---------------------+-------+
"
        );
    }

    #[test]
    fn reads_php_version_root_from_working_directory_first() {
        let root = std::env::temp_dir().join(format!("rustor-php-version-root-{}", std::process::id()));
        let nested = root.join("docs/app");
        fs::create_dir_all(&nested).expect("create directories");
        fs::write(root.join("composer.json"), "{}").expect("write composer.json");
        fs::write(nested.join("composer.json"), "{}").expect("write composer.json");
        let paths = vec![nested.clone()];

        assert_eq!(php_version_root_from(Some(&root), &paths), Some(root.clone()));
        assert_eq!(
            php_version_root_from(Some(&nested.join("..")), &paths),
            fs::canonicalize(&nested).ok()
        );
        assert_eq!(php_version_root_from(None, &paths), fs::canonicalize(&nested).ok());

        fs::remove_dir_all(&root).expect("remove directories");
    }

    #[test]
    fn finds_the_vendor_root_above_a_nested_composer_json() {
        let root = std::env::temp_dir().join(format!("rustor-vendor-root-{}", std::process::id()));
        let nested = root.join("app/bundles");
        fs::create_dir_all(&nested).expect("create directories");
        fs::create_dir_all(root.join("vendor/composer")).expect("create directories");
        fs::write(root.join("composer.json"), "{}").expect("write composer.json");
        fs::write(root.join("app/composer.json"), "{}").expect("write composer.json");
        fs::write(root.join("vendor/composer/autoload_psr4.php"), "<?php").expect("write autoload_psr4.php");

        assert_eq!(importnames::vendor_root(&nested), fs::canonicalize(&root).ok());

        fs::remove_dir_all(&root).expect("remove directories");
    }

    #[test]
    fn skips_vendor_and_git_ignored_paths_but_not_given_files() {
        let root = std::env::temp_dir().join(format!("rustor-collect-{}", std::process::id()));
        fs::create_dir_all(root.join("src/build")).expect("create directories");
        fs::create_dir_all(root.join("sut/core")).expect("create directories");
        fs::create_dir_all(root.join("vendor/lib")).expect("create directories");
        fs::write(root.join(".gitignore"), "/sut/core\n").expect("write .gitignore");
        fs::write(root.join("src/.gitignore"), "build/\n").expect("write .gitignore");
        for file in [
            "a.php",
            "src/b.php",
            "src/build/c.php",
            "sut/core/d.php",
            "vendor/lib/e.php",
            "src/f.txt",
        ] {
            fs::write(root.join(file), "<?php\n").expect("write file");
        }

        let mut files = Vec::new();
        collect_php_files(&root, &mut files).expect("collect");
        collect_php_files(&root.join("sut/core/d.php"), &mut files).expect("collect");
        files.sort();
        assert_eq!(
            files,
            vec![root.join("a.php"), root.join("src/b.php"), root.join("sut/core/d.php")]
        );

        fs::remove_dir_all(&root).expect("remove directories");
    }

    #[test]
    fn prints_unified_diff() {
        let diff = unified_diff("a.php", b"<?php\n$a = 1;\n", b"<?php\n$a = 2;\n");
        assert_eq!(
            diff,
            "--- a.php\n+++ a.php\n@@ -1,2 +1,2 @@\n <?php\n-$a = 1;\n+$a = 2;\n"
        );
    }
}
