//! Reads the lowest PHP version a project supports from `require.php` or `config.platform.php` in its composer.json,
//! and its package versions.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use php_parser::version::Version;

/// The lowest PHP version of root/composer.json, see [`min_php_version_with_source`].
pub fn min_php_version(root: &Path) -> Option<Version> {
    min_php_version_with_source(root).map(|(version, _)| version)
}

/// The lowest PHP version of root/composer.json and where it comes from: `require.php`, or `config.platform.php`
/// without it, as Rector reads it.
pub fn min_php_version_with_source(root: &Path) -> Option<(Version, &'static str)> {
    let json = read_json(&root.join("composer.json"))?;
    php_version_of(&json)
}

fn php_version_of(json: &serde_json::Value) -> Option<(Version, &'static str)> {
    if let Some(constraint) = json.get("require").and_then(|require| require.get("php")?.as_str()) {
        return lowest_version(constraint).map(|version| (version, "require.php in composer.json"));
    }
    let platform = json.get("config")?.get("platform")?.get("php")?.as_str()?;
    lowest_version(platform).map(|version| (version, "config.platform.php in composer.json"))
}

/// The lowest `major.minor` of a constraint such as `>=8.2`, `^7.4 || ^8.0` or `~8.1.0`.
fn lowest_version(constraint: &str) -> Option<Version> {
    lowest_release(constraint).map(|[major, minor, _]| Version::new(major, minor))
}

/// The `major.minor.patch` of a package.
pub type Release = [u64; 3];

fn lowest_release(constraint: &str) -> Option<Release> {
    constraint
        .split('|')
        .filter_map(|alternative| {
            let bound = alternative
                .split([' ', ','])
                .find(|part| !part.is_empty() && !part.starts_with('<') && !part.starts_with("!="))?;
            release(bound.trim_start_matches(['>', '=', '^', '~', 'v']))
        })
        .min()
}

/// Reads `8.2`, `6.4.1.0` or `10.5.x-dev`, none for a branch as `dev-main`.
fn release(version: &str) -> Option<Release> {
    let mut parts = version.split(['.', '-']);
    let major = parts.next()?.parse().ok()?;
    let mut number = || parts.next().and_then(|part| part.parse().ok()).unwrap_or(0);
    Some([major, number(), number()])
}

/// Whether a release is in a range such as `>=9.0 <11.0` or `^2.0`, from major version 1 up.
pub fn satisfies(version: Release, constraint: &str) -> bool {
    if let Some(lowest) = constraint.strip_prefix('^') {
        return release(lowest).is_some_and(|lowest| version >= lowest && version[0] == lowest[0]);
    }
    constraint
        .split_whitespace()
        .all(|bound| match (bound.strip_prefix(">="), bound.strip_prefix('<')) {
            (Some(lowest), _) => release(lowest).is_some_and(|lowest| version >= lowest),
            (_, Some(next)) => release(next).is_some_and(|next| version < next),
            _ => false,
        })
}

/// The packages `require` of root/composer.json lists.
pub fn required_packages(root: &Path) -> Vec<String> {
    read_json(&root.join("composer.json"))
        .as_ref()
        .and_then(|json| json.get("require")?.as_object())
        .map(|packages| packages.keys().cloned().collect())
        .unwrap_or_default()
}

/// The versions of vendor/composer/installed.json, none without one. As in Rector, a library - any type but "project",
/// a missing one too, as Composer defaults to "library" - counts with the lowest version its composer.json allows.
/// Packages installed by bamarni/composer-bin-plugin in vendor-bin/<name>/vendor are added, the root ones win. So are
/// the ones symfony/symfony ships inside, with its version.
pub fn installed_packages(root: &Path) -> Option<HashMap<String, Release>> {
    let installed = read_json(&root.join("vendor/composer/installed.json"))?;
    let mut packages = read_installed(&installed)?;
    let composer = read_json(&root.join("composer.json")).unwrap_or_default();
    if !composer
        .get("type")
        .and_then(|kind| kind.as_str())
        .is_some_and(|kind| kind == "project")
    {
        for (name, constraint) in ["require", "require-dev"]
            .iter()
            .filter_map(|section| composer.get(section)?.as_object())
            .flatten()
        {
            if let (Some(version), Some(lowest)) =
                (packages.get_mut(name), constraint.as_str().and_then(lowest_release))
            {
                *version = lowest;
            }
        }
    }
    add_symfony_monolith_packages(&installed, &mut packages);
    let target = composer
        .pointer("/extra/bamarni-bin/target-directory")
        .and_then(|directory| directory.as_str())
        .unwrap_or("vendor-bin");
    let mut bins: Vec<_> = fs::read_dir(root.join(target))
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path().join("vendor/composer/installed.json")))
        .collect();
    bins.sort();
    for installed in bins.iter().filter_map(|bin| read_json(bin)) {
        let Some(mut bin_packages) = read_installed(&installed) else {
            continue;
        };
        add_symfony_monolith_packages(&installed, &mut bin_packages);
        for (name, version) in bin_packages {
            packages.entry(name).or_insert(version);
        }
    }
    Some(packages)
}

/// Adds the split packages symfony/symfony replaces, e.g. symfony/console, with its version. One installed on its own
/// wins, and one versioned on its own, e.g. a polyfill, is left out.
fn add_symfony_monolith_packages(installed: &serde_json::Value, packages: &mut HashMap<String, Release>) {
    const MONOLITH: &str = "symfony/symfony";
    let Some(&version) = packages.get(MONOLITH) else {
        return;
    };
    let replaced = installed
        .get("packages")
        .and_then(|packages| packages.as_array())
        .into_iter()
        .flatten()
        .filter(|package| package.get("name").and_then(|name| name.as_str()) == Some(MONOLITH))
        .filter_map(|package| package.get("replace")?.as_object())
        .flatten();
    for (name, replaced_version) in replaced {
        if replaced_version.as_str() == Some("self.version") {
            packages.entry(name.clone()).or_insert(version);
        }
    }
}

