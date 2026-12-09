//! Tells a Doctrine-mapped class or property, whose values Doctrine hydrates
//! through reflection rather than through the class's own code.

use std::collections::HashMap;

use php_parser::ast::{
    Arena, Argument, ExprFunctionCall, ExprMethodCall, ExprNew, IntoNode, Node, StmtClass, Vec as ArenaVec,
};
use php_parser::token::{Token, TokenId};

use super::callarg::positional_arguments;
use super::funccall::single_name_part;
use super::nodeutil::{fully_qualified_name, identifier, identifier_name, text};
use super::nodewalk::{comment_text, inspect_mut, leading_token, set_leading_trivia, token_comments};
use super::objecttype::{Resolver, Scope};
use super::precedence;
use super::tokens;

mod class_like;
mod collection_types;
mod column_collector;
mod configuration;
mod doc_type;
mod mapping;
mod narrow_collection;
mod property;
mod signature;
mod sort_direction;
mod type_node;

pub use class_like::{
    each_method, each_method_mut, is_doc_class, is_doc_class_spelled, is_doc_collection, set_parameter_type,
};
pub use collection_types::{CollectionTypes, CollectionValue};
pub use column_collector::ColumnCollector;
pub use configuration::remove_configuration_calls;
pub use doc_type::{
    DocTag, DocType, DocTypeKind, doc_comment, rewrite_doc_comment, rewrite_doc_tags, split_type, tag_type,
    unwrap_parentheses, var_tag_type,
};
pub use mapping::{
    COLUMN_CLASS, ENTITY_LIKE_CLASSES, MANY_TO_ONE_CLASS, Mapping, ONE_TO_ONE_CLASS, TO_MANY_CLASSES, annotation_value,
    attribute, column_type, doc_annotation, has_index_by, has_mapping_annotation, is_attribute, is_entity_like,
    is_nullable_column, is_one_of, is_to_many, keyed_generic_collection, named_argument, qualified_generic_collection,
};
pub use narrow_collection::narrow_collection_union;
pub use property::{
    DeclaredProperty, TypeableProperty, add_property_type, can_type_as_collection, find_property, remove_default,
    set_collection_type, typeable_properties, writes_only_collections,
};
pub use signature::{property_locked, return_locked, signature_locked};
pub use sort_direction::{sort_direction_case, sort_direction_fetch};
pub use type_node::{is_identifier_type, is_name, is_null_type, keep_union_members, name_of};

const MAPPING_MARKERS: [&str; 3] = ["Entity", "MappedSuperclass", "Embeddable"];

/// Whether the class is mapped by an attribute, a docblock annotation or a
/// static `loadMetadata()` method.
pub fn is_mapped(class: &StmtClass<'_>) -> bool {
    has_attribute(class.attr_groups.as_deref(), &MAPPING_MARKERS)
        || class.class_tkn.is_some_and(|class_tkn| {
            class_tkn
                .free_floating
                .unwrap_or_default()
                .iter()
                .any(|token| has_annotation(text(token.value), &MAPPING_MARKERS))
        })
        || class.stmts.iter().flatten().any(|statement| {
            matches!(statement, Node::StmtClassMethod(method) if identifier_name(method.name.as_ref()) == Some("loadMetadata"))
        })
}

