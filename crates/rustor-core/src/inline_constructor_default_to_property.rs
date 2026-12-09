//! Moves a constant value a final class's constructor assigns to its own
//! property onto the property declaration: `private $name;` with
//! `$this->name = 'John';` in the constructor becomes `private $name = 'John';`.
//!
//! Only the leading run of plain `$this->x = <constant>;` statements is read,
//! optionally after `parent::__construct()`. A typed property takes only a
//! literal its type accepts as a default.

use std::collections::HashMap;

use php_parser::ast::{Arena, Node, StmtClass, StmtClassMethod, StmtExpression, StmtProperty, StmtPropertyList};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::leading::leading_token_mut;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{
    comment_text, inspect, inspect_mut, leading_token, remove_statements, token_comments, token_text,
};
use rustor_base::rule::internal::tokens::{self, Trivia};

/// Moves constant constructor defaults onto the property declarations.
pub struct InlineConstructorDefaultToProperty;

impl Rule for InlineConstructorDefaultToProperty {
    fn name(&self) -> &'static str {
        "inline-constructor-default-to-property"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node {
                changed |= inline_defaults(context.arena, class);
            }
            true
        });
        changed
    }
}

/// What a constant expression evaluates to, as far as its syntax tells;
/// Unknown covers constant fetches whose value is declared elsewhere.
#[derive(Clone, Copy, PartialEq)]
enum ValueKind {
    Unknown,
    Null,
    Int,
    Float,
    String,
    True,
    False,
    Array,
}

/// One assignment to move: the constructor statement, by index in its body,
/// and the property, by its list's index in the class and its own index.
struct Move {
    statement: usize,
    list: usize,
    property: usize,
}

/// Reports whether it changed the class.
fn inline_defaults<'a>(arena: &'a Arena, class: &mut StmtClass<'a>) -> bool {
    let Some((constructor_index, moves)) = decide(class) else {
        return false;
    };
    if moves.is_empty() {
        return false;
    }
    let Some(statements) = class.stmts.as_mut() else {
        return false;
    };

    // take each value out of its statement, with the statement's leading trivia
    let mut taken: Vec<(usize, usize, Node<'a>, Trivia<'a>)> = Vec::new();
    {
        let Some(body) = constructor_body_mut(&mut statements[constructor_index]) else {
            return !taken.is_empty();
        };
        for each in &moves {
            let Some(statement) = body.get_mut(each.statement) else {
                return !taken.is_empty();
            };
            let leading = leading_token(statement).and_then(|token| token.free_floating);
            let Node::StmtExpression(expression) = statement else {
                return !taken.is_empty();
            };
            let Some(Node::ExprAssign(assign)) = &mut expression.expr else {
                return !taken.is_empty();
            };
            let Some(value) = assign.expr.take() else {
                return !taken.is_empty();
            };
            taken.push((each.list, each.property, value, leading));
        }
        let mut position = 0;
        remove_statements(arena, body, &mut |_| {
            let remove = moves.iter().any(|each| each.statement == position);
            position += 1;
            remove
        });
    }

    for (list_index, property_index, value, leading) in taken {
        let Some(list_node) = statements.get_mut(list_index) else {
            continue;
        };
        if let Node::StmtPropertyList(list) = list_node
            && let Some(Node::StmtProperty(property)) =
                list.props.as_mut().and_then(|props| props.get_mut(property_index))
        {
            if property.equal_tkn.is_none() {
                let equal = tokens::with_trivia(arena, tokens::char_token(arena, b'='), tokens::whitespace(arena, " "));
                property.equal_tkn = Some(equal);
            }
            property.expr = Some(value);
        }
        if let Some(target) = leading_token_mut(list_node) {
            move_comments(arena, leading, target);
        }
    }
    true
}

