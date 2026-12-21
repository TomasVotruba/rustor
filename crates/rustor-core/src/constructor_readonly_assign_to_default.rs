//! Moves a literal a final class's constructor assigns to its own readonly
//! property onto the property, as PHP 8.6 lets a readonly property carry a
//! default. Only the leading run of plain `$this->x = <literal>;` statements
//! is read, and the class must be final and carry no attribute or annotation.

use php_parser::ast::{Arena, Node, StmtClass, StmtPropertyList};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::tokens;

/// Moves literal constructor assignments of readonly properties onto the
/// property declarations.
pub struct ConstructorReadonlyAssignToDefault {
    pub php_version: Option<Version>,
}

impl Rule for ConstructorReadonlyAssignToDefault {
    fn name(&self) -> &'static str {
        "constructor-readonly-assign-to-default"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["readonly"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 6)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            if let Some(moves) = plan_moves(node)
                && let Node::StmtClass(class) = node
            {
                apply_moves(arena, class, &moves);
                changed = true;
            }
            true
        });
        changed
    }
}

/// What a literal evaluates to.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Null,
    Int,
    Float,
    String,
    True,
    False,
}

/// One assignment to move, by position: the constructor statement, and the
/// property list and property it lands on.
struct Move {
    statement: usize,
    property_list: usize,
    property: usize,
}

/// The constructor position and the leading assignments that qualify.
struct Moves {
    constructor: usize,
    assignments: Vec<Move>,
}

fn plan_moves(node: &Node<'_>) -> Option<Moves> {
    let Node::StmtClass(class) = node else {
        return None;
    };
    if class.name.is_none()
        || !has_modifier(class.modifiers.as_deref(), "final")
        || class.attr_groups.as_ref().is_some_and(|groups| !groups.is_empty())
    {
        return None;
    }
    if nodewalk::token_comments(nodewalk::leading_token(node)).contains('@') {
        return None;
    }
    let statements = class.stmts.as_deref().unwrap_or_default();
    let constructor = statements.iter().position(|statement| {
        matches!(statement, Node::StmtClassMethod(method)
            if identifier_value(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case(b"__construct")))
    })?;
    let Node::StmtClassMethod(method) = &statements[constructor] else {
        return None;
    };
    let Some(Node::StmtStmtList(body)) = method.stmt.as_ref() else {
        return None;
    };

    let body_statements = body.stmts.as_deref().unwrap_or_default();
    let mut assignments: Vec<Move> = Vec::new();
    for (index, statement) in body_statements.iter().enumerate() {
        let next = match body_statements.get(index + 1) {
            Some(next) => nodewalk::leading_token(next),
            None => body.close_curly_bracket_tkn,
        };
        if !matches!(statement, Node::StmtExpression(_)) || has_trailing_comment(next) {
            break;
        }
        let Some((property_list, property)) = qualifying_target(class, statement) else {
            break;
        };
        // a property this run already gives a default is taken
        if assignments
            .iter()
            .any(|each| each.property_list == property_list && each.property == property)
        {
            break;
        }
        assignments.push(Move {
            statement: index,
            property_list,
            property,
        });
    }
    if assignments.is_empty() {
        return None;
    }
    Some(Moves {
        constructor,
        assignments,
    })
}

/// The position of the readonly property a `$this->x = <literal>;` statement
/// can move onto.
fn qualifying_target(class: &StmtClass<'_>, statement: &Node<'_>) -> Option<(usize, usize)> {
    if !nodewalk::comment_text(statement).is_empty() {
        return None;
    }
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = expression.expr.as_ref() else {
        return None;
    };
    let name = local_property_name(assign.var.as_ref()?)?;
    let kind = literal_kind(class, assign.expr.as_ref()?)?;
    let (list_index, property_index) = find_readonly_property(class, name)?;
    let Some(Node::StmtPropertyList(property_list)) = class.stmts.as_deref()?.get(list_index) else {
        return None;
    };
    let Some(Node::StmtProperty(property)) = property_list.props.as_deref()?.get(property_index) else {
        return None;
    };
    if property.expr.is_some() || !type_accepts(property_list.r#type.as_ref(), kind) {
        return None;
    }
    Some((list_index, property_index))
}