/// Whether an attribute of the groups is named, by its last name part, one of
/// the markers.
pub fn has_attribute(attr_groups: Option<&[Node<'_>]>, markers: &[&str]) -> bool {
    attr_groups.unwrap_or_default().iter().any(|group| {
        let Node::AttributeGroup(group) = group else {
            return false;
        };
        group.attrs.iter().flatten().any(
            |attribute| matches!(attribute, Node::Attribute(attribute) if markers.contains(&last_name_part(attribute.name.as_ref()))),
        )
    })
}

/// Whether the text holds `@(?:[A-Za-z_][A-Za-z0-9_]*\\)*(?:marker)\b` for one
/// of the markers: an annotation with or without a namespace prefix.
pub fn has_annotation(text: &str, markers: &[&str]) -> bool {
    let bytes = text.as_bytes();
    let is_word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    text.match_indices('@').any(|(at, _)| {
        let mut position = at + 1;
        loop {
            let rest = &text[position..];
            if markers.iter().any(|marker| {
                rest.starts_with(marker) && !bytes.get(position + marker.len()).is_some_and(|&next| is_word(next))
            }) {
                return true;
            }
            // consume a `Segment\` namespace prefix
            if !bytes
                .get(position)
                .is_some_and(|&first| first.is_ascii_alphabetic() || first == b'_')
            {
                return false;
            }
            let mut end = position + 1;
            while bytes.get(end).is_some_and(|&byte| is_word(byte)) {
                end += 1;
            }
            if bytes.get(end) != Some(&b'\\') {
                return false;
            }
            position = end + 1;
        }
    })
}

/// The final segment of a name node, or empty for anything else.
pub fn last_name_part<'a>(node: Option<&Node<'a>>) -> &'a str {
    let parts = match node {
        Some(Node::Name(name)) => name.parts.as_deref(),
        Some(Node::NameFullyQualified(name)) => name.parts.as_deref(),
        Some(Node::NameRelative(name)) => name.parts.as_deref(),
        _ => None,
    };
    match parts.unwrap_or_default().last() {
        Some(Node::NamePart(part)) => text(part.value),
        _ => "",
    }
}

/// The Collection interface every Doctrine collection implements.
pub const COLLECTION_CLASS: &str = "Doctrine\\Common\\Collections\\Collection";
pub const ARRAY_COLLECTION_CLASS: &str = "Doctrine\\Common\\Collections\\ArrayCollection";
pub const ABSTRACT_QUERY_CLASS: &str = "Doctrine\\ORM\\AbstractQuery";
pub const QUERY_BUILDER_CLASS: &str = "Doctrine\\ORM\\QueryBuilder";
pub const ITERABLE_RESULT_CLASS: &str = "Doctrine\\ORM\\Internal\\Hydration\\IterableResult";
pub const CRITERIA_CLASS: &str = "Doctrine\\Common\\Collections\\Criteria";
pub const QUERY_EXPR_CLASS: &str = "Doctrine\\ORM\\Query\\Expr";
pub const QUERY_ORDER_BY_CLASS: &str = "Doctrine\\ORM\\Query\\Expr\\OrderBy";
pub const QUERY_PARAMETER_CLASS: &str = "Doctrine\\ORM\\Query\\Parameter";
pub const DBAL_QUERY_BUILDER_CLASS: &str = "Doctrine\\DBAL\\Query\\QueryBuilder";
pub const DBAL_CONNECTION_CLASS: &str = "Doctrine\\DBAL\\Connection";
pub const DBAL_STATEMENT_CLASS: &str = "Doctrine\\DBAL\\Statement";
pub const CONFIGURATION_CLASS: &str = "Doctrine\\ORM\\Configuration";
pub const ENTITY_REPOSITORY_CLASS: &str = "Doctrine\\ORM\\EntityRepository";
pub const ENTITY_MANAGER_INTERFACE_CLASS: &str = "Doctrine\\ORM\\EntityManagerInterface";

/// Vendor Doctrine classes extending or implementing another one a rule targets, lowercased, with every such
/// supertype: vendor/ is never scanned, so the project registry does not see them.
const KNOWN_SUPERTYPES: [(&str, &str); 10] = [
    ("doctrine\\common\\collections\\arraycollection", COLLECTION_CLASS),
    (
        "doctrine\\common\\collections\\abstractlazycollection",
        COLLECTION_CLASS,
    ),
    ("doctrine\\orm\\persistentcollection", COLLECTION_CLASS),
    ("doctrine\\odm\\mongodb\\persistentcollection", COLLECTION_CLASS),
    ("doctrine\\orm\\query", ABSTRACT_QUERY_CLASS),
    ("doctrine\\orm\\nativequery", ABSTRACT_QUERY_CLASS),
    ("doctrine\\orm\\entitymanager", ENTITY_MANAGER_INTERFACE_CLASS),
    (
        "doctrine\\orm\\decorator\\entitymanagerdecorator",
        ENTITY_MANAGER_INTERFACE_CLASS,
    ),
    (
        "doctrine\\bundle\\doctrinebundle\\repository\\serviceentityrepository",
        ENTITY_REPOSITORY_CLASS,
    ),
    (
        "doctrine\\bundle\\doctrinebundle\\repository\\lazyserviceentityrepository",
        ENTITY_REPOSITORY_CLASS,
    ),
];

