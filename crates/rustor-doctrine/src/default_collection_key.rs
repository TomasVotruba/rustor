//! Adds the `int` key to a `Collection<Value>` docblock type - port of Rector's
//! DefaultCollectionKeyRector. It reads the `@param` tags and the `@return` tag
//! of non-abstract methods. Beyond Rector the docblock name must resolve to
//! Doctrine's Collection.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::method_leading_token_mut;
use rustor_base::rule::internal::docclass;
use rustor_base::rule::internal::doctrine::{
    DocType, DocTypeKind, each_method_mut, is_doc_collection, rewrite_doc_tags,
};
use rustor_base::rule::internal::nodeutil::has_modifier;

/// Adds the default Collection key.
pub struct DefaultCollectionKey;

impl Rule for DefaultCollectionKey {
    fn name(&self) -> &'static str {
        "doctrine-default-collection-key"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let imports = docclass::collect(root);
        let mut changed = false;
        each_method_mut(root, &mut |method| {
            if has_modifier(method, "abstract") {
                return;
            }
            let Some(carrier) = method_leading_token_mut(method) else {
                return;
            };
            changed |= rewrite_doc_tags(context.arena, carrier, &mut |tag| {
                if tag.name != "@param" && (tag.name != "@return" || !tag.first) {
                    return false;
                }
                let doc_type = &mut tag.r#type;
                if doc_type.kind != DocTypeKind::Generic
                    || doc_type.types.len() != 1
                    || !is_doc_collection(&doc_type.name, &imports)
                {
                    return false;
                }
                doc_type.types.insert(0, DocType::identifier("int"));
                doc_type.raw.clear();
                true
            });
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&DefaultCollectionKey, source, expected);
    }

    #[test]
    fn adds_the_int_key_to_a_param_collection() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @param Collection<string> $items
     */
    public function someMethod()
    {
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @param Collection<int, string> $items
     */
    public function someMethod()
    {
    }
}"#,
        );
    }

    #[test]
    fn adds_the_int_key_to_a_return_collection() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @return Collection<string>
     */
    public function someMethod()
    {
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @return Collection<int, string>
     */
    public function someMethod()
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_collection_with_a_key_alone() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @return Collection<string, string>
     */
    public function someMethod()
    {
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @return Collection<string, string>
     */
    public function someMethod()
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_an_abstract_method_alone() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Collection;
abstract class SomeClass
{
    /**
     * @return Collection<string>
     */
    abstract public function someMethod();
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
abstract class SomeClass
{
    /**
     * @return Collection<string>
     */
    abstract public function someMethod();
}"#,
        );
    }

    #[test]
    fn leaves_a_collection_of_another_vendor_alone() {
        check(
            r#"<?php
use Illuminate\Support\Collection;
final class SomeClass
{
    /**
     * @return Collection<string>
     */
    public function someMethod()
    {
    }
}"#,
            r#"<?php
use Illuminate\Support\Collection;
final class SomeClass
{
    /**
     * @return Collection<string>
     */
    public function someMethod()
    {
    }
}"#,
        );
    }
}