/// The constructor index and the assignments to move, read before anything
/// changes.
fn decide(class: &StmtClass<'_>) -> Option<(usize, Vec<Move>)> {
    // a child class may skip the constructor and rely on the declared default
    if !has_modifier(class.modifiers.as_deref(), "final")
        || has_modifier(class.modifiers.as_deref(), "readonly")
        || has_hooks(class)
    {
        return None;
    }
    let statements = class.stmts.as_deref().unwrap_or_default();
    let (constructor_index, constructor) = statements.iter().enumerate().find_map(|(index, statement)| match statement {
        Node::StmtClassMethod(method)
            if matches!(&method.name, Some(Node::Identifier(name)) if text(name.value).eq_ignore_ascii_case("__construct")) =>
        {
            Some((index, &**method))
        }
        _ => None,
    })?;
    let Some(Node::StmtStmtList(body)) = &constructor.stmt else {
        return None;
    };

    let mut after_parent_call = false;
    let mut moves = Vec::new();
    // the value each property was given by an earlier move
    let mut assigned: HashMap<(usize, usize), &Node<'_>> = HashMap::new();
    for (index, statement) in body.stmts.iter().flatten().enumerate() {
        let Node::StmtExpression(expression) = statement else {
            break;
        };
        if expression.expr.as_ref().is_some_and(is_parent_construct_call) {
            after_parent_call = true;
            continue;
        }
        let Some((list, property, value)) =
            inline_assign(class, constructor, statement, expression, after_parent_call, &assigned)
        else {
            break;
        };
        assigned.insert((list, property), value);
        moves.push(Move {
            statement: index,
            list,
            property,
        });
    }
    Some((constructor_index, moves))
}

/// Where a `$this->x = <constant>;` statement moves to, and its value, or
/// none when the statement does not qualify.
fn inline_assign<'t, 'a>(
    class: &'t StmtClass<'a>,
    constructor: &StmtClassMethod<'a>,
    statement: &'t Node<'a>,
    expression: &'t StmtExpression<'a>,
    after_parent_call: bool,
    assigned: &HashMap<(usize, usize), &'t Node<'a>>,
) -> Option<(usize, usize, &'t Node<'a>)> {
    let Some(Node::ExprAssign(assign)) = &expression.expr else {
        return None;
    };
    let name = local_property_name(assign.var.as_ref()?)?;
    let value = assign.expr.as_ref()?;
    let kind = constant_kind(value)?;
    // only the statement's leading comments can move along, onto the property
    if comment_text(statement) != token_comments(leading_token(statement)) + &comment_text(value) {
        return None;
    }

    let (list_index, property_index, list, property) = find_property(class, name)?;
    if !type_accepts(list.r#type.as_ref(), kind) {
        return None;
    }
    let current = assigned
        .get(&(list_index, property_index))
        .copied()
        .or(property.expr.as_ref());
    if current.is_some_and(|current| !comment_text(current).is_empty()) {
        return None;
    }
    // the parent constructor may reach the property through an overridden
    // method, so it must be private and used nowhere but the constructor
    if after_parent_call
        && (!has_modifier(list.modifiers.as_deref(), "private") || is_referenced_outside(class, constructor, name))
    {
        return None;
    }
    Some((list_index, property_index, value))
}

/// Appends the comments of a removed statement to the trivia right before the
/// property declaration, each on its own line at the declaration's
/// indentation.
fn move_comments<'a>(arena: &'a Arena, source: Trivia<'a>, target: &mut &'a Token<'a>) {
    let existing = target.free_floating.unwrap_or_default();
    let mut indentation = String::new();
    if let Some(last) = existing.last()
        && last.id == TokenId::T_WHITESPACE
    {
        let value = String::from_utf8_lossy(last.bytes());
        indentation = value[value.rfind('\n').map_or(0, |index| index + 1)..].to_string();
    }
    let mut trivia = existing.to_vec();
    let mut changed = false;
    for item in source.unwrap_or_default() {
        if item.id != TokenId::T_COMMENT && item.id != TokenId::T_DOC_COMMENT {
            continue;
        }
        let comment = item.bytes();
        let end = comment
            .iter()
            .rposition(|&byte| byte != b'\r' && byte != b'\n')
            .map_or(0, |index| index + 1);
        let value: &'a [u8] = arena.alloc_slice_copy(&comment[..end]);
        trivia.push(Token {
            id: item.id,
            value: Some(value),
            position: None,
            free_floating: None,
        });
        if let Some(newline) = tokens::whitespace(arena, &format!("\n{indentation}")) {
            trivia.extend_from_slice(newline);
        }
        changed = true;
    }
    if changed {
        *target = tokens::with_trivia(arena, target, Some(arena.alloc_slice_copy(&trivia)));
    }
}

