//! Turns a class extending Spatie\Enum\Enum into a native enum - port of
//! Rector's SpatieEnumClassToEnumRector. Each `@method static self name()` tag
//! becomes a case named in upper case, or upper snake case when configured with
//! toUpperSnakeCase; its value comes from the `values()` map, else the method
//! name. It requires PHP 8.1+. A class whose body holds anything but a literal
//! `values()` map is declined.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, ExprArray, Node, StmtClass, StmtClassMethod, Vec};
use php_parser::version::Version;
use serde_json::Value;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::carboncall;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::tokens::{self, Trivia};
use rustor_base::rule::internal::{docblock, enumclass, funccall, nodewalk};

const ENUM_BASE: &str = "Spatie\\Enum\\Enum";

/// Turns Spatie enum classes into native enums.
#[derive(Default)]
pub struct SpatieEnumClassToEnum {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
    to_upper_snake_case: bool,
}

/// A `values()` map entry: an int written as digits, or a string.
enum CaseValue {
    Int(String),
    String(String),
}

impl SpatieEnumClassToEnum {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        SpatieEnumClassToEnum {
            php_version: Some(php_version),
            ..Self::default()
        }
    }

    /// Also converts a non-final class the project-wide registry proves
    /// nothing extends.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        SpatieEnumClassToEnum {
            php_version,
            class_registry: Some(class_registry),
            ..Self::default()
        }
    }

    /// Reads the toUpperSnakeCase flag.
    pub fn configure(&mut self, configuration: &str) -> Result<(), String> {
        let options: Value = serde_json::from_str(configuration).map_err(|error| error.to_string())?;
        self.to_upper_snake_case = match options.get("toUpperSnakeCase") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(flag)) => *flag,
            Some(other) => return Err(format!("toUpperSnakeCase must be a bool, got {other}")),
        };
        Ok(())
    }

    /// Upper-cases the method name, splitting words first when configured:
    /// `needsReview` becomes NEEDS_REVIEW and `isV2` IS_V_2.
    fn case_name(&self, method_name: &str) -> String {
        if !self.to_upper_snake_case {
            return method_name.to_uppercase();
        }
        let characters: std::vec::Vec<char> = method_name.chars().collect();
        let mut split = String::new();
        for (index, &character) in characters.iter().enumerate() {
            if index > 0 {
                let previous = characters[index - 1];
                let next_is_lower = characters.get(index + 1).is_some_and(char::is_ascii_lowercase);
                if (previous.is_ascii_uppercase() && character.is_ascii_uppercase() && next_is_lower)
                    || (!previous.is_ascii_uppercase() && character.is_ascii_uppercase())
                    || (previous.is_ascii_alphabetic() && !character.is_ascii_alphabetic())
                {
                    split.push('_');
                }
            }
            split.push(character);
        }
        let mut name = split.to_uppercase();
        while name.contains("__") {
            name = name.replace("__", "_");
        }
        name
    }

    fn to_enum<'a>(
        &self,
        arena: &'a Arena,
        class: &mut StmtClass<'a>,
        leading: Trivia<'a>,
        indent: &str,
    ) -> Option<Node<'a>> {
        let method_names = method_tags(leading)?;
        let mapping = values_mapping(class.stmts.as_deref().unwrap_or_default())?;

        let mut scalar_type = "";
        let mut values = std::vec::Vec::new();
        for method_name in &method_names {
            let (value_type, value) = match mapping.get(method_name.as_str()) {
                Some(CaseValue::Int(digits)) => ("int", enumclass::int_literal(arena, digits)),
                Some(CaseValue::String(text)) => ("string", carboncall::string(arena, text)),
                None => ("string", carboncall::string(arena, method_name)),
            };
            if !scalar_type.is_empty() && value_type != scalar_type {
                return None;
            }
            scalar_type = value_type;
            values.push(value);
        }

        let mut cases = Vec::new_in(arena);
        for (method_name, value) in method_names.iter().zip(values) {
            let case_leading = tokens::whitespace(arena, &format!("\n{indent}    "));
            cases.push(enumclass::case(
                arena,
                &self.case_name(method_name),
                value,
                case_leading,
            ));
        }

        if let Some(closing) = class.close_curly_bracket_tkn
            && !trivia_text(closing.free_floating).contains('\n')
        {
            let trivia = tokens::whitespace(arena, &format!("\n{indent}"));
            class.close_curly_bracket_tkn = Some(tokens::with_trivia(arena, closing, trivia));
        }
        Some(enumclass::from_class(arena, class, leading, scalar_type, cases))
    }
}

