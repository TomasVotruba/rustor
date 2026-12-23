//! Drops a bare `@return void` from `__construct`, `__destruct` and
//! `__clone`, which can never declare a return value, so the tag says nothing.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{method_leading_token_mut, remove_tags};
use rustor_base::rule::internal::nodewalk::{inspect_mut, token_text};

const MAGIC_METHODS: &[&str] = &["__construct", "__destruct", "__clone"];

/// Removes `@return void` from constructors, destructors and `__clone`.
#[derive(Default)]
pub struct RemoveMagicMethodVoidReturnTag;

impl RemoveMagicMethodVoidReturnTag {
    pub fn new() -> Self {
        RemoveMagicMethodVoidReturnTag
    }
}

impl Rule for RemoveMagicMethodVoidReturnTag {
    fn name(&self) -> &'static str {
        "remove-magic-method-void-return-tag"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["@return"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClassMethod(method) = node else {
                return true;
            };
            let name = method.name.as_ref().map(token_text).unwrap_or_default().to_lowercase();
            if method.return_type.is_some() || !MAGIC_METHODS.contains(&name.as_str()) {
                return true;
            }
            changed |= remove_tags(arena, method_leading_token_mut(method), |tag| {
                tag.name == "@return" && tag.r#type == "void" && tag.description.is_empty()
            });
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::RemoveMagicMethodVoidReturnTag;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveMagicMethodVoidReturnTag::new(), source, expected);
    }

    #[test]
    fn removes_the_tag_from_a_constructor() {
        check(
            "<?php
class SomeClass
{
    /**
     * @return void
     */
    function __construct()
    {
    }
}",
            "<?php
class SomeClass
{
    function __construct()
    {
    }
}",
        );
    }

    #[test]
    fn keeps_the_summary_and_drops_the_blank_line_left_behind() {
        check(
            "<?php
class SomeClass
{
    /**
     * Other comments
     *
     * @return void
     */
    function __clone()
    {
    }
}",
            "<?php
class SomeClass
{
    /**
     * Other comments
     */
    function __clone()
    {
    }
}",
        );
    }

    #[test]
    fn keeps_the_tag_on_other_methods_and_with_a_description() {
        let source = "<?php
class SomeClass
{
    /**
     * @return void
     */
    function run()
    {
    }

    /**
     * @return void nothing
     */
    function __destruct()
    {
    }
}";
        check(source, source);
    }
}