fn apply_moves<'a>(arena: &'a Arena, class: &mut StmtClass<'a>, moves: &Moves) {
    let Some(statements) = class.stmts.as_mut() else {
        return;
    };
    let mut values = Vec::new();
    if let Some(Node::StmtClassMethod(method)) = statements.get_mut(moves.constructor)
        && let Some(Node::StmtStmtList(body)) = method.stmt.as_mut()
        && let Some(body_statements) = body.stmts.as_mut()
    {
        for assignment in &moves.assignments {
            if let Some(Node::StmtExpression(expression)) = body_statements.get_mut(assignment.statement)
                && let Some(Node::ExprAssign(assign)) = expression.expr.as_mut()
            {
                values.push(assign.expr.take());
            }
        }
        let mut index = 0;
        nodewalk::remove_statements(arena, body_statements, &mut |_| {
            let moved = moves.assignments.iter().any(|each| each.statement == index);
            index += 1;
            moved
        });
    }
    for (assignment, value) in moves.assignments.iter().zip(values) {
        if let Some(Node::StmtPropertyList(property_list)) = statements.get_mut(assignment.property_list)
            && let Some(Node::StmtProperty(property)) = property_list
                .props
                .as_mut()
                .and_then(|props| props.get_mut(assignment.property))
        {
            property.equal_tkn = Some(tokens::with_trivia(
                arena,
                tokens::char_token(arena, b'='),
                tokens::whitespace(arena, " "),
            ));
            property.expr = value;
        }
    }
}

/// What an expression evaluates to, when it is a literal or a `self::` fetch
/// of a literal constant the class declares.
fn literal_kind(class: &StmtClass<'_>, expr: &Node<'_>) -> Option<Kind> {
    match expr {
        Node::ScalarLnumber(_) => Some(Kind::Int),
        Node::ScalarDnumber(_) => Some(Kind::Float),
        Node::ScalarString(_) => Some(Kind::String),
        Node::ExprConstFetch(fetch) => {
            let text = nodewalk::token_text(fetch.r#const.as_ref()?);
            match text.strip_prefix('\\').unwrap_or(&text).to_lowercase().as_str() {
                "null" => Some(Kind::Null),
                "true" => Some(Kind::True),
                "false" => Some(Kind::False),
                _ => None,
            }
        }
        Node::ExprUnaryMinus(unary) => number_kind(unary.expr.as_ref()?),
        Node::ExprUnaryPlus(unary) => number_kind(unary.expr.as_ref()?),
        Node::ExprClassConstFetch(fetch) => {
            let class_name @ Node::Name(_) = fetch.class.as_ref()? else {
                return None;
            };
            if !nodewalk::token_text(class_name).trim().eq_ignore_ascii_case("self") {
                return None;
            }
            let constant_name = identifier_value(fetch.r#const.as_ref())?;
            let value = find_constant_value(class, constant_name)?;
            // a constant pointing at another self:: constant is not followed
            if matches!(value, Node::ExprClassConstFetch(_)) {
                return None;
            }
            literal_kind(class, value)
        }
        _ => None,
    }
}

fn number_kind(operand: &Node<'_>) -> Option<Kind> {
    match operand {
        Node::ScalarLnumber(_) => Some(Kind::Int),
        Node::ScalarDnumber(_) => Some(Kind::Float),
        _ => None,
    }
}

/// The value of the named constant the class itself declares.
fn find_constant_value<'t, 'a>(class: &'t StmtClass<'a>, name: &[u8]) -> Option<&'t Node<'a>> {
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassConstList(constant_list) = statement else {
            continue;
        };
        for item in constant_list.consts.iter().flatten() {
            if let Node::StmtConstant(constant) = item
                && identifier_value(constant.name.as_ref()) == Some(name)
            {
                return constant.expr.as_ref();
            }
        }
    }
    None
}

/// Whether a property of the declared type may carry a default of the kind,
/// as an ill-typed default is a compile error.
fn type_accepts(type_node: Option<&Node<'_>>, kind: Kind) -> bool {
    let Some(type_node) = type_node else {
        return false;
    };
    match type_node {
        Node::Nullable(nullable) => kind == Kind::Null || type_accepts(nullable.expr.as_ref(), kind),
        Node::Union(union) => union
            .types
            .iter()
            .flatten()
            .any(|member| type_accepts(Some(member), kind)),
        Node::Name(_) | Node::Identifier(_) => match nodewalk::token_text(type_node).trim().to_lowercase().as_str() {
            "mixed" => true,
            "null" => kind == Kind::Null,
            "int" => kind == Kind::Int,
            "float" => kind == Kind::Int || kind == Kind::Float,
            "string" => kind == Kind::String,
            "bool" => kind == Kind::True || kind == Kind::False,
            "true" => kind == Kind::True,
            "false" => kind == Kind::False,
            _ => false,
        },
        _ => false,
    }
}

/// Whether a comment sits on the line the previous statement ends, which
/// would be left stranded once that statement goes.
fn has_trailing_comment(next: Option<&Token<'_>>) -> bool {
    for trivia in next.and_then(|token| token.free_floating).unwrap_or_default() {
        if trivia.id == TokenId::T_COMMENT || trivia.id == TokenId::T_DOC_COMMENT {
            return true;
        }
        if trivia.id == TokenId::T_WHITESPACE && trivia.bytes().contains(&b'\n') {
            return false;
        }
    }
    false
}

/// x of a `$this->x` fetch.
fn local_property_name<'a>(node: &Node<'a>) -> Option<&'a [u8]> {
    let Node::ExprPropertyFetch(fetch) = node else {
        return None;
    };
    let Some(Node::ExprVariable(variable)) = fetch.var.as_ref() else {
        return None;
    };
    if identifier_value(variable.name.as_ref()) != Some(b"$this") {
        return None;
    }
    identifier_value(fetch.prop.as_ref())
}