/// The Criteria methods returning the criteria itself, lowercased.
const CRITERIA_FLUENT_METHODS: [&str; 6] = [
    "where",
    "andwhere",
    "orwhere",
    "orderby",
    "setfirstresult",
    "setmaxresults",
];

/// Whether name is target or proven to extend or implement it, through the project's classes or Doctrine's own
/// hierarchy.
pub fn is_subtype(resolver: &Resolver<'_, '_, '_>, name: &str, target: &str) -> bool {
    resolver.is_subtype(name, target)
        || KNOWN_SUPERTYPES
            .iter()
            .any(|(known, supertype)| supertype.eq_ignore_ascii_case(target) && resolver.is_subtype(name, known))
}

/// Whether names is not empty and every one is a subtype of target.
pub fn all_subtypes(resolver: &Resolver<'_, '_, '_>, names: &[String], target: &str) -> bool {
    !names.is_empty() && names.iter().all(|name| is_subtype(resolver, name, target))
}

/// Whether expr is proven an instance of target: a typed parameter or property, `new`, a single assignment, or a
/// `$this->method()` declaring a non-nullable return type.
pub fn is_instance<'t, 'a>(
    resolver: &Resolver<'t, 'a, '_>,
    expr: &Node<'_>,
    scope: &Scope<'t, 'a>,
    target: &str,
) -> bool {
    if let Some(names) = resolver.object_types(expr, scope) {
        return all_subtypes(resolver, &names, target);
    }
    resolver
        .nullable_object_type(expr, scope)
        .is_some_and(|(name, nullable)| !nullable && is_subtype(resolver, &name, target))
}

/// Proves expr a Criteria: a proven instance, `Criteria::create()`, or a chain
/// of fluent calls on one.
pub fn is_criteria<'t, 'a>(resolver: &Resolver<'t, 'a, '_>, expr: &Node<'_>, scope: &Scope<'t, 'a>) -> bool {
    if is_instance(resolver, expr, scope, CRITERIA_CLASS) {
        return true;
    }
    match expr {
        Node::ExprStaticCall(call) => {
            identifier_name(call.call.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("create"))
                && call
                    .class
                    .as_ref()
                    .and_then(|class| resolver.class_types(class, scope))
                    .is_some_and(|names| all_subtypes(resolver, &names, CRITERIA_CLASS))
        }
        Node::ExprMethodCall(call) => {
            identifier_name(call.method.as_ref())
                .is_some_and(|name| CRITERIA_FLUENT_METHODS.contains(&name.to_lowercase().as_str()))
                && call.var.as_ref().is_some_and(|var| is_criteria(resolver, var, scope))
        }
        _ => false,
    }
}

/// The name a method call spells, when it is an identifier.
pub fn method_name<'a>(call: &ExprMethodCall<'a>) -> Option<&'a str> {
    identifier_name(call.method.as_ref())
}

/// Whether a method call names one of methods, in any casing.
pub fn is_method(call: &ExprMethodCall<'_>, methods: &[&str]) -> bool {
    method_name(call).is_some_and(|name| methods.iter().any(|method| name.eq_ignore_ascii_case(method)))
}

/// Changes the name a method call spells.
pub fn rename_method<'a>(arena: &'a Arena, call: &mut ExprMethodCall<'a>, name: &str) {
    let Some(Node::Identifier(identifier)) = call.method.as_mut() else {
        return;
    };
    let value: &'a str = arena.alloc_str(name);
    identifier.value = Some(value.as_bytes());
    if let Some(token) = identifier.identifier_tkn {
        identifier.identifier_tkn = Some(tokens::with_value(arena, token, name));
    }
}

