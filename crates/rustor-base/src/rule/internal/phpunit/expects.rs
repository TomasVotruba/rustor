use php_parser::ast::{
    Arena, Attribute, AttributeGroup, IntoNode, NameFullyQualified, Node, StmtClass, StmtClassMethod, Vec,
};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::nsresolver::resolved_name;

use crate::rule::internal::docblock::{class_leading_token, class_leading_token_mut};
use crate::rule::internal::nodeutil::{name_part, text};
use crate::rule::internal::nodewalk::{inspect, inspect_mut};
use crate::rule::internal::tokens;

use super::MOCK_OBJECT_CLASS;

/// The PHPUnit 12.5 class attribute that silences the notice on a mock
/// nothing sets expectations on.
pub const ALLOW_MOCK_OBJECTS_WITHOUT_EXPECTATIONS_ATTRIBUTE: &str =
    "PHPUnit\\Framework\\Attributes\\AllowMockObjectsWithoutExpectations";

/// Calls visit for every node under the statements, staying in their own
/// variable scope: a closure, arrow function, function or class is not entered.
pub fn inspect_local_scope<'t, 'a>(statements: &'t [Node<'a>], visit: &mut dyn FnMut(&'t Node<'a>)) {
    for statement in statements {
        inspect(statement, &mut |node| {
            if opens_scope(node) {
                return false;
            }
            visit(node);
            true
        });
    }
}

/// Like [`inspect_local_scope`], with nodes the visit may change.
pub fn inspect_local_scope_mut<'a>(statements: &mut [Node<'a>], visit: &mut dyn FnMut(&mut Node<'a>)) {
    for statement in statements {
        inspect_mut(statement, &mut |node| {
            if opens_scope(node) {
                return false;
            }
            visit(node);
            true
        });
    }
}

fn opens_scope(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_)
    )
}

/// A method's body statements, empty for an abstract method.
pub fn method_statements<'t, 'a>(method: &'t StmtClassMethod<'a>) -> &'t [Node<'a>] {
    match &method.stmt {
        Some(Node::StmtStmtList(body)) => body.stmts.as_deref().unwrap_or_default(),
        _ => &[],
    }
}

/// A method's body statements to change, none for an abstract method.
pub fn method_statements_mut<'t, 'a>(method: &'t mut StmtClassMethod<'a>) -> Option<&'t mut Vec<'a, Node<'a>>> {
    match &mut method.stmt {
        Some(Node::StmtStmtList(body)) => body.stmts.as_mut(),
        _ => None,
    }
}

/// Whether a native type is MockObject itself or an intersection with it, so
/// a value of it is certainly a mock object.
pub fn is_mock_object_type(type_node: &Node<'_>) -> bool {
    if let Node::Intersection(intersection) = type_node {
        return intersection.types.iter().flatten().any(is_mock_object_name);
    }
    is_mock_object_name(type_node)
}

/// Whether MockObject appears anywhere in a native type: on its own, nullable,
/// or as a union or intersection member.
pub fn mentions_mock_object(type_node: &Node<'_>) -> bool {
    match type_node {
        Node::Nullable(nullable) => nullable.expr.as_ref().is_some_and(mentions_mock_object),
        Node::Union(union) => union.types.iter().flatten().any(mentions_mock_object),
        Node::Intersection(_) => is_mock_object_type(type_node),
        _ => is_mock_object_name(type_node),
    }
}

fn is_mock_object_name(type_node: &Node<'_>) -> bool {
    if !matches!(
        type_node,
        Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)
    ) {
        return false;
    }
    let resolved = resolved_name(type_node).unwrap_or_default();
    resolved
        .strip_prefix('\\')
        .unwrap_or(resolved)
        .eq_ignore_ascii_case(MOCK_OBJECT_CLASS)
}