/// What a constant expression a property default can hold evaluates to, or
/// none when it is not one.
fn constant_kind(node: &Node<'_>) -> Option<ValueKind> {
    match node {
        Node::ScalarLnumber(_) => Some(ValueKind::Int),
        Node::ScalarDnumber(_) => Some(ValueKind::Float),
        Node::ScalarString(_) => Some(ValueKind::String),
        Node::ExprConstFetch(_) => {
            let name = token_text(node);
            Some(match name.strip_prefix('\\').unwrap_or(&name).to_lowercase().as_str() {
                "null" => ValueKind::Null,
                "true" => ValueKind::True,
                "false" => ValueKind::False,
                _ => ValueKind::Unknown,
            })
        }
        Node::ExprClassConstFetch(fetch) => {
            // static:: resolves late, so it is not allowed in a default
            if !is_plain_class_name(fetch.class.as_ref()) {
                return None;
            }
            matches!(fetch.r#const, Some(Node::Identifier(_))).then_some(ValueKind::Unknown)
        }
        Node::ExprUnaryMinus(unary) => signed_kind(unary.expr.as_ref()?),
        Node::ExprUnaryPlus(unary) => signed_kind(unary.expr.as_ref()?),
        Node::ExprArray(array) => {
            for item in array.items.iter().flatten() {
                let Node::ExprArrayItem(item) = item else {
                    return None;
                };
                if item.ellipsis_tkn.is_some() || item.ampersand_tkn.is_some() {
                    return None;
                }
                if let Some(key) = &item.key {
                    constant_kind(key)?;
                }
                constant_kind(item.val.as_ref()?)?;
            }
            Some(ValueKind::Array)
        }
        _ => None,
    }
}

/// [`constant_kind`] for the operand of a unary minus or plus: a number keeps
/// its kind, anything else constant is of unknown type.
fn signed_kind(operand: &Node<'_>) -> Option<ValueKind> {
    match constant_kind(operand)? {
        ValueKind::Array => None,
        kind @ (ValueKind::Int | ValueKind::Float) => Some(kind),
        _ => Some(ValueKind::Unknown),
    }
}

fn is_plain_class_name(node: Option<&Node<'_>>) -> bool {
    match node {
        Some(name @ Node::Name(_)) => !token_text(name).eq_ignore_ascii_case("static"),
        Some(Node::NameFullyQualified(_) | Node::NameRelative(_)) => true,
        _ => false,
    }
}

/// Whether a property of the declared type may carry a default of the kind.
/// An untyped property takes any constant.
fn type_accepts(type_node: Option<&Node<'_>>, kind: ValueKind) -> bool {
    let Some(type_node) = type_node else {
        return true;
    };
    match type_node {
        Node::Nullable(nullable) => return kind == ValueKind::Null || type_accepts(nullable.expr.as_ref(), kind),
        Node::Union(union) => {
            return union
                .types
                .iter()
                .flatten()
                .any(|member| type_accepts(Some(member), kind));
        }
        Node::Name(_) | Node::Identifier(_) => {}
        _ => return false,
    }
    match token_text(type_node).trim().to_lowercase().as_str() {
        "mixed" => true,
        "null" => kind == ValueKind::Null,
        "int" => kind == ValueKind::Int,
        "float" => kind == ValueKind::Int || kind == ValueKind::Float,
        "string" => kind == ValueKind::String,
        "bool" => kind == ValueKind::True || kind == ValueKind::False,
        "true" => kind == ValueKind::True,
        "false" => kind == ValueKind::False,
        "array" | "iterable" => kind == ValueKind::Array,
        _ => false,
    }
}

/// x of a `$this->x` fetch.
fn local_property_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    let Node::ExprPropertyFetch(fetch) = node else {
        return None;
    };
    if !fetch.var.as_ref().is_some_and(is_this) {
        return None;
    }
    match &fetch.prop {
        Some(Node::Identifier(identifier)) => Some(text(identifier.value)),
        _ => None,
    }
}

fn is_this(node: &Node<'_>) -> bool {
    let Node::ExprVariable(variable) = node else {
        return false;
    };
    matches!(&variable.name, Some(Node::Identifier(identifier)) if text(identifier.value) == "$this")
}

/// Matches `parent::__construct(...)` whose arguments do not touch `$this`.
fn is_parent_construct_call(node: &Node<'_>) -> bool {
    let Node::ExprStaticCall(call) = node else {
        return false;
    };
    let Some(class_name @ Node::Name(_)) = &call.class else {
        return false;
    };
    if !token_text(class_name).eq_ignore_ascii_case("parent") {
        return false;
    }
    if !matches!(&call.call, Some(Node::Identifier(method)) if text(method.value).eq_ignore_ascii_case("__construct")) {
        return false;
    }
    call.args.iter().flatten().all(|argument| {
        let mut uses_this = false;
        inspect(argument, &mut |node| {
            if is_this(node) {
                uses_this = true;
            }
            !uses_this
        });
        !uses_this
    })
}

