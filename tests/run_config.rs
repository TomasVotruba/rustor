//! `rustor run` without sets and rules runs the rector.php of the working directory.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const SOURCE: &str = "<?php\n\nfunction run(array $items): void\n{\n    foreach ($items as $key => $item) {\n        echo $item;\n    }\n}\n";

const PROMOTABLE: &str = "<?php\n\nclass Point\n{\n    private int $x;\n\n    public function __construct(int $x)\n    {\n        $this->x = $x;\n    }\n}\n";

fn project(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = std::env::temp_dir().join(format!("rustor-run-config-{name}-{}", std::process::id()));
    for (file, content) in files {
        let file = root.join(file);
        fs::create_dir_all(file.parent().expect("parent")).expect("create directory");
        fs::write(file, content).expect("write file");
    }
    root
}

fn rustor(root: &Path, arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rustor"))
        .arg("run")
        .args(arguments)
        .current_dir(root)
        .output()
        .expect("run rustor")
}

#[test]
fn runs_the_config_and_lets_paths_replace_its_paths() {
    let root = project(
        "config",
        &[
            (
                "rector.php",
                "<?php\nreturn \\Rector\\Config\\RectorConfig::configure()\n    ->withPaths([__DIR__ . '/src'])\n    \
                 ->withSkip([__DIR__ . '/src/Skipped.php'])\n    ->withDeadCodeLevel(0)\n    ->withFluentCallNewLine();\n",
            ),
            ("src/A.php", SOURCE),
            ("src/Skipped.php", SOURCE),
            ("tests/B.php", SOURCE),
        ],
    );

    let dry_run = rustor(&root, &["--dry-run"]);
    let diff = String::from_utf8_lossy(&dry_run.stdout).into_owned();
    let summary = String::from_utf8_lossy(&dry_run.stderr).into_owned();
    assert!(dry_run.status.success(), "{summary}");
    assert!(diff.contains("--- src/A.php"), "{diff}");
    assert!(!diff.contains("Skipped.php") && !diff.contains("tests/B.php"), "{diff}");
    assert!(
        summary.contains("warning: rector.php: withFluentCallNewLine() is not supported\n"),
        "{summary}"
    );

    assert!(rustor(&root, &["tests"]).status.success());
    let read = |file: &str| fs::read_to_string(root.join(file)).expect("read file");
    assert_eq!(read("tests/B.php"), SOURCE.replace("$key => ", ""));
    assert_eq!(read("src/A.php"), SOURCE);

    // a given rule runs alone
    let single = rustor(&root, &["--rule", "remove-dead-loop", "src"]);
    assert!(single.status.success());
    assert!(!String::from_utf8_lossy(&single.stderr).contains("warning"));
    assert_eq!(read("src/A.php"), SOURCE);

    fs::remove_dir_all(&root).expect("remove directory");
}

#[test]
fn reads_no_project_data_from_skipped_paths() {
    let service =
        "<?php\n\nfinal class Service\n{\n    public function __construct(private bool $enabled)\n    {\n    }\n}\n";
    let root = project(
        "skipped-data",
        &[
            (
                "rector.php",
                "<?php\nreturn \\Rector\\Config\\RectorConfig::configure()\n    ->withPaths([__DIR__ . '/src'])\n    \
                 ->withSkip(['*/Tests/*'])\n    \
                 ->withRules([\\Rector\\Php81\\Rector\\Property\\ReadOnlyPropertyRector::class]);\n",
            ),
            ("src/Service.php", service),
            (
                "src/Tests/ServiceTest.php",
                "<?php\n\n$enabled = new \\ReflectionProperty(Service::class, 'enabled');\n$enabled->setValue($service, false);\n",
            ),
        ],
    );
    let output = rustor(&root, &[]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(
        fs::read_to_string(root.join("src/Service.php")).expect("read file"),
        service.replace("private bool", "private readonly bool")
    );
    fs::remove_dir_all(&root).expect("remove directory");
}

#[test]
fn warns_about_a_configured_rule_and_runs_the_others() {
    let root = project(
        "configured",
        &[
            ("src/Point.php", PROMOTABLE),
            (
                "rector.php",
                "<?php\nreturn \\Rector\\Config\\RectorConfig::configure()\n    ->withPaths([__DIR__ . '/src'])\n    \
                 ->withDeadCodeLevel(0)\n    \
                 ->withRules([\\Rector\\Php80\\Rector\\Class_\\ClassPropertyAssignToConstructorPromotionRector::class])\n    \
                 ->withConfiguredRule(\\Rector\\Php80\\Rector\\Class_\\ClassPropertyAssignToConstructorPromotionRector::class, load());\n",
            ),
            ("src/A.php", SOURCE),
        ],
    );
    let output = rustor(&root, &[]);
    let summary = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "{summary}");
    assert!(
        summary.contains("cannot read the configuration of")
            && summary.contains("ClassPropertyAssignToConstructorPromotionRector"),
        "{summary}"
    );
    assert_eq!(
        fs::read_to_string(root.join("src/A.php")).expect("read file"),
        SOURCE.replace("$key => ", "")
    );
    // not run without its configuration either
    assert_eq!(
        fs::read_to_string(root.join("src/Point.php")).expect("read file"),
        PROMOTABLE
    );
    fs::remove_dir_all(&root).expect("remove directory");
}

