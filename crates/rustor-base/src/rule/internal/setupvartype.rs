//! Types an untyped private property of a PHPUnit test case with the class its
//! `@var` tag names, when `setUp()` assigns it. The callers differ only in
//! which assigned values they accept.
//!
//! Beyond Rector `setUp()` must always run, the assignment must be a top-level
//! `setUp()` statement nothing before reads the property through, and nothing
//! else may write the property. The `@var` class must be known to exist.

use php_parser::ast::{Arena, Node, StmtClass, StmtPropertyList};
use php_parser::token::TokenId;
use php_parser::version::Version;
use php_parser::visitor::leading::leading_token_mut;
use php_parser::visitor::nsresolver::attributes_resolved_name;

use crate::classresolver::Registry;
use crate::rule::internal::docblock::{self, TagLine};
use crate::rule::internal::docclass::{self, Imports};
use crate::rule::internal::localcallee::is_this;
use crate::rule::internal::methodreturn::file_registry;
use crate::rule::internal::nodeutil::identifier_name;
use crate::rule::internal::nodewalk::{inspect, inspect_mut, leading_token};
use crate::rule::internal::phpunit::TestClasses;
use crate::rule::internal::propertyinit::has_modifier;
use crate::rule::internal::propertywrite;
use crate::rule::internal::tokens;

/// Types the eligible properties under root whose `setUp()` assignment
/// is_target accepts, reporting whether it typed any.
pub fn apply<'a>(
    arena: &'a Arena,
    root: &mut Node<'a>,
    php_version: Option<Version>,
    class_registry: Option<&Registry>,
    is_target: &dyn Fn(&Node<'_>) -> bool,
) -> bool {
    if php_version.is_some_and(|version| version.less(&Version::new(7, 4))) {
        return false;
    }
    let file_wide;
    let class_registry = match class_registry {
        Some(class_registry) => class_registry,
        None => {
            file_wide = file_registry(root);
            &file_wide
        }
    };
    let imports = docclass::collect(root);
    let test_classes = TestClasses::with_class_registry(root, Some(class_registry));

    let mut changed = false;
    inspect_mut(root, &mut |node| {
        if matches!(node, Node::StmtClass(_)) {
            changed |= type_class(arena, node, class_registry, &test_classes, &imports, is_target);
        }
        true
    });
    changed
}

/// A property to type: its statement index, the class and whether the `@var`
/// tag goes.
struct Typing {
    index: usize,
    class_name: String,
    drop_tag: bool,
}

fn type_class<'a>(
    arena: &'a Arena,
    class_node: &mut Node<'a>,
    class_registry: &Registry,
    test_classes: &TestClasses,
    imports: &Imports,
    is_target: &dyn Fn(&Node<'_>) -> bool,
) -> bool {
    let typings = typings(class_node, class_registry, test_classes, imports, is_target);
    let Node::StmtClass(class) = class_node else {
        return false;
    };
    let Some(statements) = class.stmts.as_mut() else {
        return false;
    };
    let mut changed = false;
    for typing in typings {
        let Some(statement) = statements.get_mut(typing.index) else {
            continue;
        };
        if let Node::StmtPropertyList(list) = statement {
            add_property_type(arena, list, &format!("\\{}", typing.class_name));
            changed = true;
        }
        if typing.drop_tag {
            docblock::remove_tags(arena, leading_token_mut(statement), |tag| tag.name == "@var");
            changed = true;
        }
    }
    changed
}

