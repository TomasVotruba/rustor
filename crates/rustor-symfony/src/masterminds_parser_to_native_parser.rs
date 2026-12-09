//! Replaces the html-sanitizer MastermindsParser, deprecated in Symfony 7.4, with the NativeParser built on PHP 8.4's
//! HTML5 parser.

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::fully_qualified_name;
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token};
use rustor_base::rule::internal::symfony::is_class_name;

const MASTERMINDS_PARSER_CLASS: &str = "Symfony\\Component\\HtmlSanitizer\\Parser\\MastermindsParser";
const NATIVE_PARSER_CLASS: &str = "Symfony\\Component\\HtmlSanitizer\\Parser\\NativeParser";

/// Turns `new MastermindsParser()` into `new \...\NativeParser()` on PHP 8.4+. A parser given Masterminds options is
/// left alone, as NativeParser has no equivalent.
pub struct MastermindsParserToNativeParser {
    php_version: Option<Version>,
}

impl MastermindsParserToNativeParser {
    /// Acts only when the target PHP version is 8.4 or newer.
    pub fn with_version(php_version: Option<Version>) -> Self {
        MastermindsParserToNativeParser { php_version }
    }
}

impl Rule for MastermindsParserToNativeParser {
    fn name(&self) -> &'static str {
        "masterminds-parser-to-native-parser"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .as_ref()
            .is_some_and(|version| version.less(&Version::new(8, 4)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::ExprNew(new_expr) = node else {
                return true;
            };
            if new_expr.args.as_ref().is_some_and(|arguments| !arguments.is_empty()) {
                return true;
            }
            let Some(class) = new_expr.class.as_ref() else {
                return true;
            };
            if !is_class_name(class, MASTERMINDS_PARSER_CLASS) {
                return true;
            }
            let trivia = leading_token(class).and_then(|token| token.free_floating);
            new_expr.class = Some(fully_qualified_name(arena, NATIVE_PARSER_CLASS, trivia));
            changed = true;
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::MastermindsParserToNativeParser;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(
            &MastermindsParserToNativeParser::with_version(Some(Version::new(8, 4))),
            Version::new(8, 4),
            source,
            expected,
        );
    }

    #[test]
    fn replaces_masterminds_parser_with_native_parser() {
        check(
            r#"<?php
use Symfony\Component\HtmlSanitizer\Parser\MastermindsParser;
return new MastermindsParser();"#,
            r#"<?php
use Symfony\Component\HtmlSanitizer\Parser\MastermindsParser;
return new \Symfony\Component\HtmlSanitizer\Parser\NativeParser();"#,
        );
    }

    #[test]
    fn leaves_a_parser_with_options_untouched() {
        check(
            r#"<?php
use Symfony\Component\HtmlSanitizer\Parser\MastermindsParser;
return new MastermindsParser(['disable_html_ns' => true]);"#,
            r#"<?php
use Symfony\Component\HtmlSanitizer\Parser\MastermindsParser;
return new MastermindsParser(['disable_html_ns' => true]);"#,
        );
    }

    #[test]
    fn leaves_the_source_untouched_below_php_84() {
        let source = r#"<?php
use Symfony\Component\HtmlSanitizer\Parser\MastermindsParser;
return new MastermindsParser();"#;
        assert_rule_as(
            &MastermindsParserToNativeParser::with_version(Some(Version::new(8, 3))),
            Version::new(8, 3),
            source,
            source,
        );
    }
}