#[test]
fn runs_configured_rules_next_to_the_others() {
    let config = |rules: &str| {
        format!(
            "<?php\nreturn \\Rector\\Config\\RectorConfig::configure()\n    ->withPaths([__DIR__ . '/src'])\n    {rules}\n    \
             ->withConfiguredRule(\\Rector\\Renaming\\Rector\\FuncCall\\RenameFunctionRector::class, ['old_run' => 'new_run']);\n"
        )
    };
    let source = SOURCE.replace("echo $item;", "old_run($item);");
    let renamed = source.replace("old_run(", "new_run(");
    for (name, rules, expected) in [
        ("alone", "", renamed.clone()),
        ("next-to", "->withDeadCodeLevel(0)", renamed.replace("$key => ", "")),
        (
            "skipped",
            "->withDeadCodeLevel(0)->withSkip([\\Rector\\Renaming\\Rector\\FuncCall\\RenameFunctionRector::class])",
            source.replace("$key => ", ""),
        ),
    ] {
        // rector.dist.php is read as well
        let root = project(name, &[("rector.dist.php", &config(rules)), ("src/A.php", &source)]);
        let run = rustor(&root, &[]);
        let summary = String::from_utf8_lossy(&run.stderr).into_owned();
        assert!(run.status.success(), "{name}: {summary}");
        assert!(!summary.contains("warning"), "{name}: {summary}");
        assert_eq!(
            fs::read_to_string(root.join("src/A.php")).expect("read file"),
            expected,
            "{name}"
        );
        fs::remove_dir_all(&root).expect("remove directory");
    }
}

#[test]
fn imports_added_names_as_the_file_does() {
    let importing = "<?php\n\nnamespace App;\n\nuse App\\Models\\Photo;\n\n$make = fn () => new Photo();\n";
    let qualified = "<?php\n\nnamespace App;\n\n$make = fn () => new \\App\\Models\\Photo();\n";
    let config = |calls: &str| {
        format!(
            "<?php\nreturn \\Rector\\Config\\RectorConfig::configure()\n    ->withPaths([__DIR__ . '/src'])\n    \
             ->withPreparedSets(typeDeclarations: true){calls};\n"
        )
    };
    for (name, calls, source, type_name) in [
        ("qualified", "", qualified, "\\App\\Models\\Photo"),
        ("imported", "", importing, "Photo"),
        ("import-names", "\n    ->withImportNames()", importing, "Photo"),
    ] {
        let root = project(name, &[("rector.php", &config(calls)), ("src/A.php", source)]);
        assert!(rustor(&root, &[]).status.success());
        let output = fs::read_to_string(root.join("src/A.php")).expect("read file");
        assert_eq!(output, source.replace("fn ()", &format!("fn (): {type_name}")));
        fs::remove_dir_all(root).expect("clean up");
    }
}

#[test]
fn imports_names_and_removes_unused_imports_in_every_file() {
    let source = "<?php\n\nnamespace App;\n\nuse App\\Models\\Unused;\n\nnew \\App\\Models\\Photo();\n";
    let config = |calls: &str| {
        format!("<?php\nreturn static function (\\Rector\\Config\\RectorConfig $rectorConfig): void {{\n{calls}}};\n")
    };
    for (name, calls, expected) in [
        (
            "import-names",
            "    $rectorConfig->importNames();\n",
            "<?php\n\nnamespace App;\n\nuse App\\Models\\Photo;\nuse App\\Models\\Unused;\n\nnew Photo();\n",
        ),
        (
            "remove-unused",
            "    $rectorConfig->removeUnusedImports();\n",
            "<?php\n\nnamespace App;\n\nnew \\App\\Models\\Photo();\n",
        ),
    ] {
        let root = project(name, &[("rector.php", &config(calls)), ("src/A.php", source)]);
        let output = rustor(&root, &["src"]);
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert_eq!(fs::read_to_string(root.join("src/A.php")).expect("read file"), expected);
        fs::remove_dir_all(root).expect("clean up");
    }
}