/// The position of the named property's declaration, when it is a typed,
/// non-static readonly property without attributes or hooks.
fn find_readonly_property(class: &StmtClass<'_>, name: &[u8]) -> Option<(usize, usize)> {
    for (list_index, statement) in class.stmts.iter().flatten().enumerate() {
        let Node::StmtPropertyList(property_list) = statement else {
            continue;
        };
        for (property_index, item) in property_list.props.iter().flatten().enumerate() {
            let Node::StmtProperty(property) = item else {
                continue;
            };
            let Some(Node::ExprVariable(variable)) = property.var.as_ref() else {
                continue;
            };
            let Some(variable_name) = identifier_value(variable.name.as_ref()) else {
                continue;
            };
            if variable_name.strip_prefix(b"$") != Some(name) {
                continue;
            }
            if !is_plain_readonly(property_list) {
                return None;
            }
            return Some((list_index, property_index));
        }
    }
    None
}

fn is_plain_readonly(property_list: &StmtPropertyList<'_>) -> bool {
    let modifiers = property_list.modifiers.as_deref();
    has_modifier(modifiers, "readonly")
        && !has_modifier(modifiers, "static")
        && property_list.r#type.is_some()
        && property_list
            .attr_groups
            .as_ref()
            .is_none_or(|groups| groups.is_empty())
        && property_list.hooks.is_none()
}

