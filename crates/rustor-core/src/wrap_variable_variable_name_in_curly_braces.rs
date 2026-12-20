//! Writes a variable variable `$$name` as `${$name}`, stating the grouping
//! PHP 7.0 changed for `$$name['key']` and `$$name->prop`. Dynamic property
//! and method names get the same braces, `$this->$name` is `$this->{$name}`.

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::tokens::char_token;

/// Braces the name of a variable variable, dynamic property and dynamic method.
#[derive(Default)]
pub struct WrapVariableVariableNameInCurlyBraces {
    php_version: Option<Version>,
}

impl WrapVariableVariableNameInCurlyBraces {
    pub fn new(php_version: Option<Version>) -> Self {
        WrapVariableVariableNameInCurlyBraces { php_version }
    }
}

impl Rule for WrapVariableVariableNameInCurlyBraces {
    fn name(&self) -> &'static str {
        "wrap-variable-variable-name-in-curly-braces"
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
        inspect_mut(root, &mut |node| {
            let (name, open, close) = match node {
                Node::ExprVariable(variable) if variable.dollar_tkn.is_some() => (
                    &variable.name,
                    &mut variable.open_curly_bracket_tkn,
                    &mut variable.close_curly_bracket_tkn,
                ),
                Node::ExprPropertyFetch(fetch) => (
                    &fetch.prop,
                    &mut fetch.open_curly_bracket_tkn,
                    &mut fetch.close_curly_bracket_tkn,
                ),
                Node::ExprNullsafePropertyFetch(fetch) => (
                    &fetch.prop,
                    &mut fetch.open_curly_bracket_tkn,
                    &mut fetch.close_curly_bracket_tkn,
                ),
                Node::ExprMethodCall(call) => (
                    &call.method,
                    &mut call.open_curly_bracket_tkn,
                    &mut call.close_curly_bracket_tkn,
                ),
                Node::ExprNullsafeMethodCall(call) => (
                    &call.method,
                    &mut call.open_curly_bracket_tkn,
                    &mut call.close_curly_bracket_tkn,
                ),
                _ => return true,
            };
            if open.is_some() || !matches!(name, Some(Node::ExprVariable(_))) {
                return true;
            }
            *open = Some(char_token(arena, b'{'));
            *close = Some(char_token(arena, b'}'));
            changed = true;
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::WrapVariableVariableNameInCurlyBraces;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&WrapVariableVariableNameInCurlyBraces::new(None), source, expected);
    }

    #[test]
    fn braces_a_variable_variable() {
        check("<?php $$value = true;", "<?php ${$value} = true;");
    }

    #[test]
    fn braces_a_variable_variable_under_a_subscript() {
        check("<?php echo $$foo['bar'];", "<?php echo ${$foo}['bar'];");
    }

    #[test]
    fn braces_each_level() {
        check("<?php $$$name = 1;", "<?php ${${$name}} = 1;");
    }

    #[test]
    fn braces_a_dynamic_property() {
        check(
            "<?php $this->$name = $object?->$name['key'];",
            "<?php $this->{$name} = $object?->{$name}['key'];",
        );
    }

    #[test]
    fn braces_a_dynamic_method() {
        check(
            "<?php $this\n    ->$name(\n        $a, // first\n        $b,\n    )\n    ->$name(...);\n$object?->$name();",
            "<?php $this\n    ->{$name}(\n        $a, // first\n        $b,\n    )\n    ->{$name}(...);\n$object?->{$name}();",
        );
    }

    #[test]
    fn braces_a_dynamic_property_in_a_string() {
        check(
            r#"<?php echo "value {$object->$name}";"#,
            r#"<?php echo "value {$object->{$name}}";"#,
        );
    }

    #[test]
    fn leaves_braced_and_plain_members_untouched() {
        let source = r#"<?php $this->{$name} = $object?->{ $name }(); $object->name(); self::$name(); echo "$object->name $name";"#;
        check(source, source);
    }

    #[test]
    fn leaves_a_braced_name_untouched() {
        check("<?php ${$value} = true;", "<?php ${$value} = true;");
    }

    #[test]
    fn leaves_a_braced_expression_untouched() {
        check("<?php echo ${$foo['bar']};", "<?php echo ${$foo['bar']};");
    }

    #[test]
    fn leaves_a_plain_variable_untouched() {
        check("<?php return $foo->bar;", "<?php return $foo->bar;");
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php $$value = true;";
        assert_rule(
            &WrapVariableVariableNameInCurlyBraces::new(Some(Version::new(5, 6))),
            source,
            source,
        );
    }
}