#[test]
fn skips_importing_names_in_the_skipped_import_paths() {
    let source = "<?php\n\nnamespace App;\n\nuse App\\Models\\Photo;\n\n$make = fn () => new Photo();\n";
    let root = project(
        "skip-imports",
        &[
            (
                "rector.php",
                "<?php\nreturn \\Rector\\Config\\RectorConfig::configure()\n    ->withPaths([__DIR__ . '/src'])\n    \
                 ->withPreparedSets(typeDeclarations: true)\n    ->withImportNames()\n    \
                 ->withSkip(imports: [__DIR__ . '/src/Legacy']);\n",
            ),
            ("src/A.php", source),
            ("src/Legacy/B.php", source),
        ],
    );
    let run = rustor(&root, &[]);
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let read = |file: &str| fs::read_to_string(root.join(file)).expect("read file");
    assert_eq!(read("src/A.php"), source.replace("fn ()", "fn (): Photo"));
    assert_eq!(
        read("src/Legacy/B.php"),
        source.replace("fn ()", "fn (): \\App\\Models\\Photo")
    );
    fs::remove_dir_all(root).expect("clean up");
}

#[test]
fn skips_importing_and_removing_imports_in_the_skipped_import_paths() {
    let source = "<?php\n\nnamespace App;\n\nuse App\\Models\\Unused;\n\nnew \\App\\Models\\Photo();\n";
    let root = project(
        "skip-imports-only",
        &[
            (
                "rector.php",
                "<?php\nreturn \\Rector\\Config\\RectorConfig::configure()\n    ->withPaths([__DIR__ . '/src'])\n    \
                 ->withImportNames(removeUnusedImports: true)\n    ->withSkip(imports: ['*/Legacy/*']);\n",
            ),
            ("src/A.php", source),
            ("src/Legacy/B.php", source),
        ],
    );
    let run = rustor(&root, &[]);
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let read = |file: &str| fs::read_to_string(root.join(file)).expect("read file");
    assert_eq!(
        read("src/A.php"),
        "<?php\n\nnamespace App;\n\nuse App\\Models\\Photo;\n\nnew Photo();\n"
    );
    assert_eq!(read("src/Legacy/B.php"), source);
    fs::remove_dir_all(root).expect("clean up");
}

#[test]
fn keeps_annotations_of_the_skipped_attributes() {
    let source = "<?php\n\nnamespace App;\n\nuse Doctrine\\ORM\\Mapping as ORM;\n\n/**\n * @ORM\\Entity\n * @ORM\\Table(name=\"photos\")\n */\nclass Photo\n{\n}\n";
    let root = project(
        "skip-attributes",
        &[
            (
                "rector.php",
                "<?php\nuse Rector\\Php80\\Rector\\Class_\\AnnotationToAttributeRector;\nuse Rector\\Php80\\ValueObject\\AnnotationToAttribute;\n\n\
                 return \\Rector\\Config\\RectorConfig::configure()\n    ->withPaths([__DIR__ . '/src'])\n    \
                 ->withPhpVersion(\\Rector\\ValueObject\\PhpVersion::PHP_80)\n    \
                 ->withConfiguredRule(AnnotationToAttributeRector::class, [\n        \
                 new AnnotationToAttribute('Doctrine\\ORM\\Mapping\\Entity'),\n        \
                 new AnnotationToAttribute('Doctrine\\ORM\\Mapping\\Table'),\n    ])\n    \
                 ->withSkip(attributes: ['\\Doctrine\\ORM\\Mapping\\Table']);\n",
            ),
            ("src/Photo.php", source),
        ],
    );
    let run = rustor(&root, &[]);
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    assert_eq!(
        fs::read_to_string(root.join("src/Photo.php")).expect("read file"),
        "<?php\n\nnamespace App;\n\nuse Doctrine\\ORM\\Mapping as ORM;\n\n/**\n * @ORM\\Table(name=\"photos\")\n */\n#[ORM\\Entity]\nclass Photo\n{\n}\n"
    );
    fs::remove_dir_all(root).expect("clean up");
}