/// Renames the method calls at the addresses to their new names.
pub fn rename_method_calls<'a>(arena: &'a Arena, root: &mut Node<'a>, renamed: &HashMap<usize, &str>) {
    if renamed.is_empty() {
        return;
    }
    inspect_mut(root, &mut |node| {
        let address = node_address(node);
        if let Node::ExprMethodCall(call) = node
            && let Some(name) = renamed.get(&address)
        {
            rename_method(arena, call, name);
        }
        true
    });
}

/// Empties a call's argument list.
pub fn remove_arguments(call: &mut ExprMethodCall<'_>) {
    call.args = None;
    call.separator_tkns = None;
}

/// The address identifying a node while the tree is not changed.
pub fn node_address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

/// A call's arguments, unless it is a first-class callable `name(...)` or one of them is not a plain argument.
pub fn arguments<'t, 'a>(arguments: Option<&'t [Node<'a>]>) -> Option<std::vec::Vec<&'t Argument<'a>>> {
    arguments
        .unwrap_or_default()
        .iter()
        .map(|argument| match argument {
            Node::Argument(argument) if argument.expr.is_some() => Some(&**argument),
            _ => None,
        })
        .collect()
}

/// The node as a call to the named global function with only plain positional arguments.
pub fn function_call<'t, 'a>(
    node: &'t Node<'a>,
    name: &str,
) -> Option<(&'t ExprFunctionCall<'a>, std::vec::Vec<&'t Argument<'a>>)> {
    let Node::ExprFunctionCall(call) = node else {
        return None;
    };
    let part = single_name_part(call.function.as_ref())?;
    if !text(part.value).eq_ignore_ascii_case(name) {
        return None;
    }
    let arguments = positional_arguments(call.args.as_deref().unwrap_or_default())?;
    Some((call, arguments))
}

/// Builds `new \Doctrine\Common\Collections\ArrayCollection(expr)`, taking over the leading trivia of expr.
pub fn new_array_collection<'a>(arena: &'a Arena, mut expr: Node<'a>) -> Node<'a> {
    let trivia = leading_token(&expr).and_then(|token| token.free_floating);
    if trivia.is_some() {
        set_leading_trivia(arena, &mut expr, None);
    }
    let mut arguments = ArenaVec::new_in(arena);
    arguments.push(
        Argument {
            expr: Some(expr),
            ..Default::default()
        }
        .node(arena),
    );
    ExprNew {
        new_tkn: Some(tokens::with_trivia(
            arena,
            tokens::token(arena, TokenId::T_NEW, "new"),
            trivia,
        )),
        class: Some(fully_qualified_name(
            arena,
            ARRAY_COLLECTION_CLASS,
            tokens::whitespace(arena, " "),
        )),
        open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
        args: Some(arguments),
        close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
        ..Default::default()
    }
    .node(arena)
}

/// Builds `receiver->name(arguments)`, keeping the argument nodes and separators as given; the receiver keeps its
/// leading trivia.
pub fn new_method_call<'a>(
    arena: &'a Arena,
    receiver: Node<'a>,
    name: &str,
    arguments: Option<ArenaVec<'a, Node<'a>>>,
    separators: Option<ArenaVec<'a, &'a Token<'a>>>,
) -> Node<'a> {
    let receiver = if is_dereferenceable(&receiver) {
        receiver
    } else {
        precedence::wrap(arena, receiver)
    };
    ExprMethodCall {
        var: Some(receiver),
        object_operator_tkn: Some(tokens::token(arena, TokenId::T_OBJECT_OPERATOR, "->")),
        method: Some(identifier(arena, TokenId::T_STRING, name)),
        open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
        args: arguments,
        separator_tkns: separators,
        close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
        ..Default::default()
    }
    .node(arena)
}

