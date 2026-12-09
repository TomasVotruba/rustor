//! Tells whether Codeception runs the tests of a project or a class. Its loader
//! reads data providers and dependencies only from docblock tags and its own
//! attributes, never the PHPUnit ones.

use std::fs;
use std::path::Path;

use php_parser::ast::StmtClass;
use php_parser::visitor::nsresolver::resolved_name;

use crate::classresolver::Registry;

/// Where Codeception's own test attributes live.
pub const CODECEPTION_ATTRIBUTES_NAMESPACE: &str = "Codeception\\Attribute\\";
/// The base class of Codeception unit tests.
pub const CODECEPTION_UNIT_CLASS: &str = "Codeception\\Test\\Unit";
/// Codeception's own data provider attribute.
pub const CODECEPTION_DATA_PROVIDER: &str = "Codeception\\Attribute\\DataProvider";

/// Whether the class extends Codeception\Test\Unit, directly or through
/// classes the registry collected.
pub fn is_codeception_test(class: &StmtClass<'_>, class_registry: Option<&Registry>) -> bool {
    let Some(parent) = class.extends.as_ref().and_then(resolved_name) else {
        return false;
    };
    let parent = parent.strip_prefix('\\').unwrap_or(parent);
    parent == CODECEPTION_UNIT_CLASS
        || class_registry.is_some_and(|registry| registry.is_subtype_of(parent, CODECEPTION_UNIT_CLASS))
}

/// Whether the nearest `composer.json` above the file requires
/// `codeception/codeception` and no PHPUnit config sits next to it, so
/// Codeception is the only test runner.
pub fn runs_codeception(file: &Path) -> bool {
    let Ok(file) = std::path::absolute(file) else {
        return false;
    };
    let Some(root) = file
        .ancestors()
        .skip(1)
        .find(|directory| directory.join("composer.json").is_file())
    else {
        return false;
    };
    if ["phpunit.xml", "phpunit.xml.dist", "phpunit.dist.xml"]
        .iter()
        .any(|config| root.join(config).is_file())
    {
        return false;
    }
    let Ok(composer) = fs::read(root.join("composer.json")) else {
        return false;
    };
    let Ok(composer) = serde_json::from_slice::<serde_json::Value>(&composer) else {
        return false;
    };
    ["require", "require-dev"]
        .iter()
        .any(|section| composer[section].get("codeception/codeception").is_some())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::runs_codeception;

    #[test]
    fn detects_codeception_runner() {
        let directory = std::env::temp_dir().join(format!("rustor-codeception-{}", std::process::id()));
        let test_file = directory.join("tests/unit/FooTest.php");
        fs::create_dir_all(directory.join("tests/unit")).expect("temp dir");
        assert!(!runs_codeception(&test_file));

        fs::write(
            directory.join("composer.json"),
            r#"{"require-dev": {"phpunit/phpunit": "^10.5"}}"#,
        )
        .expect("write");
        assert!(!runs_codeception(&test_file));

        fs::write(
            directory.join("composer.json"),
            r#"{"require-dev": {"codeception/codeception": "^5.2.0"}}"#,
        )
        .expect("write");
        assert!(runs_codeception(&test_file));

        fs::write(directory.join("phpunit.xml.dist"), "<phpunit/>").expect("write");
        assert!(!runs_codeception(&test_file));
        fs::remove_dir_all(&directory).expect("cleanup");
    }
}
