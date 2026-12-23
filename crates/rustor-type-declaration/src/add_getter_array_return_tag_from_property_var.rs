//! Copies the `@var` array type of a property to the `@return` tag of the getter returning it. The getter
//! declares a native `array` return and is a single `return $this->property;`; the property, declared in
//! the class or promoted in its constructor, documents a generic or `[]` array type saying more than
//! `mixed[]`. A useful `@return` is kept; a bare `array`, `mixed` or `iterable` one is replaced.

use std::collections::HashMap;

use php_parser::ast::{Node, StmtClass, StmtClassMethod};
use php_parser::token::Token;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::arraydoc::{set_tag_type, variable_name};
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};

/// Types that say nothing beyond the native `array`, without spaces and lowercased.
const BARE_MIXED_TYPES: [&str; 8] = [
    "mixed[]",
    "array<mixed>",
    "array<int,mixed>",
    "array<mixed,mixed>",
    "never[]",
    "array<never>",
    "array<int,never>",
    "array<mixed,never>",
];

/// Documents array getters from their property's `@var` tag.
#[derive(Default)]
pub struct AddGetterArrayReturnTagFromPropertyVar;

impl AddGetterArrayReturnTagFromPropertyVar {
    pub fn new() -> Self {
        AddGetterArrayReturnTagFromPropertyVar
    }
}

impl Rule for AddGetterArrayReturnTagFromPropertyVar {
    fn name(&self) -> &'static str {
        "add-getter-array-return-tag-from-property-var"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut return_types: HashMap<usize, String> = HashMap::new();
        inspect(root, &mut |node| {
            if let Node::StmtClass(class) = node
                && class.name.is_some()
            {
                for statement in class.stmts.iter().flatten() {
                    if let Node::StmtClassMethod(method) = statement
                        && let Some(var_type) = getter_return_type(class, method)
                    {
                        return_types.insert(std::ptr::from_ref::<StmtClassMethod<'a>>(method) as usize, var_type);
                    }
                }
            }
            true
        });
        if return_types.is_empty() {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node
                && let Some(var_type) = return_types.get(&(std::ptr::from_ref::<StmtClassMethod<'a>>(method) as usize))
            {
                changed |= set_tag_type(
                    context.arena,
                    docblock::method_leading_token_mut(method),
                    "@return",
                    "",
                    var_type,
                );
            }
            true
        });
        changed
    }
}

/// The `@return` type the getter takes from its property, when it lacks a useful one.
fn getter_return_type(class: &StmtClass<'_>, method: &StmtClassMethod<'_>) -> Option<String> {
    if !identifier_name(method.return_type.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("array")) {
        return None;
    }
    if has_useful_return_tag(docblock::method_leading_token(method)) {
        return None;
    }
    let property_name = returned_property_name(method)?;
    let property_carrier = property_doc_carrier(class, property_name)?;
    iterable_var_type(property_carrier)
}

/// Whether the docblock has a `@return` type more precise than a bare array, mixed or iterable.
fn has_useful_return_tag(carrier: Option<&Token<'_>>) -> bool {
    let Some((_, comment)) = docblock::doc_comment(carrier) else {
        return false;
    };
    for line in comment.split('\n') {
        let Some(tag) = docblock::parse_tag_line(line) else {
            continue;
        };
        if tag.name != "@return" {
            continue;
        }
        return !matches!(
            tag.r#type.to_lowercase().as_str(),
            "array" | "mixed" | "iterable" | "mixed[]"
        );
    }
    false
}

/// Reads `return $this->name;` as the only statement.
fn returned_property_name<'a>(method: &StmtClassMethod<'a>) -> Option<&'a str> {
    let Some(Node::StmtStmtList(statement_list)) = &method.stmt else {
        return None;
    };
    let Some([Node::StmtReturn(return_node)]) = statement_list.stmts.as_deref() else {
        return None;
    };
    let Some(Node::ExprPropertyFetch(property_fetch)) = &return_node.expr else {
        return None;
    };
    if variable_name(property_fetch.var.as_ref()) != "$this" {
        return None;
    }
    identifier_name(property_fetch.prop.as_ref())
}

/// The token carrying the docblock of the named property: a property statement of the class, else a
/// constructor-promoted parameter.
fn property_doc_carrier<'a>(class: &StmtClass<'a>, property_name: &str) -> Option<&'a Token<'a>> {
    let variable = format!("${property_name}");
    for statement in class.stmts.iter().flatten() {
        let Node::StmtPropertyList(property_list) = statement else {
            continue;
        };
        for property in property_list.props.iter().flatten() {
            if let Node::StmtProperty(property) = property
                && variable_name(property.var.as_ref()) == variable
            {
                return docblock::property_leading_token(property_list);
            }
        }
    }

    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        if !identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("__construct")) {
            continue;
        }
        for parameter in method.params.iter().flatten() {
            if let Node::Parameter(parameter) = parameter
                && parameter
                    .modifiers
                    .as_ref()
                    .is_some_and(|modifiers| !modifiers.is_empty())
                && variable_name(parameter.var.as_ref()) == variable
            {
                return docblock::parameter_leading_token(parameter);
            }
        }
    }
    None
}

