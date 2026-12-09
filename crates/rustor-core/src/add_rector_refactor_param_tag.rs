//! Adds `@param Foo|Bar $node` to the refactor() method of a Rector rule, from the classes its
//! getNodeTypes() returns as an inline array - port of Rector's AddParamTypeToRefactorMethodRector. An
//! existing `@param` for `$node` is kept, and an interface node type leaves the method alone.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass, StmtClassMethod, is_reserved_type};
use php_parser::token::TokenId;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::nodeutil::{identifier_name, name_text, text};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::tokens;

const ABSTRACT_RECTOR_CLASS: &str = "Rector\\Rector\\AbstractRector";

/// Documents the node types of a Rector rule's refactor() method.
#[derive(Default)]
pub struct AddRectorRefactorParamTag {
    class_registry: Option<Arc<Registry>>,
}

impl AddRectorRefactorParamTag {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves parents and interfaces against project-wide data.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        AddRectorRefactorParamTag {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for AddRectorRefactorParamTag {
    fn name(&self) -> &'static str {
        "add-rector-refactor-param-tag"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut tags: HashMap<usize, String> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::new(tree, None);
            let registry = self.class_registry.as_deref();
            objecttype::walk(tree, &mut |node, scope| {
                let Node::StmtClass(class) = node else {
                    return;
                };
                let is_rector = resolver.is_subtype(&scope.class_name, ABSTRACT_RECTOR_CLASS)
                    || registry
                        .is_some_and(|registry| registry.is_subtype_of(&scope.class_name, ABSTRACT_RECTOR_CLASS));
                if class.extends.is_none() || !is_rector {
                    return;
                }
                let Some(refactor_method) = find_method(class, "refactor") else {
                    return;
                };
                if !refactor_method
                    .params
                    .as_deref()
                    .and_then(<[Node<'_>]>::first)
                    .is_some_and(is_node_parameter)
                {
                    return;
                }
                let Some(node_types) = node_types(find_method(class, "getNodeTypes"), registry) else {
                    return;
                };
                tags.insert(
                    std::ptr::from_ref(refactor_method) as usize,
                    format!("{} $node", node_types.join("|")),
                );
            });
        }
        if tags.is_empty() {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node
                && let Some(value) = tags.get(&(std::ptr::from_ref::<StmtClassMethod<'a>>(method) as usize))
            {
                changed |= add_param_tag(context.arena, method, value);
            }
            true
        });
        changed
    }
}

fn find_method<'t, 'a>(class: &'t StmtClass<'a>, name: &str) -> Option<&'t StmtClassMethod<'a>> {
    class.stmts.iter().flatten().find_map(|statement| match statement {
        Node::StmtClassMethod(method)
            if identifier_name(method.name.as_ref())
                .is_some_and(|method_name| method_name.eq_ignore_ascii_case(name)) =>
        {
            Some(&**method)
        }
        _ => None,
    })
}

fn is_node_parameter(param: &Node<'_>) -> bool {
    let Node::Parameter(parameter) = param else {
        return false;
    };
    let Some(Node::ExprVariable(variable)) = &parameter.var else {
        return false;
    };
    identifier_name(variable.name.as_ref()) == Some("$node")
}

/// The class names, as spelled, of a getNodeTypes() whose first statement returns an inline array of
/// `Foo::class` items.
fn node_types(method: Option<&StmtClassMethod<'_>>, registry: Option<&Registry>) -> Option<Vec<String>> {
    let Some(Node::StmtStmtList(statement_list)) = &method?.stmt else {
        return None;
    };
    let Some(Node::StmtReturn(return_node)) = statement_list.stmts.as_deref()?.first() else {
        return None;
    };
    let Some(Node::ExprArray(array)) = &return_node.expr else {
        return None;
    };
    let items = array.items.as_deref().unwrap_or_default();
    if items.is_empty() {
        return None;
    }

    let mut type_names = Vec::new();
    let mut seen = HashSet::new();
    for item in items {
        let Node::ExprArrayItem(array_item) = item else {
            return None;
        };
        if array_item.key.is_some() || array_item.ellipsis_tkn.is_some() {
            return None;
        }
        let type_name = node_class(array_item.val.as_ref()?, registry)?;
        if seen.insert(type_name.to_lowercase()) {
            type_names.push(type_name);
        }
    }
    Some(type_names)
}

fn node_class(expr: &Node<'_>, registry: Option<&Registry>) -> Option<String> {
    let Node::ExprClassConstFetch(fetch) = expr else {
        return None;
    };
    if !identifier_name(fetch.r#const.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("class")) {
        return None;
    }
    let class = fetch.class.as_ref()?;
    let spelled = match class {
        Node::Name(_) => name_text(class),
        Node::NameFullyQualified(_) => format!("\\{}", name_text(class)),
        _ => return None,
    };
    let resolved = resolved_name(class)?;
    if is_reserved_type(resolved) {
        return None;
    }
    let resolved = resolved.strip_prefix('\\').unwrap_or(resolved);
    let lowered = resolved.to_lowercase();
    if resolved.ends_with("Interface")
        || matches!(lowered.as_str(), "phpparser\\node" | "phpparser\\node\\functionlike")
    {
        return None;
    }
    if registry.is_some_and(|registry| registry.is_interface(resolved)) {
        return None;
    }
    Some(spelled)
}

/// Writes the `@param` line into the method's docblock, creating one when there is none; a docblock
/// already naming `$node` is left alone.
fn add_param_tag<'a>(arena: &'a php_parser::ast::Arena, method: &mut StmtClassMethod<'a>, value: &str) -> bool {
    let Some(carrier) = docblock::method_leading_token_mut(method) else {
        return false;
    };
    let free_floating = carrier.free_floating.unwrap_or_default();
    if free_floating.is_empty() {
        return false;
    }
    if let Some((doc_index, comment)) = docblock::doc_comment(Some(carrier)) {
        if docblock::parse(comment)
            .params
            .iter()
            .any(|param| param.name == "$node")
        {
            return false;
        }
        let Some(closer) = comment.rfind('\n') else {
            return false;
        };
        if comment[closer..].trim() != "*/" {
            return false;
        }
        let after = &comment[closer + 1..];
        let Some(star) = after.find('*') else {
            return false;
        };
        let indent = &after[..star];
        let new_comment = format!("{}\n{indent}* @param {value}{}", &comment[..closer], &comment[closer..]);
        docblock::update(arena, carrier, doc_index, &new_comment);
        return true;
    }

