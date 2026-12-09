//! Swaps Doctrine ORM's TypedExpression for ExpressionWithReturnType, a port of Rector's
//! TypedExpressionToExpressionWithReturnTypeRector: `getReturnType(): Type` returning `Type::getType($name)`
//! becomes `getReturnTypeName(): string` returning `$name`.

use php_parser::ast::{Node, StmtClass, StmtClassMethod};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::is_name;
use rustor_base::rule::internal::methodreturn::type_identifier;
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, identifier_name, move_leading_trivia};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::tokens;

const TYPED_EXPRESSION_INTERFACE: &str = "Doctrine\\ORM\\Query\\AST\\TypedExpression";
const EXPRESSION_WITH_RETURN_TYPE_INTERFACE: &str = "Doctrine\\ORM\\Query\\AST\\ExpressionWithReturnType";
const TYPE_CLASS: &str = "Doctrine\\DBAL\\Types\\Type";

/// Swaps TypedExpression for ExpressionWithReturnType.
#[derive(Default)]
pub struct TypedExpressionToExpressionWithReturnType;

impl Rule for TypedExpressionToExpressionWithReturnType {
    fn name(&self) -> &'static str {
        "doctrine-typed-expression-to-expression-with-return-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            let Some(index) = typed_expression_index(class) else {
                return true;
            };
            changed = true;
            if let Some(implemented) = class
                .implements
                .as_mut()
                .and_then(|implements| implements.get_mut(index))
            {
                let trivia = leading_token(implemented).and_then(|token| token.free_floating);
                *implemented = fully_qualified_name(arena, EXPRESSION_WITH_RETURN_TYPE_INTERFACE, trivia);
            }
            let Some(method) = find_method_mut(class, "getReturnType") else {
                return true;
            };
            if let Some(Node::Identifier(identifier)) = method.name.as_mut() {
                if let Some(token) = identifier.identifier_tkn {
                    identifier.identifier_tkn = Some(tokens::with_value(arena, token, "getReturnTypeName"));
                }
                identifier.value = Some(b"getReturnTypeName");
            }
            let mut string_type = type_identifier(arena, "string");
            if let Some(leading) = method.return_type.as_ref().and_then(leading_token) {
                set_leading_trivia(arena, &mut string_type, leading.free_floating);
            }
            method.return_type = Some(string_type);
            let Some(Node::StmtStmtList(body)) = method.stmt.as_mut() else {
                return true;
            };
            let Some(Node::StmtReturn(return_statement)) = body.stmts.as_mut().and_then(|stmts| stmts.first_mut())
            else {
                return true;
            };
            let Some(mut static_call) = return_statement.expr.take() else {
                return true;
            };
            let type_name = match &mut static_call {
                Node::ExprStaticCall(call) => match call.args.as_mut().and_then(|arguments| arguments.first_mut()) {
                    Some(Node::Argument(argument)) => argument.expr.take(),
                    _ => None,
                },
                _ => None,
            };
            match type_name {
                Some(mut type_name) => {
                    move_leading_trivia(arena, &static_call, &mut type_name);
                    return_statement.expr = Some(type_name);
                }
                None => return_statement.expr = Some(static_call),
            }
            true
        });
        changed
    }
}

/// The position of TypedExpression among the interfaces of a concrete class whose `getReturnType()` only returns
/// `Type::getType($name)` and that nothing in the class calls.
fn typed_expression_index(class: &StmtClass<'_>) -> Option<usize> {
    if class
        .modifiers
        .iter()
        .flatten()
        .any(|modifier| identifier_name(Some(modifier)).is_some_and(|name| name.eq_ignore_ascii_case("abstract")))
    {
        return None;
    }
    let mut typed_expression_index = None;
    for (index, implemented) in class.implements.iter().flatten().enumerate() {
        if is_name(Some(implemented), EXPRESSION_WITH_RETURN_TYPE_INTERFACE) {
            return None;
        }
        if is_name(Some(implemented), TYPED_EXPRESSION_INTERFACE) {
            typed_expression_index = Some(index);
        }
    }
    let index = typed_expression_index?;
    if find_method(class, "getReturnTypeName").is_some() {
        return None;
    }
    let method = find_method(class, "getReturnType")?;
    if !matches_get_type_return(method) || calls_get_return_type(class) {
        return None;
    }
    Some(index)
}