fn has_modifier(modifiers: Option<&[Node<'_>]>, name: &str) -> bool {
    modifiers.unwrap_or_default().iter().any(|modifier| {
        identifier_value(Some(modifier)).is_some_and(|value| value.eq_ignore_ascii_case(name.as_bytes()))
    })
}

fn identifier_value<'a>(node: Option<&Node<'a>>) -> Option<&'a [u8]> {
    match node {
        Some(Node::Identifier(identifier)) => identifier.value,
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::ConstructorReadonlyAssignToDefault;
    use rustor_base::testing::assert_rule;

    fn rule() -> ConstructorReadonlyAssignToDefault {
        ConstructorReadonlyAssignToDefault { php_version: None }
    }

    #[test]
    fn moves_a_literal_onto_the_property() {
        assert_rule(
            &rule(),
            "<?php final class A {\n    public readonly int $number;\n\n    public function __construct()\n    {\n        $this->number = 100;\n    }\n}",
            "<?php final class A {\n    public readonly int $number = 100;\n\n    public function __construct()\n    {\n    }\n}",
        );
    }

    #[test]
    fn moves_the_leading_run_and_keeps_the_rest() {
        assert_rule(
            &rule(),
            "<?php final class A {\n    private readonly string $name;\n    private readonly ?int $limit;\n    private readonly int $count;\n\n    public function __construct(int $count)\n    {\n        $this->name = 'John';\n        $this->limit = null;\n        $this->count = $count;\n    }\n}",
            "<?php final class A {\n    private readonly string $name = 'John';\n    private readonly ?int $limit = null;\n    private readonly int $count;\n\n    public function __construct(int $count)\n    {\n        $this->count = $count;\n    }\n}",
        );
    }

    #[test]
    fn moves_a_self_constant_of_a_literal() {
        assert_rule(
            &rule(),
            "<?php final class A {\n    private const NAME = 'value';\n    public readonly string $name;\n    public function __construct() {\n        $this->name = self::NAME;\n    }\n}",
            "<?php final class A {\n    private const NAME = 'value';\n    public readonly string $name = self::NAME;\n    public function __construct() {\n    }\n}",
        );
    }

    #[test]
    fn moves_an_int_onto_a_float_property() {
        assert_rule(
            &rule(),
            "<?php final class A { public readonly float $ratio; public function __construct() { $this->ratio = -1; } }",
            "<?php final class A { public readonly float $ratio = -1; public function __construct() { } }",
        );
    }

    #[test]
    fn stops_at_the_first_statement_of_another_shape() {
        let source = "<?php final class A { public readonly int $a; public function __construct() { $this->init(); $this->a = 1; } }";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn leaves_an_open_class_untouched() {
        let source = "<?php class A { public readonly int $a; public function __construct() { $this->a = 1; } }";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn leaves_a_non_readonly_property_untouched() {
        let source = "<?php final class A { public int $a; public function __construct() { $this->a = 1; } }";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn leaves_a_conditional_assignment_untouched() {
        let source = "<?php final class A { public readonly int $a; public function __construct(bool $flag) { if ($flag) { $this->a = 1; } else { $this->a = 2; } } }";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn leaves_a_non_literal_value_untouched() {
        let source = "<?php final class A { public readonly \\stdClass $a; public readonly int $b; public function __construct() { $this->a = new \\stdClass(); $this->b = PHP_INT_MAX; } }";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn leaves_a_literal_the_type_would_reject_untouched() {
        let source =
            "<?php final class A { public readonly int $a; public function __construct() { $this->a = '5'; } }";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn leaves_a_class_with_an_attribute_untouched() {
        let source =
            "<?php #[Entity] final class A { public readonly int $a; public function __construct() { $this->a = 1; } }";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn leaves_an_annotated_class_untouched() {
        let source = "<?php\n/** @ORM\\Entity */\nfinal class A { public readonly int $a; public function __construct() { $this->a = 1; } }";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn leaves_a_property_with_an_attribute_untouched() {
        let source =
            "<?php final class A { #[Column] public readonly int $a; public function __construct() { $this->a = 1; } }";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn leaves_a_commented_assignment_untouched() {
        let source = "<?php final class A { public readonly int $a; public function __construct() {\n        // the answer\n        $this->a = 42;\n    } }";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn leaves_an_assignment_with_a_trailing_comment_untouched() {
        let source = "<?php final class A { public readonly int $a; public function __construct() {\n        $this->a = 42; // the answer\n    } }";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php final class A { public readonly int $a; public function __construct() { $this->a = 1; } }";
        let rule = ConstructorReadonlyAssignToDefault {
            php_version: Some(Version::new(8, 5)),
        };
        assert_rule(&rule, source, source);
    }
}
