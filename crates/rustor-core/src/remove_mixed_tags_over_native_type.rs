//! Drops a `@param mixed` or `@return mixed` tag over a parameter or return
//! that declares a native type, which already says more than `mixed`. A tag
//! with a description is kept, since the prose is all it carries.

use std::collections::HashSet;

use php_parser::ast::Node;
use php_parser::token::Token;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{function_leading_token_mut, method_leading_token_mut, remove_tags};
use rustor_base::rule::internal::nodewalk::{inspect_mut, token_text};

/// Removes `mixed` tags over natively typed parameters and returns.
#[derive(Default)]
pub struct RemoveMixedTagsOverNativeType;

impl RemoveMixedTagsOverNativeType {
    pub fn new() -> Self {
        RemoveMixedTagsOverNativeType
    }
}

impl Rule for RemoveMixedTagsOverNativeType {
    fn name(&self) -> &'static str {
        "remove-mixed-tags-over-native-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["mixed"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            match node {
                Node::StmtClassMethod(method) => {
                    let typed_params = typed_params(method.params.as_deref());
                    let has_return_type = method.return_type.is_some();
                    changed |= prune(arena, method_leading_token_mut(method), &typed_params, has_return_type);
                }
                Node::StmtFunction(function) => {
                    let typed_params = typed_params(function.params.as_deref());
                    let has_return_type = function.return_type.is_some();
                    changed |= prune(
                        arena,
                        function_leading_token_mut(function),
                        &typed_params,
                        has_return_type,
                    );
                }
                _ => {}
            }
            true
        });
        changed
    }
}

fn typed_params(params: Option<&[Node<'_>]>) -> HashSet<String> {
    params
        .unwrap_or_default()
        .iter()
        .filter_map(|param| match param {
            Node::Parameter(parameter) if parameter.r#type.is_some() => {
                Some(parameter.var.as_ref().map(token_text).unwrap_or_default())
            }
            _ => None,
        })
        .collect()
}

fn prune<'a>(
    arena: &'a php_parser::ast::Arena,
    carrier: Option<&mut &'a Token<'a>>,
    typed_params: &HashSet<String>,
    has_return_type: bool,
) -> bool {
    remove_tags(arena, carrier, |tag| {
        if !tag.description.is_empty() || !tag.r#type.eq_ignore_ascii_case("mixed") {
            return false;
        }
        match tag.name.as_str() {
            "@param" => typed_params.contains(tag.variable_name()),
            "@return" => has_return_type,
            _ => false,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::RemoveMixedTagsOverNativeType;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveMixedTagsOverNativeType::new(), source, expected);
    }

    #[test]
    fn removes_mixed_param_and_return_tags_over_native_types() {
        check(
            "<?php
final class SomeClass
{
    /**
     * @param mixed $value
     * @return mixed
     */
    public function run(int $value): string
    {
    }
}",
            "<?php
final class SomeClass
{
    public function run(int $value): string
    {
    }
}",
        );
    }

    #[test]
    fn removes_only_the_typed_parameter_s_tag_in_a_function() {
        check(
            "<?php
/**
 * Runs it.
 *
 * @param mixed $first
 * @param mixed $second
 */
function run(int $first, $second)
{
}",
            "<?php
/**
 * Runs it.
 *
 * @param mixed $second
 */
function run(int $first, $second)
{
}",
        );
    }

    #[test]
    fn keeps_described_tags_and_tags_over_untyped_signatures() {
        let source = "<?php
final class SomeClass
{
    /**
     * @param mixed $value the raw value
     * @return mixed
     */
    public function run(int $value)
    {
    }
}";
        check(source, source);
    }
}
