//! Reads form builder calls, their types and options, and builds the strings and class references they take.

use php_parser::ast::{
    Arena, ExprArray, ExprArrayItem, ExprClassConstFetch, ExprMethodCall, IntoNode, Node, ScalarString,
};
use php_parser::token::TokenId;
use php_parser::visitor::nsresolver::resolved_name;

use super::argumentvalue::{positional_argument, positional_argument_mut};
use super::instance::is_instance_of;
use crate::rule::internal::callarg::string_value;
use crate::rule::internal::nodeutil::{self, fully_qualified_name, identifier_name, move_leading_trivia};
use crate::rule::internal::nodewalk::leading_token;
use crate::rule::internal::objecttype::{Resolver, Scope};
use crate::rule::internal::tokens;

const COLLECTION_TYPE_CLASS: &str = "Symfony\\Component\\Form\\Extension\\Core\\Type\\CollectionType";

/// The Symfony 2 form type names with their classes.
const CORE_FORM_TYPES: &[(&str, &str)] = &[
    ("form", "Symfony\\Component\\Form\\Extension\\Core\\Type\\FormType"),
    (
        "birthday",
        "Symfony\\Component\\Form\\Extension\\Core\\Type\\BirthdayType",
    ),
    (
        "checkbox",
        "Symfony\\Component\\Form\\Extension\\Core\\Type\\CheckboxType",
    ),
    ("collection", COLLECTION_TYPE_CLASS),
    (
        "country",
        "Symfony\\Component\\Form\\Extension\\Core\\Type\\CountryType",
    ),
    (
        "currency",
        "Symfony\\Component\\Form\\Extension\\Core\\Type\\CurrencyType",
    ),
    ("date", "Symfony\\Component\\Form\\Extension\\Core\\Type\\DateType"),
    (
        "datetime",
        "Symfony\\Component\\Form\\Extension\\Core\\Type\\DatetimeType",
    ),
    ("email", "Symfony\\Component\\Form\\Extension\\Core\\Type\\EmailType"),
    ("file", "Symfony\\Component\\Form\\Extension\\Core\\Type\\FileType"),
    ("hidden", "Symfony\\Component\\Form\\Extension\\Core\\Type\\HiddenType"),
    (
        "integer",
        "Symfony\\Component\\Form\\Extension\\Core\\Type\\IntegerType",
    ),
    (
        "language",
        "Symfony\\Component\\Form\\Extension\\Core\\Type\\LanguageType",
    ),
    ("locale", "Symfony\\Component\\Form\\Extension\\Core\\Type\\LocaleType"),
    ("money", "Symfony\\Component\\Form\\Extension\\Core\\Type\\MoneyType"),
    ("number", "Symfony\\Component\\Form\\Extension\\Core\\Type\\NumberType"),
    (
        "password",
        "Symfony\\Component\\Form\\Extension\\Core\\Type\\PasswordType",
    ),
    (
        "percent",
        "Symfony\\Component\\Form\\Extension\\Core\\Type\\PercentType",
    ),
    ("radio", "Symfony\\Component\\Form\\Extension\\Core\\Type\\RadioType"),
    ("range", "Symfony\\Component\\Form\\Extension\\Core\\Type\\RangeType"),
    (
        "repeated",
        "Symfony\\Component\\Form\\Extension\\Core\\Type\\RepeatedType",
    ),
    ("search", "Symfony\\Component\\Form\\Extension\\Core\\Type\\SearchType"),
    (
        "textarea",
        "Symfony\\Component\\Form\\Extension\\Core\\Type\\TextareaType",
    ),
    ("text", "Symfony\\Component\\Form\\Extension\\Core\\Type\\TextType"),
    ("time", "Symfony\\Component\\Form\\Extension\\Core\\Type\\TimeType"),
    (
        "timezone",
        "Symfony\\Component\\Form\\Extension\\Core\\Type\\TimezoneType",
    ),
    ("url", "Symfony\\Component\\Form\\Extension\\Core\\Type\\UrlType"),
    ("button", "Symfony\\Component\\Form\\Extension\\Core\\Type\\ButtonType"),
    ("submit", "Symfony\\Component\\Form\\Extension\\Core\\Type\\SubmitType"),
    ("reset", "Symfony\\Component\\Form\\Extension\\Core\\Type\\ResetType"),
    ("entity", "Symfony\\Bridge\\Doctrine\\Form\\Type\\EntityType"),
    ("choice", "Symfony\\Component\\Form\\Extension\\Core\\Type\\ChoiceType"),
];

