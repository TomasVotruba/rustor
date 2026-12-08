//! Reads the lowest PHP version a project supports from `require.php` in its composer.json.

use std::fs;
use std::path::Path;

use php_parser::version::Version;

/// The lowest PHP version `require.php` of root/composer.json allows, none without one.
pub fn min_php_version(root: &Path) -> Option<Version> {
    let content = fs::read_to_string(root.join("composer.json")).ok()?;
    let json: serde_json::Value = serde_json::from_str(&content).ok()?;
    lowest_version(json.get("require")?.get("php")?.as_str()?)
}

/// The lowest `major.minor` of a constraint such as `>=8.2`, `^7.4 || ^8.0` or `~8.1.0`.
fn lowest_version(constraint: &str) -> Option<Version> {
    constraint
        .split('|')
        .filter_map(|alternative| {
            let bound = alternative
                .split([' ', ','])
                .find(|part| !part.is_empty() && !part.starts_with('<') && !part.starts_with("!="))?;
            let number = bound.trim_start_matches(['>', '=', '^', '~', 'v']);
            let mut parts = number.split('.');
            let major = parts.next()?.parse().ok()?;
            let minor = parts.next().and_then(|minor| minor.parse().ok()).unwrap_or(0);
            Some(Version::new(major, minor))
        })
        .min()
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
    fn takes_the_lowest_alternative() {
        assert_eq!(lowest_version("^8.0 || ^7.4"), Some(Version::new(7, 4)));
        assert_eq!(lowest_version("^7.2|^8.0"), Some(Version::new(7, 2)));
    }

    #[test]
    fn reads_nothing_without_a_lower_bound() {
        assert_eq!(lowest_version("*"), None);
        assert_eq!(lowest_version("<8.0"), None);
    }
}