/// Whether any class member but the constructor fetches a property of that
/// name, or fetches one by a computed name.
fn is_referenced_outside<'a>(class: &StmtClass<'a>, constructor: &StmtClassMethod<'a>, name: &str) -> bool {
    let mut referenced = false;
    for statement in class.stmts.iter().flatten() {
        if matches!(statement, Node::StmtClassMethod(method) if std::ptr::eq(&**method, constructor)) {
            continue;
        }
        inspect(statement, &mut |node| {
            let property = match node {
                Node::ExprPropertyFetch(fetch) => &fetch.prop,
                Node::ExprNullsafePropertyFetch(fetch) => &fetch.prop,
                _ => return !referenced,
            };
            match property {
                Some(Node::Identifier(identifier)) if text(identifier.value) != name => {}
                _ => referenced = true,
            }
            !referenced
        });
        if referenced {
            return true;
        }
    }
    false
}

/// The non-static, non-readonly declaration of the named property in the
/// class body, with the index of its list and its own index.
fn find_property<'t, 'a>(
    class: &'t StmtClass<'a>,
    name: &str,
) -> Option<(usize, usize, &'t StmtPropertyList<'a>, &'t StmtProperty<'a>)> {
    for (list_index, statement) in class.stmts.iter().flatten().enumerate() {
        let Node::StmtPropertyList(list) = statement else {
            continue;
        };
        for (property_index, item) in list.props.iter().flatten().enumerate() {
            let Node::StmtProperty(property) = item else {
                continue;
            };
            let Some(Node::ExprVariable(variable)) = &property.var else {
                continue;
            };
            let Some(Node::Identifier(identifier)) = &variable.name else {
                continue;
            };
            if text(identifier.value).strip_prefix('$') != Some(name) {
                continue;
            }
            if has_modifier(list.modifiers.as_deref(), "static") || has_modifier(list.modifiers.as_deref(), "readonly")
            {
                return None;
            }
            return Some((list_index, property_index, &**list, &**property));
        }
    }
    None
}

fn has_hooks(class: &StmtClass<'_>) -> bool {
    class.stmts.iter().flatten().any(|statement| {
        matches!(statement, Node::StmtPropertyList(list) if list.hooks.is_some() || list.open_curly_bracket_tkn.is_some())
    })
}