/// The class of a core form type name, `form.type.` prefix allowed. Custom types are aliased in the container,
/// which is not read, so they stay unknown.
pub fn form_type_class(name: &str) -> Option<&'static str> {
    let name = name.strip_prefix("form.type.").unwrap_or(name);
    CORE_FORM_TYPES
        .iter()
        .find(|(type_name, _)| *type_name == name)
        .map(|(_, class)| *class)
}

/// Whether a `->add($name, $type, ...)` call is made on a proven form builder or form.
pub fn is_form_add_call<'t, 'a>(
    call: &ExprMethodCall<'_>,
    resolver: &Resolver<'t, 'a, '_>,
    scope: &Scope<'t, 'a>,
) -> bool {
    if !identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("add")) {
        return false;
    }
    if positional_argument(call.args.as_deref().unwrap_or_default(), 1).is_none() {
        return false;
    }
    call.var.as_ref().is_some_and(|receiver| {
        is_instance_of(
            resolver,
            receiver,
            scope,
            &[
                "Symfony\\Component\\Form\\FormBuilderInterface",
                "Symfony\\Component\\Form\\FormInterface",
            ],
        )
    })
}

/// The literal options array a form call passes third.
pub fn options_array<'t, 'a>(call: &'t ExprMethodCall<'a>) -> Option<&'t ExprArray<'a>> {
    match positional_argument(call.args.as_deref().unwrap_or_default(), 2)?
        .expr
        .as_ref()?
    {
        Node::ExprArray(array) => Some(array),
        _ => None,
    }
}

/// Like [`options_array`], with an array the caller may change.
pub fn options_array_mut<'t, 'a>(call: &'t mut ExprMethodCall<'a>) -> Option<&'t mut ExprArray<'a>> {
    match positional_argument_mut(call.args.as_deref_mut().unwrap_or_default(), 2)?
        .expr
        .as_mut()?
    {
        Node::ExprArray(array) => Some(array),
        _ => None,
    }
}

/// Whether a form call's type is `CollectionType::class` or the 'collection' name.
pub fn is_collection_type(call: &ExprMethodCall<'_>) -> bool {
    let Some(expr) =
        positional_argument(call.args.as_deref().unwrap_or_default(), 1).and_then(|argument| argument.expr.as_ref())
    else {
        return false;
    };
    if let Some(value) = string_value(expr) {
        return value == b"collection";
    }
    let Node::ExprClassConstFetch(fetch) = expr else {
        return false;
    };
    let resolved = fetch.class.as_ref().and_then(resolved_name).unwrap_or_default();
    identifier_name(fetch.r#const.as_ref()).is_some_and(|constant| constant.eq_ignore_ascii_case("class"))
        && resolved
            .strip_prefix('\\')
            .unwrap_or(resolved)
            .eq_ignore_ascii_case(COLLECTION_TYPE_CLASS)
}

/// The string key of an array item.
pub fn array_item_key<'t, 'a>(item: &'t Node<'a>) -> Option<(&'t ExprArrayItem<'a>, String)> {
    let Node::ExprArrayItem(array_item) = item else {
        return None;
    };
    let key = string_value(array_item.key.as_ref()?)?;
    Some((array_item, String::from_utf8(key).ok()?))
}

/// Builds `\Fully\Qualified::class` standing in for replaced.
pub fn class_reference<'a>(arena: &'a Arena, class: &str, replaced: Option<&Node<'a>>) -> Node<'a> {
    let trivia = replaced
        .and_then(leading_token)
        .and_then(|leading| leading.free_floating);
    ExprClassConstFetch {
        class: Some(fully_qualified_name(arena, class, trivia)),
        double_colon_tkn: Some(tokens::token(arena, TokenId::T_PAAMAYIM_NEKUDOTAYIM, "::")),
        r#const: Some(nodeutil::identifier(arena, TokenId::T_CLASS, "class")),
        ..Default::default()
    }
    .node(arena)
}

/// Builds a '...' string literal.
pub fn single_quoted_string<'a>(arena: &'a Arena, value: &str) -> Node<'a> {
    let raw = format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'"));
    let token = tokens::token(arena, TokenId::T_CONSTANT_ENCAPSED_STRING, &raw);
    ScalarString {
        string_tkn: Some(token),
        value: token.value,
        ..Default::default()
    }
    .node(arena)
}

/// Replaces an array item's key with a fresh '...' string, keeping the trivia before the old key.
pub fn rename_key<'a>(arena: &'a Arena, item: &mut ExprArrayItem<'a>, key: &str) {
    let mut renamed = single_quoted_string(arena, key);
    if let Some(old) = item.key.as_ref() {
        move_leading_trivia(arena, old, &mut renamed);
    }
    item.key = Some(renamed);
}
