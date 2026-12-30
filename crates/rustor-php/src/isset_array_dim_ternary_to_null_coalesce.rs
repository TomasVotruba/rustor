//! Rewrites an `isset()` ternary over an array subscript into the null
//! coalescing operator `??` (requires PHP 7.0+).

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::{issetcoalesce, nodewalk};

/// Replaces the array-subscript `isset()` ternary with `??`.
#[derive(Default)]
pub struct IssetArrayDimTernaryToNullCoalesce {
    php_version: Option<Version>,
}

impl IssetArrayDimTernaryToNullCoalesce {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        IssetArrayDimTernaryToNullCoalesce {
            php_version: Some(php_version),
        }
    }
}

impl Rule for IssetArrayDimTernaryToNullCoalesce {
    fn name(&self) -> &'static str {
        "isset-array-dim-ternary-to-null-coalesce"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["isset"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        nodewalk::replace(root, &mut |node| {
            let replacement = issetcoalesce::convert(arena, node, &is_array_dim_fetch);
            changed |= replacement.is_some();
            replacement
        });
        changed
    }
}

/// Whether the tested expression is outermost an array subscript.
fn is_array_dim_fetch(tested: &Node<'_>) -> bool {
    matches!(tested, Node::ExprArrayDimFetch(_))
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::IssetArrayDimTernaryToNullCoalesce;
    use rustor_base::testing::assert_rule;

    fn assert(source: &str, expected: &str) {
        assert_rule(&IssetArrayDimTernaryToNullCoalesce::new(), source, expected);
    }

    #[test]
    fn rewrites_an_array_subscript_ternary() {
        assert(
            r#"<?php $name = isset($row['name']) ? $row['name'] : 'anonymous';"#,
            r#"<?php $name = $row['name'] ?? 'anonymous';"#,
        );
    }

    #[test]
    fn rewrites_a_subscript_ternary_of_a_static_property() {
        assert(
            "<?php return isset(self::$tree[$parent->id]) ? self::$tree[$parent->id] : [];",
            "<?php return self::$tree[$parent->id] ?? [];",
        );
        assert(
            "<?php return isset(static::$reasons[$exitCode]) ? static::$reasons[$exitCode] : 'Unknown';",
            "<?php return static::$reasons[$exitCode] ?? 'Unknown';",
        );
        assert(
            "<?php $a = isset(static::$statuses[$this->_code]) ? static::$statuses[$this->_code] : '';",
            "<?php $a = static::$statuses[$this->_code] ?? '';",
        );
        let source = "<?php $a = isset($class::$tree[1]) ? $class::$tree[1] : [];";
        assert(source, source);
    }

    #[test]
    fn flattens_a_chained_subscript_ternary() {
        assert(
            r#"<?php $result = isset($first['nr']) ? $first['nr'] : (isset($second['nr']) ? $second['nr'] : null);"#,
            r#"<?php $result = $first['nr'] ?? $second['nr'] ?? null;"#,
        );
    }

    #[test]
    fn flattens_a_three_deep_chained_subscript_ternary() {
        assert(
            r#"<?php $value = isset($a['x']) ? $a['x'] : (isset($b['x']) ? $b['x'] : (isset($c['x']) ? $c['x'] : null));"#,
            r#"<?php $value = $a['x'] ?? $b['x'] ?? $c['x'] ?? null;"#,
        );
    }

    #[test]
    fn keeps_parentheses_around_a_non_isset_else_ternary() {
        assert(
            r#"<?php $value = isset($a['x']) ? $a['x'] : ($b ? $c : $d);"#,
            r#"<?php $value = $a['x'] ?? ($b ? $c : $d);"#,
        );
    }

    #[test]
    fn rewrites_a_nested_subscript_ternary() {
        assert(
            r#"<?php $value = isset($config['db']['host']) ? $config['db']['host'] : 'localhost';"#,
            r#"<?php $value = $config['db']['host'] ?? 'localhost';"#,
        );
    }

    #[test]
    fn rewrites_a_variable_subscript_ternary() {
        assert(
            r#"<?php $value = isset($rows[$index]) ? $rows[$index] : null;"#,
            r#"<?php $value = $rows[$index] ?? null;"#,
        );
    }

    #[test]
    fn rewrites_inside_a_return() {
        assert(
            r#"<?php function run($row) { return isset($row['id']) ? $row['id'] : 0; }"#,
            r#"<?php function run($row) { return $row['id'] ?? 0; }"#,
        );
    }

    #[test]
    fn rewrites_a_property_subscript_ternary() {
        assert(
            r#"<?php $value = isset($this->config['db']) ? $this->config['db'] : [];"#,
            r#"<?php $value = $this->config['db'] ?? [];"#,
        );
    }

    #[test]
    fn leaves_a_plain_variable_ternary_untouched() {
        assert(
            r#"<?php $value = isset($input) ? $input : 'default';"#,
            r#"<?php $value = isset($input) ? $input : 'default';"#,
        );
    }

    #[test]
    fn leaves_a_property_fetch_ternary_untouched() {
        assert(
            r#"<?php $value = isset($this->config) ? $this->config : [];"#,
            r#"<?php $value = isset($this->config) ? $this->config : [];"#,
        );
    }

    #[test]
    fn leaves_a_differently_quoted_key_untouched() {
        assert(
            r#"<?php $value = isset($row['name']) ? $row["name"] : 'default';"#,
            r#"<?php $value = isset($row['name']) ? $row["name"] : 'default';"#,
        );
    }

    #[test]
    fn leaves_a_multi_variable_isset_untouched() {
        assert(
            r#"<?php $value = isset($a['x'], $b) ? $a['x'] : 'default';"#,
            r#"<?php $value = isset($a['x'], $b) ? $a['x'] : 'default';"#,
        );
    }

    #[test]
    fn leaves_a_negated_isset_untouched() {
        assert(
            r#"<?php $value = ! isset($row['name']) ? 'default' : $row['name'];"#,
            r#"<?php $value = ! isset($row['name']) ? 'default' : $row['name'];"#,
        );
    }

    #[test]
    fn leaves_a_side_effecting_subscript_untouched() {
        assert(
            r#"<?php $value = isset($rows[$index++]) ? $rows[$index++] : null;"#,
            r#"<?php $value = isset($rows[$index++]) ? $rows[$index++] : null;"#,
        );
    }

    #[test]
    fn leaves_an_empty_check_untouched() {
        assert(
            r#"<?php $value = empty($input['x']) ? 'default' : $input['x'];"#,
            r#"<?php $value = empty($input['x']) ? 'default' : $input['x'];"#,
        );
    }

    #[test]
    fn keeps_indentation_of_a_multiline_ternary() {
        assert(
            r#"<?php
$value = isset($row['name'])
    ? $row['name']
    : 'anonymous';"#,
            r#"<?php
$value = $row['name']
    ?? 'anonymous';"#,
        );
    }
    #[test]
    fn skips_old_version() {
        let source = "<?php $value = isset($row['name']) ? $row['name'] : 'default';";
        assert_rule(
            &IssetArrayDimTernaryToNullCoalesce::with_version(Version::new(5, 6)),
            source,
            source,
        );
    }
}