#[test]
fn fails_without_config() {
    let root = project("none", &[("src/A.php", SOURCE)]);
    let output = rustor(&root, &[]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("no rector.php in "));
    fs::remove_dir_all(&root).expect("remove directory");
}

#[test]
fn sets_and_rules_need_the_package_version() {
    let source = "<?php\n\nuse Symfony\\Component\\Uid\\Ulid;\n\n$valid = Ulid::isValid($value);\n";
    let changed = source.replace("$value)", "$value, Ulid::FORMAT_BASE_32)");
    let installed = r#"{"packages": [{"name": "symfony/uid", "version_normalized": "8.2.0.0"}]}"#;
    let library = r#"{"type": "symfony-bundle", "require": {"symfony/uid": "^6.4|^7.0|^8.0"}}"#;
    let new_library = r#"{"type": "symfony-bundle", "require": {"symfony/uid": "^8.1"}}"#;
    // Composer defaults a missing type to "library"
    let no_type = r#"{"require": {"symfony/uid": "^6.4|^7.0|^8.0"}}"#;
    let application = r#"{"type": "project", "require": {"symfony/uid": "^8.0"}}"#;
    for (name, composer, installed, expected) in [
        ("low-library", library, Some(installed), source),
        ("new-library", new_library, Some(installed), changed.as_str()),
        ("no-type", no_type, Some(installed), source),
        ("application", application, Some(installed), changed.as_str()),
        ("no-vendor", library, None, changed.as_str()),
    ] {
        for (option, value) in [
            ("--set", "symfony-composer-based"),
            ("--rule", "AddFormatArgumentToIsValidRector"),
        ] {
            let mut files = vec![("composer.json", composer), ("src/A.php", source)];
            files.extend(installed.map(|installed| ("vendor/composer/installed.json", installed)));
            let root = project(&format!("{name}{option}"), &files);
            let run = rustor(&root, &[option, value, "src"]);
            let summary = String::from_utf8_lossy(&run.stderr).into_owned();
            assert!(run.status.success(), "{name} {option}: {summary}");
            assert_eq!(
                fs::read_to_string(root.join("src/A.php")).expect("read file"),
                expected,
                "{name} {option}: {summary}"
            );
            fs::remove_dir_all(&root).expect("remove directory");
        }
    }
}

#[test]
fn passes_the_symfony_container_to_the_rules() {
    let services = "<?php\n\nuse Symfony\\Component\\DependencyInjection\\Loader\\Configurator\\ContainerConfigurator;\n\n\
                    return static function (ContainerConfigurator $configurator): void {\n    \
                    $configurator->services()->set('unique_name', App\\UniqueType::class);\n};\n";
    let container = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<container xmlns=\"http://symfony.com/schema/dic/services\">\n  \
                     <services>\n    <service id=\"unique_name\" class=\"App\\UniqueType\"/>\n  </services>\n</container>\n";
    let config = "<?php\nreturn \\Rector\\Config\\RectorConfig::configure()\n    ->withPaths([__DIR__ . '/config'])\n    \
                  ->withRules([\\Rector\\Symfony\\Configs\\Rector\\Closure\\ServiceSetStringNameToClassNameRector::class])\n    \
                  ->withSymfonyContainerXml(__DIR__ . '/var/container.xml');\n";
    for (name, files, expected) in [
        (
            "container",
            vec![("var/container.xml", container)],
            services.replace("'unique_name'", "'app\\uniquetype'"),
        ),
        ("no-container", Vec::new(), services.to_string()),
    ] {
        let mut files = files;
        files.extend([("rector.php", config), ("config/services.php", services)]);
        let root = project(name, &files);
        let run = rustor(&root, &[]);
        let summary = String::from_utf8_lossy(&run.stderr).into_owned();
        assert!(run.status.success(), "{name}: {summary}");
        assert_eq!(
            summary.contains("container.xml: No such file or directory"),
            name == "no-container",
            "{name}: {summary}"
        );
        assert_eq!(
            fs::read_to_string(root.join("config/services.php")).expect("read file"),
            expected,
            "{name}"
        );
        fs::remove_dir_all(&root).expect("remove directory");
    }
}

#[test]
fn skips_a_config_of_only_rules_bound_to_missing_package_versions() {
    let rector_php = "<?php\n\nreturn Rector\\Config\\RectorConfig::configure()\n    ->withPaths([__DIR__ . '/src'])\n    ->withComposerBased(codeception: true);\n";
    let root = project(
        "version-bound-only",
        &[("rector.php", rector_php), ("src/A.php", SOURCE)],
    );
    let run = rustor(&root, &[]);
    let summary = String::from_utf8_lossy(&run.stderr).into_owned();
    assert!(run.status.success(), "{summary}");
    assert_eq!(fs::read_to_string(root.join("src/A.php")).expect("read file"), SOURCE);
    fs::remove_dir_all(&root).expect("remove directory");
}