    let Some(last) = free_floating.last() else {
        return false;
    };
    if last.id != TokenId::T_WHITESPACE {
        return false;
    }
    let whitespace = text(last.value);
    let indent = whitespace.rsplit_once('\n').map_or(whitespace, |(_, indent)| indent);
    let mut trivia = free_floating.to_vec();
    let comment = format!("/**\n{indent} * @param {value}\n{indent} */");
    trivia.push(*tokens::token(arena, TokenId::T_DOC_COMMENT, &comment));
    trivia.push(*tokens::token(arena, TokenId::T_WHITESPACE, &format!("\n{indent}")));
    *carrier = tokens::with_trivia(arena, carrier, Some(arena.alloc_slice_copy(&trivia)));
    true
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use rustor_base::testing::{assert_rule, with_root};

    const HEADER: &str = "<?php

namespace App\\Rector;

use PhpParser\\Node;
use PhpParser\\Node\\Expr\\BinaryOp\\Identical;
use PhpParser\\Node\\Expr\\BinaryOp\\NotIdentical;
use PhpParser\\Node\\Expr\\MethodCall;
use Rector\\Contract\\PhpParser\\Node\\StmtsAwareInterface;
use Rector\\Rector\\AbstractRector;

";

    fn check(source: &str, expected: &str) {
        let source = format!("{HEADER}{source}");
        let expected = format!("{HEADER}{expected}");
        let mut registry = Registry::new();
        with_root(&source, |_, root| registry.collect(root));
        assert_rule(
            &AddRectorRefactorParamTag::with_registry(Arc::new(registry)),
            &source,
            &expected,
        );
    }

    #[test]
    fn adds_a_single_node_type() {
        check(
            "final class AddSingleNodeType extends AbstractRector
{
    public function getNodeTypes(): array
    {
        return [MethodCall::class];
    }

    public function refactor(Node $node): ?Node
    {
    }
}",
            "final class AddSingleNodeType extends AbstractRector
{
    public function getNodeTypes(): array
    {
        return [MethodCall::class];
    }

    /**
     * @param MethodCall $node
     */
    public function refactor(Node $node): ?Node
    {
    }
}",
        );
    }

    #[test]
    fn adds_a_union_of_node_types() {
        check(
            "final class AddMultipleNodeTypes extends AbstractRector
{
    public function getNodeTypes(): array
    {
        return [Identical::class, NotIdentical::class];
    }

    public function refactor(Node $node): ?Node
    {
    }
}",
            "final class AddMultipleNodeTypes extends AbstractRector
{
    public function getNodeTypes(): array
    {
        return [Identical::class, NotIdentical::class];
    }

    /**
     * @param Identical|NotIdentical $node
     */
    public function refactor(Node $node): ?Node
    {
    }
}",
        );
    }

    #[test]
    fn appends_to_an_existing_docblock() {
        check(
            "final class ExistingDocblock extends AbstractRector
{
    public function getNodeTypes(): array
    {
        return [MethodCall::class];
    }

    /**
     * Rewrites the call.
     */
    public function refactor(Node $node): ?Node
    {
    }
}",
            "final class ExistingDocblock extends AbstractRector
{
    public function getNodeTypes(): array
    {
        return [MethodCall::class];
    }

    /**
     * Rewrites the call.
     * @param MethodCall $node
     */
    public function refactor(Node $node): ?Node
    {
    }
}",
        );
    }

    #[test]
    fn skips_an_existing_param_tag() {
        let source = "final class SkipAlreadyHasParam extends AbstractRector
{
    public function getNodeTypes(): array
    {
        return [MethodCall::class];
    }

    /**
     * @param MethodCall $node
     */
    public function refactor(Node $node): ?Node
    {
    }
}";
        check(source, source);
    }

    #[test]
    fn skips_an_interface_node_type() {
        let source = "final class SkipInterfaceNodeType extends AbstractRector
{
    public function getNodeTypes(): array
    {
        return [StmtsAwareInterface::class];
    }

    public function refactor(Node $node): ?Node
    {
    }
}";
        check(source, source);
    }

    #[test]
    fn skips_a_class_that_is_no_rector_rule() {
        let source = "final class SkipNonRectorClass
{
    public function getNodeTypes(): array
    {
        return [MethodCall::class];
    }

    public function refactor(Node $node): ?Node
    {
    }
}";
        check(source, source);
    }

    #[test]
    fn skips_node_types_read_from_a_constant() {
        let source = "final class SkipConstant extends AbstractRector
{
    public function getNodeTypes(): array
    {
        return NodeGroup::STMTS_AWARE;
    }

    public function refactor(Node $node): ?Node
    {
    }
}";
        check(source, source);
    }
}