fn read_installed(installed: &serde_json::Value) -> Option<HashMap<String, Release>> {
    Some(
        installed
            .get("packages")?
            .as_array()?
            .iter()
            .filter_map(|package| {
                let name = package.get("name")?.as_str()?;
                Some((name.to_string(), release(package.get("version_normalized")?.as_str()?)?))
            })
            .collect(),
    )
}

fn read_json(file: &Path) -> Option<serde_json::Value> {
    serde_json::from_str(&fs::read_to_string(file).ok()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_common_constraints() {
        assert_eq!(lowest_version(">=8.2"), Some(Version::new(8, 2)));
        assert_eq!(lowest_version("^8.1"), Some(Version::new(8, 1)));
        assert_eq!(lowest_version("~8.3.0"), Some(Version::new(8, 3)));
        assert_eq!(lowest_version("8.2.*"), Some(Version::new(8, 2)));
        assert_eq!(lowest_version("^8"), Some(Version::new(8, 0)));
        assert_eq!(lowest_version(">=8.1 <8.5"), Some(Version::new(8, 1)));
    }

    #[test]
    fn satisfies_ranges() {
        assert!(satisfies([2, 72, 0], "^2.0"));
        assert!(!satisfies([1, 39, 0], "^2.0"));
        assert!(!satisfies([3, 0, 0], "^2.0"));
        assert!(satisfies([10, 5, 0], ">=9.0 <11.0"));
        assert!(!satisfies([11, 0, 0], ">=9.0 <11.0"));
    }

    #[test]
    fn takes_the_lowest_alternative() {
        assert_eq!(lowest_version("^8.0 || ^7.4"), Some(Version::new(7, 4)));
        assert_eq!(lowest_version("^7.2|^8.0"), Some(Version::new(7, 2)));
    }

    #[test]
    fn falls_back_to_the_platform_php_version() {
        let json = serde_json::json!({"config": {"platform": {"php": "8.3"}}});
        assert_eq!(
            php_version_of(&json),
            Some((Version::new(8, 3), "config.platform.php in composer.json"))
        );

        let json = serde_json::json!({"config": {"platform": {"php": "8.2.12"}}});
        assert_eq!(
            php_version_of(&json).map(|(version, _)| version),
            Some(Version::new(8, 2))
        );
    }

    #[test]
    fn prefers_require_php_over_the_platform() {
        let json = serde_json::json!({"require": {"php": "^8.1"}, "config": {"platform": {"php": "8.3"}}});
        assert_eq!(
            php_version_of(&json),
            Some((Version::new(8, 1), "require.php in composer.json"))
        );
        assert_eq!(php_version_of(&serde_json::json!({})), None);
    }

    #[test]
    fn reads_nothing_without_a_lower_bound() {
        assert_eq!(lowest_version("*"), None);
        assert_eq!(lowest_version("<8.0"), None);
    }

    #[test]
    fn reads_bin_plugin_packages() {
        let root = std::env::temp_dir().join(format!("rustor-composer-bin-plugin-{}", std::process::id()));
        for (file, content) in [
            ("composer.json", r#"{"type": "project"}"#),
            (
                "vendor/composer/installed.json",
                r#"{"packages": [{"name": "symfony/console", "version_normalized": "7.2.0.0"}]}"#,
            ),
            (
                "vendor-bin/phpunit/vendor/composer/installed.json",
                r#"{"packages": [{"name": "phpunit/phpunit", "version_normalized": "12.1.0.0"}, {"name": "symfony/console", "version_normalized": "6.4.0.0"}]}"#,
            ),
        ] {
            let file = root.join(file);
            fs::create_dir_all(file.parent().expect("parent")).expect("create directory");
            fs::write(file, content).expect("write file");
        }
        let packages = installed_packages(&root).expect("reads");
        fs::remove_dir_all(&root).expect("remove directory");
        assert_eq!(packages.get("phpunit/phpunit"), Some(&[12, 1, 0]));
        assert_eq!(packages.get("symfony/console"), Some(&[7, 2, 0]));
    }

    #[test]
    fn reads_packages_replaced_by_the_symfony_monolith() {
        let root = std::env::temp_dir().join(format!("rustor-composer-symfony-monolith-{}", std::process::id()));
        for (file, content) in [
            (
                "composer.json",
                r#"{"type": "project", "require": {"symfony/symfony": "^5.4"}}"#,
            ),
            (
                "vendor/composer/installed.json",
                r#"{"packages": [
                    {"name": "symfony/symfony", "version_normalized": "5.4.40.0", "replace": {
                        "symfony/console": "self.version",
                        "symfony/validator": "self.version",
                        "symfony/polyfill-php80": "*"
                    }},
                    {"name": "symfony/console", "version_normalized": "5.4.10.0"},
                    {"name": "symfony/service-contracts", "version_normalized": "2.5.3.0"}
                ]}"#,
            ),
        ] {
            let file = root.join(file);
            fs::create_dir_all(file.parent().expect("parent")).expect("create directory");
            fs::write(file, content).expect("write file");
        }
        let packages = installed_packages(&root).expect("reads");
        fs::remove_dir_all(&root).expect("remove directory");
        assert_eq!(packages.get("symfony/validator"), Some(&[5, 4, 40]));
        assert_eq!(packages.get("symfony/console"), Some(&[5, 4, 10]));
        assert_eq!(packages.get("symfony/service-contracts"), Some(&[2, 5, 3]));
        assert_eq!(packages.get("symfony/polyfill-php80"), None);
    }
}
