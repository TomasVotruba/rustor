//! `rustor run` without sets and rules runs the rector.php of the working directory.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const SOURCE: &str = "<?php\n\nfunction run(array $items): void\n{\n    foreach ($items as $key => $item) {\n        echo $item;\n    }\n}\n";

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
fn warns_about_a_configured_rule_and_runs_the_others() {
    let root = project(
        "configured",
        &[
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
        summary.contains("ClassPropertyAssignToConstructorPromotionRector is not run with its configuration"),
        "{summary}"
    );
    assert_eq!(
        fs::read_to_string(root.join("src/A.php")).expect("read file"),
        SOURCE.replace("$key => ", "")
    );
    fs::remove_dir_all(&root).expect("remove directory");
}

#[test]
fn fails_without_config() {
    let root = project("none", &[("src/A.php", SOURCE)]);
    let output = rustor(&root, &[]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("no rector.php in "));
    fs::remove_dir_all(&root).expect("remove directory");
}