/// Builds `receiver->name(expressions)`, the expressions separated by `, ` and stripped of their leading
/// whitespace.
pub fn method_call<'a>(
    arena: &'a Arena,
    receiver: Node<'a>,
    name: &str,
    expressions: std::vec::Vec<Node<'a>>,
) -> Node<'a> {
    let mut arguments = ArenaVec::new_in(arena);
    let mut separators = ArenaVec::new_in(arena);
    for (index, mut expression) in expressions.into_iter().enumerate() {
        let trivia = if index > 0 {
            separators.push(tokens::char_token(arena, b','));
            tokens::whitespace(arena, " ")
        } else {
            None
        };
        set_leading_trivia(arena, &mut expression, trivia);
        arguments.push(
            Argument {
                expr: Some(expression),
                ..Default::default()
            }
            .node(arena),
        );
    }
    let separators = (!separators.is_empty()).then_some(separators);
    new_method_call(arena, receiver, name, Some(arguments), separators)
}

/// Whether replacing node by kept, which takes over node's leading trivia, loses a comment.
pub fn drops_comment(node: &Node<'_>, kept: &Node<'_>) -> bool {
    let kept_text = comment_text(kept);
    let leading_comments = token_comments(leading_token(kept));
    let kept_comments = kept_text.strip_prefix(&leading_comments).unwrap_or(&kept_text);
    comment_text(node) != token_comments(leading_token(node)) + kept_comments
}

fn is_dereferenceable(expr: &Node<'_>) -> bool {
    matches!(
        expr,
        Node::ExprVariable(_)
            | Node::ExprPropertyFetch(_)
            | Node::ExprNullsafePropertyFetch(_)
            | Node::ExprStaticPropertyFetch(_)
            | Node::ExprMethodCall(_)
            | Node::ExprNullsafeMethodCall(_)
            | Node::ExprStaticCall(_)
            | Node::ExprFunctionCall(_)
            | Node::ExprArrayDimFetch(_)
            | Node::ExprBrackets(_)
    )
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Node;

    use super::{has_annotation, is_mapped};
    use crate::testing::with_root;

    fn class_is_mapped(source: &str) -> bool {
        with_root(source, |_, root| {
            let Node::Root(file) = root else {
                panic!("root node");
            };
            match file.stmts.as_deref() {
                Some([Node::StmtClass(class)]) => is_mapped(class),
                _ => panic!("one class"),
            }
        })
    }

    #[test]
    fn detects_mapped_classes() {
        assert!(class_is_mapped("<?php\n#[ORM\\Entity]\nclass Product\n{\n}"));
        assert!(class_is_mapped("<?php\n#[Entity]\nclass Product\n{\n}"));
        assert!(class_is_mapped(
            "<?php\n/**\n * @ORM\\Entity\n */\nclass Customer\n{\n}"
        ));
        assert!(class_is_mapped(
            "<?php\n#[ORM\\MappedSuperclass]\nclass BaseEntity\n{\n}"
        ));
        assert!(class_is_mapped("<?php\n/** @Embeddable */\nclass Money\n{\n}"));
        assert!(class_is_mapped(
            "<?php\nclass Legacy\n{\n    public static function loadMetadata($metadata)\n    {\n    }\n}"
        ));
        assert!(!class_is_mapped(
            "<?php\nclass PlainService\n{\n    public function run()\n    {\n    }\n}"
        ));
        assert!(!class_is_mapped(
            "<?php\n#[Route(\"/home\")]\nclass HomeController\n{\n}"
        ));
    }

    #[test]
    fn matches_annotations() {
        let markers = ["Column", "Id"];
        assert!(has_annotation("/** @Column(type=\"string\") */", &markers));
        assert!(has_annotation("/** @ORM\\Column */", &markers));
        assert!(has_annotation("/** @Doctrine\\ORM\\Mapping\\Id */", &markers));
        assert!(has_annotation("/** @IdFoo\\Column */", &markers));
        assert!(!has_annotation("/** @Columns */", &markers));
        assert!(!has_annotation("/** @var int */", &markers));
    }
}