/// Puts `#[\Fully\Qualified\Name]` on its own line in front of a class, after
/// the class's existing attributes and below its docblock.
pub fn add_class_attribute<'a>(arena: &'a Arena, class: &mut StmtClass<'a>, class_name: &str) {
    let mut parts = Vec::new_in(arena);
    for segment in class_name.split('\\') {
        parts.push(name_part(arena, segment, None));
    }
    let name = NameFullyQualified {
        ns_separator_tkn: Some(tokens::token(arena, TokenId::T_NS_SEPARATOR, "\\")),
        parts: Some(parts),
        ..Default::default()
    }
    .node(arena);
    let mut attrs = Vec::new_in(arena);
    attrs.push(
        Attribute {
            name: Some(name),
            ..Default::default()
        }
        .node(arena),
    );
    let line_break = tokens::whitespace(arena, &format!("\n{}", indentation(class_leading_token(class))));
    let has_groups = class.attr_groups.as_ref().is_some_and(|groups| !groups.is_empty());
    let open_trivia = match class_leading_token_mut(class) {
        Some(leading) if !has_groups => {
            let own = leading.free_floating;
            *leading = tokens::with_trivia(arena, leading, line_break);
            own
        }
        _ => line_break,
    };
    let open = tokens::token(arena, TokenId::T_ATTRIBUTE, "#[");
    let group = AttributeGroup {
        open_attribute_tkn: Some(tokens::with_trivia(arena, open, open_trivia)),
        attrs: Some(attrs),
        close_attribute_tkn: Some(tokens::char_token(arena, b']')),
        ..Default::default()
    }
    .node(arena);
    class.attr_groups.get_or_insert_with(|| Vec::new_in(arena)).push(group);
}

/// The indentation after the last line break in the token's trivia, "" when
/// something else follows it.
fn indentation(leading: Option<&Token<'_>>) -> String {
    let trivia: String = leading
        .and_then(|leading| leading.free_floating)
        .unwrap_or_default()
        .iter()
        .map(|each| text(each.value))
        .collect();
    match trivia.rsplit_once('\n') {
        Some((_, indent)) if indent.bytes().all(|byte| byte == b' ' || byte == b'\t') => indent.to_string(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Node;

    use super::{
        ALLOW_MOCK_OBJECTS_WITHOUT_EXPECTATIONS_ATTRIBUTE, add_class_attribute, inspect_local_scope, method_statements,
    };
    use crate::rule::internal::phpunit::variable_name;
    use crate::testing::{print, with_root};

    #[test]
    fn adds_a_class_attribute_below_the_docblock() {
        let source = "<?php\n\n/**\n * Doc\n */\nfinal class FooTest extends TestCase\n{\n}\n";
        let expected = concat!(
            "<?php\n\n/**\n * Doc\n */\n",
            "#[\\PHPUnit\\Framework\\Attributes\\AllowMockObjectsWithoutExpectations]\n",
            "final class FooTest extends TestCase\n{\n}\n",
        );
        let printed = with_root(source, |arena, root| {
            let Node::Root(file) = root else { panic!("root") };
            let Some(Node::StmtClass(class)) = file.stmts.as_deref_mut().and_then(|stmts| stmts.first_mut()) else {
                panic!("class");
            };
            add_class_attribute(arena, class, ALLOW_MOCK_OBJECTS_WITHOUT_EXPECTATIONS_ATTRIBUTE);
            print(root)
        });
        assert_eq!(printed, expected);
    }

    #[test]
    fn inspects_the_method_scope_only() {
        let source =
            "<?php class FooTest { function test() { $a = 1; $f = function () { $b = 2; }; $c = fn() => $d; } }";
        let names = with_root(source, |_, root| {
            let Node::Root(file) = root else { panic!("root") };
            let Some(Node::StmtClass(class)) = file.stmts.as_deref().and_then(|stmts| stmts.first()) else {
                panic!("class");
            };
            let Some(Node::StmtClassMethod(method)) = class.stmts.as_deref().and_then(|stmts| stmts.first()) else {
                panic!("method");
            };
            let mut names = Vec::new();
            inspect_local_scope(method_statements(method), &mut |node| {
                names.extend(variable_name(node).map(str::to_string))
            });
            names
        });
        assert_eq!(names, ["a", "f", "c"]);
    }
}
