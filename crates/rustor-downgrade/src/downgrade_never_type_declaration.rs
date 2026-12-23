//! Moves a `never` return type, which PHP 8.1 added, into a `@return` tag - port of Rector's
//! DowngradeNeverTypeDeclarationRector.
//!
//! A method overriding a parent method declared `void` keeps `void`, so the signature stays compatible with it.

use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::token::TokenId;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{FunctionLike, each_function_like};
use rustor_base::rule::internal::nodeutil::{identifier, identifier_name, name_text, text};
use rustor_base::rule::internal::nodewalk::set_leading_trivia;
use rustor_base::rule::internal::tokens;

/// Replaces `function run(): never` with a `@return never` tagged `function run()`.
pub struct DowngradeNeverTypeDeclaration {
    collector: Arc<Collector>,
}

impl DowngradeNeverTypeDeclaration {
    pub fn with_collector(collector: Arc<Collector>) -> Self {
        DowngradeNeverTypeDeclaration { collector }
    }
}

impl Rule for DowngradeNeverTypeDeclaration {
    fn name(&self) -> &'static str {
        "downgrade-never-type-declaration"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["never"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        each_function_like(root, &mut |function_like| {
            if !function_like.return_type().is_some_and(is_never) {
                return;
            }
            if !function_like.move_return_type_to_doc(arena, "never") {
                return;
            }
            changed = true;
            if function_like.method().is_some()
                && self.parent_returns_void(function_like)
                && let Some((return_type, colon)) = function_like.return_type_slots()
            {
                *colon = Some(tokens::char_token(arena, b':'));
                let mut void = identifier(arena, TokenId::T_STRING, "void");
                set_leading_trivia(arena, &mut void, tokens::whitespace(arena, " "));
                *return_type = Some(void);
            }
        });
        changed
    }
}

fn is_never(return_type: &Node<'_>) -> bool {
    match return_type {
        Node::Identifier(typed) => text(typed.value).eq_ignore_ascii_case("never"),
        Node::Name(_) => name_text(return_type).eq_ignore_ascii_case("never"),
        _ => false,
    }
}

impl DowngradeNeverTypeDeclaration {
    fn parent_returns_void(&self, function_like: &FunctionLike<'_, '_>) -> bool {
        if function_like.class_name.is_empty() {
            return false;
        }
        let Some(method_name) = function_like
            .method()
            .and_then(|method| identifier_name(method.name.as_ref()))
        else {
            return false;
        };
        self.collector
            .parent_method(&function_like.class_name, method_name)
            .is_some_and(|parent_method| parent_method.return_type.text == "void")
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::version::Version;

    use super::DowngradeNeverTypeDeclaration;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(
            &DowngradeNeverTypeDeclaration::with_collector(Arc::new(Collector::new())),
            Version::new(8, 4),
            source,
            expected,
        );
    }

    #[test]
    fn method_never() {
        check(
            "<?php

class Fixture
{
    public function run(): never
    {
    }
}",
            "<?php

class Fixture
{
    /**
     * @return never
     */
    public function run()
    {
    }
}",
        );
    }

    #[test]
    fn function_with_docblock() {
        check(
            "<?php

/**
 * Docblock comment.
 */
function run(): never
{
    echo 'foo';
}",
            "<?php

/**
 * Docblock comment.
 * @return never
 */
function run()
{
    echo 'foo';
}",
        );
    }

    #[test]
    fn existing_return_tag_stays() {
        check(
            "<?php

class DocblockTagExists {
    /**
     * @return never
     */
    public function run(): never
    {
    }
}",
            "<?php

class DocblockTagExists {
    /**
     * @return never
     */
    public function run()
    {
    }
}",
        );
    }

    #[test]
    fn closure_and_arrow_function() {
        check(
            "<?php

$callable = function (): never {
};
$arrow = fn (): never => throw new \\RuntimeException();",
            "<?php

$callable = function () {
};
$arrow = fn () => throw new \\RuntimeException();",
        );
    }

    #[test]
    fn skip_other_return_types() {
        let source = "<?php

function run(): void
{
}";
        check(source, source);
    }
}
