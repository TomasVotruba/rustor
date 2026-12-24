//! Turns a native `self` return type documented as `@return static` into a native `static` in a final class,
//! and drops the tag: the native type says the same then. Needs PHP 8.0.

use std::collections::HashSet;

use php_parser::ast::{Arena, Node, StmtClassMethod};
use php_parser::token::Token;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{
    comment_index, is_empty, method_leading_token_mut, parse, parse_return_line, rector_remove_lines, remove_comment,
    tidy, type_to_string,
};
use rustor_base::rule::internal::tokens::with_trivia;
use rustor_base::rule::internal::{classscope, nodewalk};

/// Replaces `@return static` over a native `self` with a native `static` in a final class.
#[derive(Default)]
pub struct ReturnStaticDocblockToNativeStatic {
    php_version: Option<Version>,
}

impl ReturnStaticDocblockToNativeStatic {
    pub fn with_version(php_version: Option<Version>) -> Self {
        ReturnStaticDocblockToNativeStatic { php_version }
    }
}

impl Rule for ReturnStaticDocblockToNativeStatic {
    fn name(&self) -> &'static str {
        "return-static-docblock-to-native-static"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["@return static"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        classscope::walk_mut(root, &classscope::has_final_modifier, &mut |node, scope| {
            let Node::StmtClassMethod(method) = node else {
                return true;
            };
            if scope.kind != classscope::Kind::Class || scope.class != Some(true) || !returns_self(method) {
                return true;
            }
            let Some(carrier) = method_leading_token_mut(method) else {
                return true;
            };
            let Some(without_tag) = without_static_return_tag(arena, carrier) else {
                return true;
            };
            *carrier = with_trivia(
                arena,
                carrier,
                without_tag.map(|trivia| &*arena.alloc_slice_copy(&trivia)),
            );
            let trivia = method
                .return_type
                .as_ref()
                .and_then(nodewalk::leading_token)
                .and_then(|leading| leading.free_floating);
            method.return_type = Some(classscope::keyword(arena, "static", trivia));
            changed = true;
            true
        });
        changed
    }
}

/// Whether the native return type is a lone `self`.
fn returns_self(method: &StmtClassMethod<'_>) -> bool {
    method
        .return_type
        .as_ref()
        .is_some_and(|return_type| type_to_string(return_type).trim().eq_ignore_ascii_case("self"))
}

/// The trivia of the method without its `@return static` tag, None inside when nothing is left of it. None when
/// the docblock has no such tag, or the tag has a description.
fn without_static_return_tag<'a>(arena: &'a Arena, carrier: &Token<'a>) -> Option<Option<Vec<Token<'a>>>> {
    let free_floating = carrier.free_floating?;
    let doc_index = comment_index(free_floating)?;
    let original = String::from_utf8_lossy(free_floating[doc_index].bytes()).into_owned();
    let return_tag = parse(&original).return_tag?;
    if !return_tag.description.is_empty() || !return_tag.r#type.trim().eq_ignore_ascii_case("static") {
        return None;
    }
    let tag_line = original
        .split('\n')
        .position(|line| parse_return_line(line).is_some())?;
    let new_value = rector_remove_lines(&original, &HashSet::from([tag_line])).unwrap_or_else(|| {
        let kept: Vec<&str> = original
            .split('\n')
            .enumerate()
            .filter(|(index, _)| *index != tag_line)
            .map(|(_, line)| line)
            .collect();
        tidy(&kept.join("\n"))
    });
    let trivia = if is_empty(&new_value) {
        remove_comment(free_floating, doc_index)
    } else {
        let mut trivia = free_floating.to_vec();
        let value: &'a str = arena.alloc_str(&new_value);
        trivia[doc_index].value = Some(value.as_bytes());
        trivia
    };
    Some((!trivia.is_empty()).then_some(trivia))
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::ReturnStaticDocblockToNativeStatic;
    use rustor_base::testing::assert_rule;

    fn assert(source: &str, expected: &str) {
        assert_rule(&ReturnStaticDocblockToNativeStatic::default(), source, expected);
    }

    fn keeps(source: &str) {
        assert(source, source);
    }

    #[test]
    fn turns_a_documented_static_into_the_native_type() {
        assert(
            r"<?php
final class SomeClass
{
    /**
     * @return static
     */
    public function with(): self
    {
        return $this;
    }
}",
            r"<?php
final class SomeClass
{
    public function with(): static
    {
        return $this;
    }
}",
        );
    }

    #[test]
    fn keeps_the_other_tags() {
        assert(
            r"<?php
final class SomeClass
{
    /**
     * Sets the name.
     *
     * @param non-empty-string $name
     * @return static
     */
    public function with(string $name): self
    {
        return $this;
    }
}",
            r"<?php
final class SomeClass
{
    /**
     * Sets the name.
     *
     * @param non-empty-string $name
     */
    public function with(string $name): static
    {
        return $this;
    }
}",
        );
    }

    #[test]
    fn changes_a_multi_line_signature_under_an_attribute() {
        assert(
            r"<?php
final class SomeClass
{
    /**
     * @return static
     */
    #[Override]
    public function with(
        string $name,
    ): self {
        return $this;
    }
}",
            r"<?php
final class SomeClass
{
    #[Override]
    public function with(
        string $name,
    ): static {
        return $this;
    }
}",
        );
    }

    #[test]
    fn removes_a_single_line_docblock() {
        assert(
            r"<?php
final class SomeClass
{
    /** @return static */
    public static function create(): self
    {
        return new self();
    }
}",
            r"<?php
final class SomeClass
{
    public static function create(): static
    {
        return new self();
    }
}",
        );
    }

    #[test]
    fn keeps_a_class_that_can_be_extended() {
        keeps(
            r"<?php
class SomeClass
{
    /**
     * @return static
     */
    public function with(): self
    {
        return $this;
    }
}",
        );
    }

    #[test]
    fn keeps_a_trait_and_an_anonymous_class() {
        keeps(
            r"<?php
trait SomeTrait
{
    /**
     * @return static
     */
    public function with(): self
    {
        return $this;
    }
}

final class SomeClass
{
    public function run()
    {
        return new class {
            /**
             * @return static
             */
            public function with(): self
            {
                return $this;
            }
        };
    }
}",
        );
    }

    #[test]
    fn keeps_other_tags_and_native_types() {
        keeps(
            r"<?php
final class SomeClass
{
    /**
     * @return static the same object
     */
    public function described(): self
    {
        return $this;
    }

    /**
     * @return $this
     */
    public function this(): self
    {
        return $this;
    }

    /**
     * @return static|null
     */
    public function nullable(): ?self
    {
        return $this;
    }

    /**
     * @return static
     */
    public function native(): static
    {
        return $this;
    }

    /**
     * @return static
     */
    public function named(): SomeClass
    {
        return $this;
    }

    /**
     * @return static
     */
    public function untyped()
    {
        return $this;
    }
}",
        );
    }

    #[test]
    fn keeps_the_tag_before_php_8() {
        let source = r"<?php
final class SomeClass
{
    /**
     * @return static
     */
    public function with(): self
    {
        return $this;
    }
}";
        assert_rule(
            &ReturnStaticDocblockToNativeStatic::with_version(Some(Version::new(7, 4))),
            source,
            source,
        );
    }
}