/// The class's method of that name, in any casing.
fn find_method<'t, 'a>(class: &'t StmtClass<'a>, method_name: &str) -> Option<&'t StmtClassMethod<'a>> {
    class.stmts.iter().flatten().find_map(|statement| match statement {
        Node::StmtClassMethod(method)
            if identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case(method_name)) =>
        {
            Some(&**method)
        }
        _ => None,
    })
}

fn find_method_mut<'t, 'a>(class: &'t mut StmtClass<'a>, method_name: &str) -> Option<&'t mut StmtClassMethod<'a>> {
    class.stmts.iter_mut().flatten().find_map(|statement| match statement {
        Node::StmtClassMethod(method)
            if identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case(method_name)) =>
        {
            Some(&mut **method)
        }
        _ => None,
    })
}

/// Whether the body is only `return Type::getType($name);`.
fn matches_get_type_return(method: &StmtClassMethod<'_>) -> bool {
    let Some(Node::StmtStmtList(body)) = method.stmt.as_ref() else {
        return false;
    };
    let Some([Node::StmtReturn(return_statement)]) = body.stmts.as_deref() else {
        return false;
    };
    let Some(Node::ExprStaticCall(call)) = return_statement.expr.as_ref() else {
        return false;
    };
    if !is_name(call.class.as_ref(), TYPE_CLASS)
        || !identifier_name(call.call.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("getType"))
    {
        return false;
    }
    matches!(call.args.as_deref(), Some([Node::Argument(argument)])
        if argument.expr.is_some() && argument.variadic_tkn.is_none())
}

/// Whether anything in the class calls a getReturnType() method, which the rename would break.
fn calls_get_return_type(class: &StmtClass<'_>) -> bool {
    let mut found = false;
    for statement in class.stmts.iter().flatten() {
        inspect(statement, &mut |node| {
            let name = match node {
                Node::ExprMethodCall(call) => call.method.as_ref(),
                Node::ExprNullsafeMethodCall(call) => call.method.as_ref(),
                Node::ExprStaticCall(call) => call.call.as_ref(),
                _ => return true,
            };
            if identifier_name(name).is_some_and(|name| name.eq_ignore_ascii_case("getReturnType")) {
                found = true;
            }
            !found
        });
    }
    found
}

#[cfg(test)]
mod tests {
    use super::TypedExpressionToExpressionWithReturnType;
    use rustor_base::testing::assert_rule;

    fn assert_applies(source: &str, expected: &str) {
        assert_rule(&TypedExpressionToExpressionWithReturnType, source, expected);
    }

    #[test]
    fn swaps_typedexpression_for_expressionwithreturntype() {
        assert_applies(
            r#"<?php
use Doctrine\DBAL\Types\Type;
use Doctrine\DBAL\Types\Types;
use Doctrine\ORM\Query\AST\Functions\FunctionNode;
use Doctrine\ORM\Query\AST\TypedExpression;
final class Now extends FunctionNode implements TypedExpression
{
    public function getReturnType(): Type
    {
        return Type::getType(Types::DATETIME_IMMUTABLE);
    }
}"#,
            r#"<?php
use Doctrine\DBAL\Types\Type;
use Doctrine\DBAL\Types\Types;
use Doctrine\ORM\Query\AST\Functions\FunctionNode;
use Doctrine\ORM\Query\AST\TypedExpression;
final class Now extends FunctionNode implements \Doctrine\ORM\Query\AST\ExpressionWithReturnType
{
    public function getReturnTypeName(): string
    {
        return Types::DATETIME_IMMUTABLE;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_computed_type_and_a_class_calling_getreturntype() {
        let source = r#"<?php
use Doctrine\DBAL\Types\Type;
use Doctrine\DBAL\Types\Types;
use Doctrine\ORM\Query\AST\TypedExpression;
final class Computed implements TypedExpression
{
    private bool $immutable = true;

    public function getReturnType(): Type
    {
        if ($this->immutable) {
            return Type::getType(Types::DATETIME_IMMUTABLE);
        }

        return Type::getType(Types::DATETIME_MUTABLE);
    }
}
final class Calling implements TypedExpression
{
    public function getSql(): string
    {
        return $this->getReturnType()->getName();
    }

    public function getReturnType(): Type
    {
        return Type::getType(Types::INTEGER);
    }
}"#;
        assert_applies(source, source);
    }
}
