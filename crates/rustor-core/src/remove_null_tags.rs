//! Drops a bare `@param null`, `@return null` or `@var null` tag: a value that
//! can only ever be null needs no type to describe it. A tag with a
//! description is kept, and so is a `@var` in a docblock holding more than one.

use std::collections::HashSet;

use php_parser::ast::Node;
use php_parser::visitor::leading::leading_token_mut;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{TagLine, count_tags, doc_comment, remove_tags};
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token, token_text};

/// Removes `null` tags that carry nothing.
#[derive(Default)]
pub struct RemoveNullTags;

impl RemoveNullTags {
    pub fn new() -> Self {
        RemoveNullTags
    }
}

impl Rule for RemoveNullTags {
    fn name(&self) -> &'static str {
        "remove-null-tags"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["null"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            match node {
                Node::StmtClassMethod(method) => {
                    let param_names = param_names(method.params.as_deref());
                    changed |= prune_signature_tags(arena, node, &param_names);
                }
                Node::StmtFunction(function) => {
                    let param_names = param_names(function.params.as_deref());
                    changed |= prune_signature_tags(arena, node, &param_names);
                }
                Node::StmtPropertyList(_) | Node::StmtExpression(_) => changed |= prune_var_tag(arena, node),
                _ => {}
            }
            true
        });
        changed
    }
}

fn param_names(params: Option<&[Node<'_>]>) -> HashSet<String> {
    params
        .unwrap_or_default()
        .iter()
        .filter_map(|param| match param {
            Node::Parameter(parameter) => Some(parameter.var.as_ref().map(token_text).unwrap_or_default()),
            _ => None,
        })
        .collect()
}

fn prune_signature_tags<'a>(
    arena: &'a php_parser::ast::Arena,
    node: &mut Node<'a>,
    param_names: &HashSet<String>,
) -> bool {
    remove_tags(arena, leading_token_mut(node), |tag| {
        if !is_bare_null(tag) {
            return false;
        }
        match tag.name.as_str() {
            "@param" => param_names.contains(tag.variable_name()),
            "@return" => true,
            _ => false,
        }
    })
}

fn prune_var_tag<'a>(arena: &'a php_parser::ast::Arena, node: &mut Node<'a>) -> bool {
    let Some((_, comment)) = doc_comment(leading_token(node)) else {
        return false;
    };
    if count_tags(comment, "@var") != 1 {
        return false;
    }
    remove_tags(arena, leading_token_mut(node), |tag| {
        tag.name == "@var" && is_bare_null(tag)
    })
}

fn is_bare_null(tag: &TagLine) -> bool {
    tag.r#type == "null" && tag.description.is_empty()
}

#[cfg(test)]
mod tests {
    use super::RemoveNullTags;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveNullTags::new(), source, expected);
    }

    #[test]
    fn removes_null_param_and_return_tags() {
        check(
            "<?php
class SomeClass
{
    /**
     * @param null $foo
     * @param int $bar
     * @return null
     */
    function foo($foo = null, $bar = 1)
    {
        return null;
    }
}",
            "<?php
class SomeClass
{
    /**
     * @param int $bar
     */
    function foo($foo = null, $bar = 1)
    {
        return null;
    }
}",
        );
    }

    #[test]
    fn removes_null_var_tags_on_a_property_and_an_assignment() {
        check(
            "<?php
class SomeClass
{
    /**
     * @var null
     */
    public $var = null;

    public function foo()
    {
        /** @var null $var */
        $var = execute();
    }
}",
            "<?php
class SomeClass
{
    public $var = null;

    public function foo()
    {
        $var = execute();
    }
}",
        );
    }

    #[test]
    fn keeps_described_and_other_tags() {
        let source = "<?php
class SomeClass
{
    /**
     * @param null $missing
     * @return null some description
     */
    function foo()
    {
    }

    /**
     * @return mixed
     */
    function bar()
    {
    }
}";
        check(source, source);
    }
}
