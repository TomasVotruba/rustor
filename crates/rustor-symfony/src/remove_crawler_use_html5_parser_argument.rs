//! Drops the `$useHtml5Parser` argument Symfony 7.4 deprecated on the Crawler constructor - port of Rector's
//! RemoveCrawlerUseHtml5ParserArgumentRector.

use php_parser::ast::Node;
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::paramremove::remove_items;
use rustor_base::rule::internal::symfony::is_name;

const CRAWLER_CLASS: &str = "Symfony\\Component\\DomCrawler\\Crawler";

/// Drops the fourth positional or the named `useHtml5Parser:` argument of `new Crawler(...)`.
pub struct RemoveCrawlerUseHtml5ParserArgument {
    php_version: Option<Version>,
}

impl RemoveCrawlerUseHtml5ParserArgument {
    /// Acts only when the project targets PHP 8.4 or newer, as below it the flag still switches between libxml and
    /// the masterminds/html5 parser; none counts as the newest.
    pub fn with_version(php_version: Option<Version>) -> Self {
        RemoveCrawlerUseHtml5ParserArgument { php_version }
    }
}

impl Rule for RemoveCrawlerUseHtml5ParserArgument {
    fn name(&self) -> &'static str {
        "remove-crawler-use-html5-parser-argument"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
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
            let class = new_expr.class.as_ref().and_then(resolved_name).unwrap_or_default();
            if !is_name(class, CRAWLER_CLASS) {
                return true;
            }
            if let Some(index) = use_html5_parser_argument(new_expr.args.as_deref().unwrap_or_default()) {
                remove_items(
                    arena,
                    &mut new_expr.args,
                    &mut new_expr.separator_tkns,
                    &mut new_expr.close_parenthesis_tkn,
                    &[index],
                );
                changed = true;
            }
            true
        });
        changed
    }
}

/// Finds the `useHtml5Parser` argument, named or fourth positional; a spread argument hides the positions, so it is
/// declined.
fn use_html5_parser_argument(arguments: &[Node<'_>]) -> Option<usize> {
    for (index, node) in arguments.iter().enumerate() {
        let Node::Argument(argument) = node else {
            return None;
        };
        if argument.variadic_tkn.is_some() || argument.placeholder_tkn.is_some() {
            return None;
        }
        if let Some(name) = identifier_name(argument.name.as_ref()) {
            if name == "useHtml5Parser" {
                return Some(index);
            }
            continue;
        }
        if index == 3 {
            return Some(index);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::RemoveCrawlerUseHtml5ParserArgument;
    use rustor_base::testing::{assert_rule, assert_rule_as};

    #[test]
    fn removes_the_fourth_positional_argument() {
        assert_rule(
            &RemoveCrawlerUseHtml5ParserArgument::with_version(Some(Version::new(8, 4))),
            "<?php
use Symfony\\Component\\DomCrawler\\Crawler;
new Crawler($html, 'https://example.com', null, false);",
            "<?php
use Symfony\\Component\\DomCrawler\\Crawler;
new Crawler($html, 'https://example.com', null);",
        );
    }

    #[test]
    fn removes_the_named_argument() {
        assert_rule(
            &RemoveCrawlerUseHtml5ParserArgument::with_version(Some(Version::new(8, 4))),
            "<?php
use Symfony\\Component\\DomCrawler\\Crawler;
new Crawler($html, useHtml5Parser: false);",
            "<?php
use Symfony\\Component\\DomCrawler\\Crawler;
new Crawler($html);",
        );
    }

    #[test]
    fn leaves_three_arguments_untouched() {
        let source = "<?php
use Symfony\\Component\\DomCrawler\\Crawler;
new Crawler($html, 'https://example.com', null);";
        assert_rule(
            &RemoveCrawlerUseHtml5ParserArgument::with_version(Some(Version::new(8, 4))),
            source,
            source,
        );
    }

    #[test]
    fn leaves_spread_arguments_untouched() {
        let source = "<?php
use Symfony\\Component\\DomCrawler\\Crawler;
new Crawler(...$arguments);";
        assert_rule(
            &RemoveCrawlerUseHtml5ParserArgument::with_version(Some(Version::new(8, 4))),
            source,
            source,
        );
    }

    #[test]
    fn leaves_the_argument_below_php_8_4() {
        let source = "<?php
use Symfony\\Component\\DomCrawler\\Crawler;
new Crawler($html, 'https://example.com', null, false);";
        assert_rule_as(
            &RemoveCrawlerUseHtml5ParserArgument::with_version(Some(Version::new(8, 3))),
            Version::new(8, 3),
            source,
            source,
        );
    }
}