impl Rule for SpatieEnumClassToEnum {
    fn name(&self) -> &'static str {
        "spatie-enum-class-to-enum"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["@method"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 1)))
        {
            return false;
        }
        let file_registry;
        let class_registry = match self.class_registry.as_deref() {
            Some(class_registry) => class_registry,
            None => {
                let mut registry = Registry::new();
                registry.collect(root);
                file_registry = registry;
                &file_registry
            }
        };
        let arena = context.arena;
        let mut changed = false;
        nodewalk::replace(root, &mut |node| {
            let leading = nodewalk::leading_token(node).and_then(|leading| leading.free_floating);
            let indent = nodewalk::indentation(node);
            let Node::StmtClass(class) = node else {
                return None;
            };
            if !enumclass::convertible(class, ENUM_BASE, class_registry)
                || class
                    .implements
                    .as_deref()
                    .is_some_and(|interfaces| !interfaces.is_empty())
            {
                return None;
            }
            let replaced = self.to_enum(arena, class, leading, &indent);
            changed |= replaced.is_some();
            replaced
        });
        changed
    }
}

/// The case names of the `@method static self name()` tags; any other @method
/// tag declines the class.
fn method_tags(leading: Trivia<'_>) -> Option<std::vec::Vec<String>> {
    let free_floating = leading?;
    let comment = text(free_floating[docblock::comment_index(free_floating)?].value);
    let mut names = std::vec::Vec::new();
    for tag in method_tag_texts(comment) {
        let signature = tag.trim();
        let signature = signature.strip_suffix("*/").unwrap_or(signature);
        names.push(static_self_name(signature)?.to_string());
    }
    (!names.is_empty()).then_some(names)
}

/// The rest of the line after each `@method` word.
fn method_tag_texts(comment: &str) -> std::vec::Vec<&str> {
    let mut texts = std::vec::Vec::new();
    let mut rest = comment;
    while let Some(start) = rest.find("@method") {
        let after = &rest[start + "@method".len()..];
        if after.chars().next().is_some_and(is_word) {
            rest = after;
            continue;
        }
        let end = after.find('\n').unwrap_or(after.len());
        texts.push(&after[..end]);
        rest = &after[end..];
    }
    texts
}

/// The method name of `static <type> name()`.
fn static_self_name(signature: &str) -> Option<&str> {
    let rest = signature.trim_start_matches(is_space).strip_prefix("static")?;
    let rest = strip_spaces(rest)?;
    let rest = rest.strip_prefix('\\').unwrap_or(rest);
    if !rest.starts_with(|character: char| character.is_ascii_alphabetic() || character == '_') {
        return None;
    }
    let rest = rest.trim_start_matches(|character: char| is_word(character) || character == '\\');
    let rest = strip_spaces(rest)?;
    if !rest.starts_with(|character: char| character.is_ascii_alphabetic() || character == '_') {
        return None;
    }
    let name_end = rest.find(|character: char| !is_word(character)).unwrap_or(rest.len());
    let (name, rest) = rest.split_at(name_end);
    let rest = rest.strip_prefix('(')?.trim_start_matches(is_space).strip_prefix(')')?;
    rest.trim_start_matches(is_space).is_empty().then_some(name)
}

/// The text after at least one whitespace character.
fn strip_spaces(text: &str) -> Option<&str> {
    let rest = text.trim_start_matches(is_space);
    (rest.len() < text.len()).then_some(rest)
}

fn is_space(character: char) -> bool {
    matches!(character, ' ' | '\t' | '\n' | '\r' | '\x0c')
}

fn is_word(character: char) -> bool {
    character.is_ascii_alphanumeric() || character == '_'
}

/// The body, which may hold only a `values()` method returning a literal map of
/// method names to string or integer values.
fn values_mapping<'a>(statements: &[Node<'a>]) -> Option<HashMap<String, CaseValue>> {
    let mut mapping = HashMap::new();
    for statement in statements {
        let Node::StmtClassMethod(method) = statement else {
            return None;
        };
        if !identifier_name(method.name.as_ref())?.eq_ignore_ascii_case("values") {
            return None;
        }
        for item in returned_array(method)?.items.as_deref().unwrap_or_default() {
            let Node::ExprArrayItem(item) = item else {
                return None;
            };
            // a trailing comma leaves an empty item behind
            if item.key.is_none() && item.val.is_none() {
                continue;
            }
            if item.ampersand_tkn.is_some() || item.ellipsis_tkn.is_some() {
                return None;
            }
            let key = literal_key(item.key.as_ref()?)?;
            let value = match item.val.as_ref()? {
                Node::ScalarLnumber(number) => CaseValue::Int(text(number.value).to_string()),
                value @ Node::ScalarString(_) => CaseValue::String(funccall::plain_string(value)?.to_string()),
                _ => return None,
            };
            mapping.insert(key, value);
        }
    }
    Some(mapping)
}

fn returned_array<'t, 'a>(method: &'t StmtClassMethod<'a>) -> Option<&'t ExprArray<'a>> {
    let Some(Node::StmtStmtList(body)) = method.stmt.as_ref() else {
        return None;
    };
    let [Node::StmtReturn(returned)] = body.stmts.as_deref()? else {
        return None;
    };
    match returned.expr.as_ref()? {
        Node::ExprArray(array) => Some(array),
        _ => None,
    }
}

