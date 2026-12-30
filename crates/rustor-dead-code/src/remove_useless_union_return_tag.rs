//! Drops a bare `@return` union tag that covers every member of the native
//! return type and so says nothing more precise than it.

use php_parser::ast::Node;
use php_parser::visitor::leading::leading_token_mut;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token};

/// Native members that may hold an array, or are not values a union can cover.
const SKIPPED_NATIVE_MEMBERS: [&str; 5] = ["array", "iterable", "mixed", "void", "never"];

/// Removes `@return` unions broader than the native return type.
pub struct RemoveUselessUnionReturnTag;

impl Rule for RemoveUselessUnionReturnTag {
    fn name(&self) -> &'static str {
        "remove-useless-union-return-tag"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["@return"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let return_type = match node {
                Node::StmtClassMethod(method) => method.return_type.as_ref(),
                Node::StmtFunction(function) => function.return_type.as_ref(),
                _ => return true,
            };
            let Some(return_type) = return_type else {
                return true;
            };
            let native_type = docblock::type_to_string(return_type);
            if native_type.contains(['(', ')', '&']) {
                return true;
            }
            let native = docblock::type_members(&native_type);
            if native
                .iter()
                .any(|member| SKIPPED_NATIVE_MEMBERS.contains(&member.as_str()))
            {
                return true;
            }
            let Some((_, comment)) = docblock::doc_comment(leading_token(node)) else {
                return true;
            };
            if docblock::count_tags(comment, "@return") != 1 {
                return true;
            }
            changed |= docblock::remove_tags(context.arena, leading_token_mut(node), |tag| {
                tag.name == "@return" && tag.description.is_empty() && covers_native_type(&tag.r#type, &native)
            });
            true
        });
        changed
    }
}

/// Whether a plain-named union docblock type holds every native member.
fn covers_native_type(documented_type: &str, native: &[String]) -> bool {
    if !documented_type.contains('|')
        || documented_type.contains(['<', '>', '{', '}', '(', ')', '[', ']', '&', ':', '\'', '"'])
    {
        return false;
    }
    let documented = docblock::doc_type_members(documented_type);
    let has = |name: &str| documented.iter().any(|member| member == name);
    if has("static") || has("$this") {
        return false;
    }
    if has("mixed") {
        return true;
    }
    native.iter().all(|member| {
        has(member)
            || ((member == "false" || member == "true") && has("bool"))
            || (member.eq_ignore_ascii_case("\\Closure") && has("callable"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn removes_a_union_broader_than_a_single_native_type() {
        assert_rule(
            &RemoveUselessUnionReturnTag,
            "<?php
final class SomeClass
{
    /**
     * @return bool|float|mixed|string
     */
    private function escape(string $value): string
    {
    }
}",
            "<?php
final class SomeClass
{
    private function escape(string $value): string
    {
    }
}",
        );
    }

    #[test]
    fn removes_a_union_of_scalar_aliases() {
        assert_rule(
            &RemoveUselessUnionReturnTag,
            "<?php
/**
 * Sync it.
 *
 * @return boolean|false
 */
function sync(): bool
{
}",
            "<?php
/**
 * Sync it.
 */
function sync(): bool
{
}",
        );
    }

    #[test]
    fn removes_a_union_covering_a_native_false_member_under_bool() {
        assert_rule(
            &RemoveUselessUnionReturnTag,
            "<?php
/**
 * Sync it.
 *
 * @return bool|int|string
 */
function sync(): false|string
{
}",
            "<?php
/**
 * Sync it.
 */
function sync(): false|string
{
}",
        );
    }

    #[test]
    fn removes_a_union_covering_a_native_closure_under_callable() {
        assert_rule(
            &RemoveUselessUnionReturnTag,
            r"<?php
class Gate
{
    /**
     * @return bool|callable
     */
    protected function resolve(): false|\Closure
    {
    }
}",
            r"<?php
class Gate
{
    protected function resolve(): false|\Closure
    {
    }
}",
        );
    }

    #[test]
    fn keeps_narrower_array_static_and_described_unions() {
        let source = "<?php
final class SomeClass
{
    /**
     * @return \\DateTime|\\DateTimeImmutable
     */
    public function first(): object
    {
    }

    /**
     * @return int[]|string[]
     */
    public function second(): array
    {
    }

    /**
     * @return static|null
     */
    public function third(): ?SomeInterface
    {
    }

    /**
     * @return bool|mixed|string the escaped value
     */
    public function fourth(): false|string
    {
    }

    /**
     * @return int|string
     */
    public function fifth(): ?string
    {
    }
}";
        assert_rule(&RemoveUselessUnionReturnTag, source, source);
    }
}