#[test]
fn keeps_the_tag_of_the_array_a_magic_method_was_typed_with_in_the_same_run() {
    let root = project(
        "magic-array-tag",
        &[
            (
                "rector.php",
                "<?php\nreturn \\Rector\\Config\\RectorConfig::configure()\n    ->withPaths([__DIR__ . '/src'])\n    \
                 ->withRules([\n        \
                 \\Rector\\TypeDeclaration\\Rector\\ClassMethod\\KnownMagicClassMethodTypeRector::class,\n        \
                 \\Rector\\DeadCode\\Rector\\ClassMethod\\RemoveUselessParamTagRector::class,\n    ]);\n",
            ),
            (
                "src/Proxy.php",
                "<?php\n\nclass Proxy\n{\n    /**\n     * @param  string  $method\n     * @param  array  $parameters\n     \
                 * @return mixed\n     */\n    public function __call($method, $parameters)\n    {\n    }\n}\n",
            ),
        ],
    );
    let read = || fs::read_to_string(root.join("src/Proxy.php")).expect("read file");
    let typed = "<?php\n\nclass Proxy\n{\n    /**\n     * @param  array  $parameters\n     * @return mixed\n     */\n    \
                 public function __call(string $method, array $parameters)\n    {\n    }\n}\n";

    // Rector builds the added `array` as a class name, which its tag rule reads as mixed
    assert!(rustor(&root, &[]).status.success());
    assert_eq!(read(), typed);

    // the next run reads the declared array
    assert!(rustor(&root, &[]).status.success());
    assert_eq!(read(), typed.replace("     * @param  array  $parameters\n", ""));
}

#[test]
fn types_a_method_by_the_bool_comparison_it_returns_before_simplifying_it() {
    let method = |return_type: &str, returned: &str| {
        format!(
            "<?php\n\nfinal class Files\n{{\n    public function move($from, $to){return_type}\n    {{\n        \
             if ($to === '') {{\n            return false;\n        }}\n\n        return {returned};\n    }}\n}}\n"
        )
    };
    let root = project(
        "bool-comparison-order",
        &[
            (
                "rector.php",
                "<?php\nreturn \\Rector\\Config\\RectorConfig::configure()\n    ->withPaths([__DIR__ . '/src'])\n    \
                 ->withRules([\n        \
                 \\Rector\\CodeQuality\\Rector\\Identical\\SimplifyBoolIdenticalTrueRector::class,\n        \
                 \\Rector\\TypeDeclaration\\Rector\\ClassMethod\\BoolReturnTypeFromBooleanConstAndStrictReturnsRector::class,\n    \
                 ]);\n",
            ),
            ("src/Files.php", &method("", "@rename($from, $to) === true")),
        ],
    );

    assert!(rustor(&root, &[]).status.success());
    assert_eq!(
        fs::read_to_string(root.join("src/Files.php")).expect("read file"),
        method(": bool", "@rename($from, $to)")
    );
}

#[test]
fn prints_an_unwrapped_if_as_inserted_once_the_statements_after_it_go() {
    let function = |body: &str| format!("<?php\n\nfunction toArray(\\Traversable $other)\n{{\n    echo 1;\n{body}}}\n");
    let root = project(
        "unwrapped-if-tail",
        &[
            (
                "rector.php",
                "<?php\nreturn \\Rector\\Config\\RectorConfig::configure()\n    ->withPaths([__DIR__ . '/src'])\n    \
                 ->withRules([\n        \
                 \\Rector\\DeadCode\\Rector\\If_\\RemoveAlwaysTrueIfConditionRector::class,\n        \
                 \\Rector\\DeadCode\\Rector\\Stmt\\RemoveUnreachableStatementRector::class,\n    ]);\n",
            ),
            (
                "src/functions.php",
                &function(
                    "\n    if ($other instanceof \\Traversable) {\n        return iterator_to_array($other);\n    }\n\n    \
                     return (array) $other;\n",
                ),
            ),
        ],
    );

    assert!(rustor(&root, &[]).status.success());
    assert_eq!(
        fs::read_to_string(root.join("src/functions.php")).expect("read file"),
        function("    return iterator_to_array($other);\n")
    );
}