fn typings(
    class_node: &Node<'_>,
    class_registry: &Registry,
    test_classes: &TestClasses,
    imports: &Imports,
    is_target: &dyn Fn(&Node<'_>) -> bool,
) -> Vec<Typing> {
    let mut typings = Vec::new();
    let Node::StmtClass(class) = class_node else {
        return typings;
    };
    if class.name.is_none() || !test_classes.is_test_case(class) || !set_up_always_runs(class, class_registry) {
        return typings;
    }
    let Some(set_up) = find_method(class, "setUp") else {
        return typings;
    };
    let Some(Node::StmtStmtList(set_up_body)) = &set_up.stmt else {
        return typings;
    };
    let statements = class.stmts.as_deref().unwrap_or_default();
    // a used trait body runs inside the class and may write any property
    if statements
        .iter()
        .any(|statement| matches!(statement, Node::StmtTraitUse(_)))
    {
        return typings;
    }

    let writes = propertywrite::collect(class_node);
    if writes.computed {
        return typings;
    }

    let set_up_statements = set_up_body.stmts.as_deref().unwrap_or_default();
    for (index, statement) in statements.iter().enumerate() {
        let Node::StmtPropertyList(list) = statement else {
            continue;
        };
        let Some(name) = typeable_property(list) else {
            continue;
        };
        if writes.counts.get(name) != Some(&1) {
            continue;
        }
        let Some(value) = set_up_assignment(set_up_statements, name) else {
            continue;
        };
        if !is_target(value) {
            continue;
        }
        if let Some((class_name, drop_tag)) = var_tag_class(statement, class_registry, imports) {
            typings.push(Typing {
                index,
                class_name,
                drop_tag,
            });
        }
    }
    typings
}

/// The class the single `@var` tag above the property names, and whether the
/// tag says nothing more - no generic argument, no description.
fn var_tag_class(statement: &Node<'_>, class_registry: &Registry, imports: &Imports) -> Option<(String, bool)> {
    let (_, comment) = docblock::doc_comment(leading_token(statement))?;
    if docblock::count_tags(comment, "@var") != 1 {
        return None;
    }
    let mut var_tag = TagLine::default();
    for line in comment.split('\n') {
        if let Some(tag) = docblock::parse_tag_line(line)
            && tag.name == "@var"
        {
            var_tag = tag;
        }
    }

    let (class_name, generic) = var_tag.r#type.split_once('<').unwrap_or((&var_tag.r#type, ""));
    if !generic.is_empty() && !generic.ends_with('>') {
        return None;
    }
    let fully_qualified = imports.resolve(class_name)?;
    if !imports.known_in(&fully_qualified, Some(class_registry)) {
        return None;
    }
    Some((fully_qualified, generic.is_empty() && var_tag.description.is_empty()))
}

/// Whether no subclass can replace `setUp()`.
fn set_up_always_runs(class: &StmtClass<'_>, class_registry: &Registry) -> bool {
    if has_modifier(class.modifiers.as_deref(), "final") {
        return true;
    }
    let Some(class_fqn) = attributes_resolved_name(&class.attributes) else {
        return false;
    };
    class_registry
        .descendant_overrides(class_fqn, "setUp")
        .is_some_and(|overrides| overrides.is_empty())
}

/// The value of the top-level `$this->name = value;` statement of `setUp()`.
/// A statement before it that names the property or calls a method on `$this`
/// could read the property while still unset, which an untyped property
/// survives and a typed one does not.
fn set_up_assignment<'t, 'a>(statements: &'t [Node<'a>], name: &str) -> Option<&'t Node<'a>> {
    for statement in statements {
        if let Node::StmtExpression(expression) = statement
            && let Some(Node::ExprAssign(assign)) = &expression.expr
            && this_property_name(assign.var.as_ref()) == Some(name)
        {
            let value = assign.expr.as_ref()?;
            return (!reads_this(value, name, false)).then_some(value);
        }
        if reads_this(statement, name, true) {
            return None;
        }
    }
    None
}

/// Whether the node fetches `$this->name`, or with method_calls set, calls a
/// method on `$this`.
fn reads_this(node: &Node<'_>, name: &str, method_calls: bool) -> bool {
    let mut found = false;
    inspect(node, &mut |child| {
        match child {
            Node::ExprPropertyFetch(_) if this_property_name(Some(child)) == Some(name) => found = true,
            Node::ExprMethodCall(call) if method_calls && is_this(call.var.as_ref()) => found = true,
            _ => {}
        }
        !found
    });
    found
}

/// The name, without `$`, of the single private, non-static, untyped property
/// without a default that a list declares.
fn typeable_property<'a>(list: &StmtPropertyList<'a>) -> Option<&'a str> {
    if list.r#type.is_some() || list.hooks.is_some() {
        return None;
    }
    if !has_modifier(list.modifiers.as_deref(), "private") || has_modifier(list.modifiers.as_deref(), "static") {
        return None;
    }
    let [Node::StmtProperty(property)] = list.props.as_deref()? else {
        return None;
    };
    if property.expr.is_some() {
        return None;
    }
    let Some(Node::ExprVariable(variable)) = &property.var else {
        return None;
    };
    identifier_name(variable.name.as_ref())?.strip_prefix('$')
}

/// Declares the type on the property list, moving the variable's leading
/// space ahead of the new type.
pub fn add_property_type<'a>(arena: &'a Arena, list: &mut StmtPropertyList<'a>, type_name: &str) {
    let Some(Node::StmtProperty(property)) = list.props.as_mut().and_then(|props| props.first_mut()) else {
        return;
    };
    let Some(Node::ExprVariable(variable)) = &mut property.var else {
        return;
    };
    let Some(Node::Identifier(identifier)) = &mut variable.name else {
        return;
    };
    let Some(identifier_token) = identifier.identifier_tkn else {
        return;
    };
    let type_token = tokens::with_trivia(
        arena,
        tokens::token(arena, TokenId::T_STRING, type_name),
        identifier_token.free_floating,
    );
    identifier.identifier_tkn = Some(tokens::with_trivia(
        arena,
        identifier_token,
        tokens::whitespace(arena, " "),
    ));
    list.r#type = Some(php_parser::ast::IntoNode::node(
        php_parser::ast::Identifier {
            identifier_tkn: Some(type_token),
            value: type_token.value,
            ..Default::default()
        },
        arena,
    ));
}

fn find_method<'t, 'a>(
    class: &'t StmtClass<'a>,
    method_name: &str,
) -> Option<&'t php_parser::ast::StmtClassMethod<'a>> {
    class.stmts.iter().flatten().find_map(|statement| match statement {
        Node::StmtClassMethod(method)
            if identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case(method_name)) =>
        {
            Some(&**method)
        }
        _ => None,
    })
}

/// The name of a `$this->name` fetch.
fn this_property_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprPropertyFetch(fetch)) = node else {
        return None;
    };
    if !is_this(fetch.var.as_ref()) {
        return None;
    }
    identifier_name(fetch.prop.as_ref())
}

/// The identifier name of a method call, lowercased.
pub fn method_name(expr: &Node<'_>) -> Option<String> {
    let Node::ExprMethodCall(call) = expr else {
        return None;
    };
    Some(identifier_name(call.method.as_ref())?.to_lowercase())
}
