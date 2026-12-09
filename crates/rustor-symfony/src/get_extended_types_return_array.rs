//! Wraps what a form type extension's getExtendedTypes() returns in an array - port of Rector's
//! GetExtendedTypesReturnArrayRector.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, ExprArray, ExprArrayItem, IntoNode, Node, StmtClass};
use php_parser::visitor::leading::leading_token;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect_mut, set_leading_trivia};
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::tokens;

const ABSTRACT_TYPE_EXTENSION: &str = "Symfony\\Component\\Form\\AbstractTypeExtension";

/// Turns `return FormType::class;` into `return [FormType::class];` in the top-level statements of
/// getExtendedTypes().
#[derive(Default)]
pub struct GetExtendedTypesReturnArray {
    class_registry: Option<Arc<Registry>>,
}

impl GetExtendedTypesReturnArray {
    /// Proves AbstractTypeExtension subclasses declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        GetExtendedTypesReturnArray {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for GetExtendedTypesReturnArray {
    fn name(&self) -> &'static str {
        "symfony-get-extended-types-return-array"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut classes = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::StmtClass(class) = node else {
                    return;
                };
                if extended_types_method(class).is_some()
                    && resolver.is_subtype(&scope.class_name, ABSTRACT_TYPE_EXTENSION)
                {
                    classes.insert(node_address(node));
                }
            });
        }
        if classes.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if !classes.contains(&node_address(node)) {
                return true;
            }
            if let Node::StmtClass(class) = node {
                changed |= wrap_returns(arena, class);
            }
            true
        });
        changed
    }
}

/// The index of the getExtendedTypes() method among the class statements, when its body is a block.
fn extended_types_method(class: &StmtClass<'_>) -> Option<usize> {
    for (index, statement) in class.stmts.iter().flatten().enumerate() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        if identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("getExtendedTypes")) {
            return matches!(method.stmt, Some(Node::StmtStmtList(_))).then_some(index);
        }
    }
    None
}

fn wrap_returns<'a>(arena: &'a Arena, class: &mut StmtClass<'a>) -> bool {
    let Some(index) = extended_types_method(class) else {
        return false;
    };
    let Some(Node::StmtClassMethod(method)) = class.stmts.as_mut().and_then(|statements| statements.get_mut(index))
    else {
        return false;
    };
    let Some(Node::StmtStmtList(body)) = method.stmt.as_mut() else {
        return false;
    };
    let mut changed = false;
    for statement in body.stmts.iter_mut().flatten() {
        let Node::StmtReturn(return_statement) = statement else {
            continue;
        };
        if matches!(return_statement.expr, None | Some(Node::ExprArray(_))) {
            continue;
        }
        if let Some(expr) = return_statement.expr.take() {
            return_statement.expr = Some(wrap_in_array(arena, expr));
            changed = true;
        }
    }
    changed
}

/// Builds `[expr]`, the bracket taking over the leading whitespace.
fn wrap_in_array<'a>(arena: &'a Arena, mut expr: Node<'a>) -> Node<'a> {
    let mut open_bracket = tokens::char_token(arena, b'[');
    if let Some(leading) = leading_token(&expr) {
        open_bracket = tokens::with_trivia(arena, open_bracket, leading.free_floating);
        set_leading_trivia(arena, &mut expr, None);
    }
    let mut items = php_parser::ast::Vec::new_in(arena);
    items.push(
        ExprArrayItem {
            val: Some(expr),
            ..Default::default()
        }
        .node(arena),
    );
    ExprArray {
        open_bracket_tkn: Some(open_bracket),
        items: Some(items),
        close_bracket_tkn: Some(tokens::char_token(arena, b']')),
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use super::GetExtendedTypesReturnArray;
    use rustor_base::testing::assert_rule;

    #[test]
    fn wraps_the_returned_type_in_an_array() {
        assert_rule(
            &GetExtendedTypesReturnArray::default(),
            r#"<?php
use Symfony\Component\Form\AbstractTypeExtension;
use Symfony\Component\Form\Extension\Core\Type\FormType;
final class WrapReturn extends AbstractTypeExtension
{
    public static function getExtendedTypes(): iterable
    {
        return FormType::class;
    }
}"#,
            r#"<?php
use Symfony\Component\Form\AbstractTypeExtension;
use Symfony\Component\Form\Extension\Core\Type\FormType;
final class WrapReturn extends AbstractTypeExtension
{
    public static function getExtendedTypes(): iterable
    {
        return [FormType::class];
    }
}"#,
        );
    }

    #[test]
    fn leaves_an_array_return_untouched() {
        assert_rule(
            &GetExtendedTypesReturnArray::default(),
            r#"<?php
use Symfony\Component\Form\AbstractTypeExtension;
use Symfony\Component\Form\Extension\Core\Type\FormType;
final class SkipAlreadyArray extends AbstractTypeExtension
{
    public static function getExtendedTypes(): iterable
    {
        return [FormType::class];
    }
}"#,
            r#"<?php
use Symfony\Component\Form\AbstractTypeExtension;
use Symfony\Component\Form\Extension\Core\Type\FormType;
final class SkipAlreadyArray extends AbstractTypeExtension
{
    public static function getExtendedTypes(): iterable
    {
        return [FormType::class];
    }
}"#,
        );
    }

    #[test]
    fn leaves_another_class_untouched() {
        assert_rule(
            &GetExtendedTypesReturnArray::default(),
            r#"<?php
final class SkipOtherClass
{
    public static function getExtendedTypes()
    {
        return 'some';
    }
}"#,
            r#"<?php
final class SkipOtherClass
{
    public static function getExtendedTypes()
    {
        return 'some';
    }
}"#,
        );
    }
}