/// The `@var` type when it is a generic or `[]` array carrying more than mixed items, printed with
/// Rector's spacing.
fn iterable_var_type(carrier: &Token<'_>) -> Option<String> {
    let (_, comment) = docblock::doc_comment(Some(carrier))?;
    for line in comment.split('\n') {
        let Some(tag) = docblock::parse_tag_line(line) else {
            continue;
        };
        if tag.name != "@var" {
            continue;
        }
        return normalize_iterable_type(&tag.r#type);
    }
    None
}

fn normalize_iterable_type(type_text: &str) -> Option<String> {
    if type_text.is_empty() || type_text.contains(['{', '}', ':', '\'', '"', '$']) || type_text.starts_with('?') {
        return None;
    }
    if !type_text.ends_with("[]") && !type_text.ends_with('>') {
        return None;
    }
    if has_top_level_operator(type_text) {
        return None;
    }
    let compact: String = type_text.split_whitespace().collect();
    if BARE_MIXED_TYPES.contains(&compact.to_lowercase().as_str()) {
        return None;
    }
    let normalized = around_separator(type_text, ',', ", ");
    Some(around_separator(&normalized, '|', "|"))
}

/// Replaces each separator along with the whitespace around it.
fn around_separator(text: &str, separator: char, replacement: &str) -> String {
    let mut result = String::new();
    let mut skip_whitespace = false;
    for character in text.chars() {
        if character == separator {
            result.truncate(result.trim_end().len());
            result.push_str(replacement);
            skip_whitespace = true;
            continue;
        }
        if skip_whitespace && character.is_whitespace() {
            continue;
        }
        skip_whitespace = false;
        result.push(character);
    }
    result
}

/// Whether a `|` or `&` sits outside brackets, making the type a union or intersection rather than a
/// single array.
fn has_top_level_operator(type_text: &str) -> bool {
    let mut depth = 0;
    for character in type_text.chars() {
        match character {
            '<' | '(' | '[' => depth += 1,
            '>' | ')' | ']' => depth -= 1,
            '|' | '&' if depth == 0 => return true,
            _ => {}
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn getter(property: &str, method_docblock: &str, return_type: &str) -> String {
        format!(
            "<?php\nfinal class SomeClass\n{{\n    {property}\n\n    {method_docblock}public function getNames(): {return_type}\n    {{\n        return $this->names;\n    }}\n}}"
        )
    }

    fn check(source: &str, expected: &str) {
        assert_rule(&AddGetterArrayReturnTagFromPropertyVar::new(), source, expected);
    }

    #[test]
    fn adds_a_return_tag_from_the_property_var_tag() {
        let property = "/**\n     * @var string[]\n     */\n    private array $names = [];";
        check(
            &getter(property, "", "array"),
            &getter(property, "/**\n     * @return string[]\n     */\n    ", "array"),
        );
    }

    #[test]
    fn overrides_a_bare_array_return_tag_and_keeps_the_key_type() {
        let property = "/**\n     * @var array<int,string>\n     */\n    private array $names = [];";
        check(
            &getter(property, "/**\n     * @return array\n     */\n    ", "array"),
            &getter(
                property,
                "/**\n     * @return array<int, string>\n     */\n    ",
                "array",
            ),
        );
    }

    #[test]
    fn reads_a_promoted_property() {
        check(
            "<?php
class SomeClass
{
    public function __construct(
        /** @var array<string, array<int, class-string<Metric>>> */
        protected array $names,
    ) {
    }

    public function getNames(): array
    {
        return $this->names;
    }
}",
            "<?php
class SomeClass
{
    public function __construct(
        /** @var array<string, array<int, class-string<Metric>>> */
        protected array $names,
    ) {
    }

    /**
     * @return array<string, array<int, class-string<Metric>>>
     */
    public function getNames(): array
    {
        return $this->names;
    }
}",
        );
    }

    #[test]
    fn skips_a_getter_without_array_return_type() {
        let source = getter(
            "/**\n     * @var string[]\n     */\n    private array $names = [];",
            "",
            "iterable",
        );
        check(&source, &source);
    }

    #[test]
    fn skips_a_property_without_var_tag() {
        let source = getter("private array $names = [];", "", "array");
        check(&source, &source);
    }

    #[test]
    fn skips_a_mixed_array_var_tag() {
        let source = getter("/** @var mixed[] */\n    private array $names = [];", "", "array");
        check(&source, &source);
    }

    #[test]
    fn skips_a_nullable_union_var_tag() {
        let source = getter(
            "/** @var string[]|null */\n    private ?array $names = [];",
            "",
            "array",
        );
        check(&source, &source);
    }

    #[test]
    fn keeps_a_useful_return_tag() {
        let source = getter(
            "/** @var string[] */\n    private array $names = [];",
            "/**\n     * @return list<string>\n     */\n    ",
            "array",
        );
        check(&source, &source);
    }
}