fn has_modifier(modifiers: Option<&[Node<'_>]>, name: &str) -> bool {
    modifiers.unwrap_or_default().iter().any(|modifier| {
        matches!(modifier, Node::Identifier(identifier) if text(identifier.value).eq_ignore_ascii_case(name))
    })
}

fn constructor_body_mut<'t, 'a>(constructor: &'t mut Node<'a>) -> Option<&'t mut php_parser::ast::Vec<'a, Node<'a>>> {
    let Node::StmtClassMethod(method) = constructor else {
        return None;
    };
    let Some(Node::StmtStmtList(body)) = &mut method.stmt else {
        return None;
    };
    body.stmts.as_mut()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn moves_a_string_default_onto_the_property() {
        assert_rule(
            &InlineConstructorDefaultToProperty,
            "<?php\nfinal class SomeClass\n{\n    private $name;\n\n    public function __construct()\n    {\n        $this->name = 'John';\n    }\n}",
            "<?php\nfinal class SomeClass\n{\n    private $name = 'John';\n\n    public function __construct()\n    {\n    }\n}",
        );
    }

    #[test]
    fn moves_defaults_of_a_multi_property_declaration() {
        assert_rule(
            &InlineConstructorDefaultToProperty,
            "<?php\nfinal class SomeClass\n{\n    private $first, $second;\n\n    public function __construct()\n    {\n        $this->first = 1;\n        $this->second = [true, 'key' => -2.5];\n    }\n}",
            "<?php\nfinal class SomeClass\n{\n    private $first = 1, $second = [true, 'key' => -2.5];\n\n    public function __construct()\n    {\n    }\n}",
        );
    }

    #[test]
    fn moves_the_comment_of_the_assignment_above_the_property() {
        assert_rule(
            &InlineConstructorDefaultToProperty,
            "<?php\nfinal class SomeClass\n{\n    private $name;\n\n    public function __construct()\n    {\n        // the default\n        $this->name = 'John';\n    }\n}",
            "<?php\nfinal class SomeClass\n{\n    // the default\n    private $name = 'John';\n\n    public function __construct()\n    {\n    }\n}",
        );
    }

    #[test]
    fn stops_at_the_first_statement_of_another_shape() {
        assert_rule(
            &InlineConstructorDefaultToProperty,
            "<?php\nfinal class SomeClass\n{\n    private $age;\n    private $name;\n\n    public function __construct()\n    {\n        $this->age = 20;\n        $this->init();\n        $this->name = 'John';\n    }\n}",
            "<?php\nfinal class SomeClass\n{\n    private $age = 20;\n    private $name;\n\n    public function __construct()\n    {\n        $this->init();\n        $this->name = 'John';\n    }\n}",
        );
    }

    #[test]
    fn moves_a_typed_default_its_type_accepts() {
        assert_rule(
            &InlineConstructorDefaultToProperty,
            "<?php\nfinal class SomeClass\n{\n    private ?array $items;\n\n    public function __construct()\n    {\n        $this->items = [];\n    }\n}",
            "<?php\nfinal class SomeClass\n{\n    private ?array $items = [];\n\n    public function __construct()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_typed_property_whose_type_would_reject_the_literal_as_a_default() {
        let source = "<?php\nfinal class SomeClass\n{\n    private int $count;\n\n    public function __construct()\n    {\n        $this->count = '5';\n    }\n}";
        assert_rule(&InlineConstructorDefaultToProperty, source, source);
    }

    #[test]
    fn keeps_a_typed_property_assigned_a_constant_of_unknown_type() {
        let source = "<?php\nfinal class SomeClass\n{\n    private int $count;\n\n    public function __construct()\n    {\n        $this->count = self::COUNT;\n    }\n}";
        assert_rule(&InlineConstructorDefaultToProperty, source, source);
    }

    #[test]
    fn moves_a_private_property_only_used_by_the_constructor_past_the_parent_call() {
        assert_rule(
            &InlineConstructorDefaultToProperty,
            "<?php\nfinal class SomeClass extends Base\n{\n    private array $types;\n\n    public function __construct()\n    {\n        parent::__construct();\n\n        $this->types = ['token'];\n    }\n}",
            "<?php\nfinal class SomeClass extends Base\n{\n    private array $types = ['token'];\n\n    public function __construct()\n    {\n        parent::__construct();\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_protected_property_the_parent_constructor_may_fill() {
        let source = "<?php\nfinal class SomeClass extends Base\n{\n    protected array $types;\n\n    public function __construct()\n    {\n        parent::__construct();\n        $this->types = ['token'];\n    }\n}";
        assert_rule(&InlineConstructorDefaultToProperty, source, source);
    }

    #[test]
    fn keeps_a_private_property_past_the_parent_call_another_method_reads() {
        let source = "<?php\nfinal class SomeClass extends Base\n{\n    private array $types;\n\n    public function __construct()\n    {\n        parent::__construct();\n        $this->types = ['token'];\n    }\n\n    protected function types(): array\n    {\n        return $this->types;\n    }\n}";
        assert_rule(&InlineConstructorDefaultToProperty, source, source);
    }

    #[test]
    fn keeps_a_class_that_is_not_final() {
        let source = "<?php\nclass SomeClass\n{\n    private $name;\n\n    public function __construct()\n    {\n        $this->name = 'John';\n    }\n}";
        assert_rule(&InlineConstructorDefaultToProperty, source, source);
    }

    #[test]
    fn keeps_a_readonly_property() {
        let source = "<?php\nfinal class SomeClass\n{\n    private readonly string $name;\n\n    public function __construct()\n    {\n        $this->name = 'John';\n    }\n}";
        assert_rule(&InlineConstructorDefaultToProperty, source, source);
    }

    #[test]
    fn keeps_a_static_late_bound_constant() {
        let source = "<?php\nfinal class SomeClass\n{\n    private $name;\n\n    public function __construct()\n    {\n        $this->name = static::NAME;\n    }\n}";
        assert_rule(&InlineConstructorDefaultToProperty, source, source);
    }

    #[test]
    fn keeps_a_dynamic_value() {
        let source = "<?php\nfinal class SomeClass\n{\n    private $name;\n\n    public function __construct($name)\n    {\n        $this->name = -$name;\n    }\n}";
        assert_rule(&InlineConstructorDefaultToProperty, source, source);
    }

    #[test]
    fn keeps_an_assignment_with_a_comment_before_the_semicolon() {
        let source = "<?php\nfinal class SomeClass\n{\n    private $name;\n\n    public function __construct()\n    {\n        $this->name = 'John' /* why */;\n    }\n}";
        assert_rule(&InlineConstructorDefaultToProperty, source, source);
    }
}