fn literal_key(key: &Node<'_>) -> Option<String> {
    match key {
        Node::ScalarString(_) => funccall::plain_string(key).map(str::to_string),
        Node::ScalarLnumber(number) => Some(text(number.value).to_string()),
        _ => None,
    }
}

fn trivia_text(trivia: Trivia<'_>) -> String {
    let mut bytes = std::vec::Vec::new();
    for each in trivia.unwrap_or_default() {
        bytes.extend_from_slice(each.bytes());
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::SpatieEnumClassToEnum;
    use rustor_base::testing::assert_rule;

    const CAMEL_CASE_SOURCE: &str = r#"<?php
use Spatie\Enum\Enum;

/**
 * @method static self isOK()
 * @method static self needsReview()
 * @method static self isV2()
 * @method static self IS_OBSOLETE()
 */
class StatusEnum extends Enum
{
}"#;

    fn assert(source: &str, expected: &str) {
        assert_rule(
            &SpatieEnumClassToEnum::with_version(Version::new(8, 1)),
            source,
            expected,
        );
    }

    #[test]
    fn turns_method_tags_into_upper_cased_cases() {
        assert(
            CAMEL_CASE_SOURCE,
            r#"<?php
use Spatie\Enum\Enum;

enum StatusEnum : string
{
    case ISOK = 'isOK';
    case NEEDSREVIEW = 'needsReview';
    case ISV2 = 'isV2';
    case IS_OBSOLETE = 'IS_OBSOLETE';
}"#,
        );
    }

    #[test]
    fn takes_the_values_from_the_values_map() {
        assert(
            r#"<?php
/**
 * @method static self draft()
 * @method static self published()
 */
class StatusEnum extends \Spatie\Enum\Enum
{
    protected static function values(): array
    {
        return [
            'draft' => 1,
            'published' => 2,
        ];
    }
}"#,
            r#"<?php
enum StatusEnum : int
{
    case DRAFT = 1;
    case PUBLISHED = 2;
}"#,
        );
    }

    #[test]
    fn keeps_the_attributes() {
        assert(
            r#"<?php
/**
 * @method static self draft()
 */
#[SomeAttribute]
class StatusEnum extends \Spatie\Enum\Enum
{
}"#,
            r#"<?php
#[SomeAttribute]
enum StatusEnum : string
{
    case DRAFT = 'draft';
}"#,
        );
    }

    #[test]
    fn keeps_a_class_implementing_an_interface() {
        let source = r#"<?php
/**
 * @method static self draft()
 */
final class StatusEnum extends \Spatie\Enum\Enum implements Labeled
{
}"#;
        assert(source, source);
    }

    #[test]
    fn keeps_a_class_with_mixed_value_types() {
        assert(
            r#"<?php
/**
 * @method static self draft()
 * @method static self published()
 */
class StatusEnum extends \Spatie\Enum\Enum
{
    protected static function values(): array
    {
        return ['draft' => 1];
    }
}"#,
            r#"<?php
/**
 * @method static self draft()
 * @method static self published()
 */
class StatusEnum extends \Spatie\Enum\Enum
{
    protected static function values(): array
    {
        return ['draft' => 1];
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_class_with_another_method() {
        assert(
            r#"<?php
/**
 * @method static self draft()
 */
class StatusEnum extends \Spatie\Enum\Enum
{
    protected static function labels(): array
    {
        return ['draft' => 'Draft'];
    }
}"#,
            r#"<?php
/**
 * @method static self draft()
 */
class StatusEnum extends \Spatie\Enum\Enum
{
    protected static function labels(): array
    {
        return ['draft' => 'Draft'];
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_class_with_a_method_tag_of_another_shape() {
        assert(
            r#"<?php
/**
 * @method static self draft()
 * @method string label()
 */
class StatusEnum extends \Spatie\Enum\Enum
{
}"#,
            r#"<?php
/**
 * @method static self draft()
 * @method string label()
 */
class StatusEnum extends \Spatie\Enum\Enum
{
}"#,
        );
    }

    #[test]
    fn keeps_a_class_something_extends() {
        assert(
            r#"<?php
/**
 * @method static self draft()
 */
class StatusEnum extends \Spatie\Enum\Enum
{
}
class ChildEnum extends StatusEnum {}"#,
            r#"<?php
/**
 * @method static self draft()
 */
class StatusEnum extends \Spatie\Enum\Enum
{
}
class ChildEnum extends StatusEnum {}"#,
        );
    }

    #[test]
    fn upper_snake_case() {
        let mut rule = SpatieEnumClassToEnum::with_version(Version::new(8, 1));
        rule.configure(r#"{"toUpperSnakeCase": true}"#).expect("configuration");
        assert_rule(
            &rule,
            CAMEL_CASE_SOURCE,
            r#"<?php
use Spatie\Enum\Enum;

enum StatusEnum : string
{
    case IS_OK = 'isOK';
    case NEEDS_REVIEW = 'needsReview';
    case IS_V_2 = 'isV2';
    case IS_OBSOLETE = 'IS_OBSOLETE';
}"#,
        );
    }
}
