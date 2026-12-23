//! Drops a method's `@param` and `@return` docblock tags that name a class over
//! a native scalar or array type, which no object can ever satisfy. A tag is
//! dropped only when every non-null member is a class name, none a pseudo-type
//! or a template or alias the file declares, and it carries no description.

use std::collections::HashSet;

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::nodewalk;

/// The native types no object can ever satisfy.
const NATIVE_SCALARS: [&str; 5] = ["array", "int", "string", "bool", "float"];

/// Keywords a docblock type may spell with a capital.
const RESERVED_TYPE_NAMES: [&str; 24] = [
    "int", "integer", "float", "double", "bool", "boolean", "string", "array", "object", "mixed", "callable",
    "iterable", "void", "never", "null", "false", "true", "self", "static", "parent", "resource", "scalar", "numeric",
    "list",
];

/// Tags declaring a name that stands for another type.
const ALIAS_TAGS: [&str; 10] = [
    "@template",
    "@template-covariant",
    "@template-contravariant",
    "@phpstan-template",
    "@phpstan-template-covariant",
    "@psalm-template",
    "@phpstan-type",
    "@psalm-type",
    "@phpstan-import-type",
    "@psalm-import-type",
];

/// Removes class-only tags over native scalar types.
pub struct RemoveClassOverScalarTags;

impl Rule for RemoveClassOverScalarTags {
    fn name(&self) -> &'static str {
        "remove-class-over-scalar-tags"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["@param", "@return"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut aliases = HashSet::new();
        nodewalk::inspect(root, &mut |node| {
            let carrier = match node {
                Node::StmtClass(class) => docblock::class_leading_token(class),
                Node::StmtInterface(interface) => docblock::interface_leading_token(interface),
                Node::StmtTrait(class_trait) => docblock::trait_leading_token(class_trait),
                Node::StmtClassMethod(method) => docblock::leading_token(method),
                _ => return true,
            };
            if let Some((_, comment)) = docblock::doc_comment(carrier) {
                for line in comment.split('\n') {
                    aliases.extend(declared_aliases(line).into_iter().map(|name| name.to_lowercase()));
                }
            }
            true
        });

        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let Node::StmtClassMethod(method) = node else {
                return true;
            };
            let scalar_params = scalar_parameter_names(method.params.as_deref());
            let returns_scalar = method
                .return_type
                .as_ref()
                .is_some_and(|return_type| is_native_scalar(&docblock::type_to_string(return_type)));
            let Some(carrier) = docblock::leading_token_mut(method) else {
                return true;
            };
            let Some((doc_index, comment)) = docblock::doc_comment(Some(*carrier)) else {
                return true;
            };
            if let Some(new_value) = prune(comment, &scalar_params, returns_scalar, &aliases) {
                docblock::update(arena, carrier, doc_index, &new_value);
                changed = true;
            }
            true
        });
        changed
    }
}

/// The docblock without its class-only tags, or none when it keeps them all.
fn prune(
    comment: &str,
    scalar_params: &HashSet<String>,
    returns_scalar: bool,
    aliases: &HashSet<String>,
) -> Option<String> {
    let parsed = docblock::parse(comment);
    let mut drop_param_names = HashSet::new();
    for param in &parsed.params {
        if param.description.is_empty() && scalar_params.contains(&param.name) && is_class_only(&param.r#type, aliases)
        {
            drop_param_names.insert(param.name.clone());
        }
    }
    let mut drop_return = returns_scalar
        && parsed
            .return_tag
            .as_ref()
            .is_some_and(|tag| tag.description.is_empty() && is_class_only(&tag.r#type, aliases));
    if drop_param_names.is_empty() && !drop_return {
        return None;
    }

    let mut kept = Vec::new();
    for line in comment.split('\n') {
        if let Some(param) = docblock::parse_param_line(line)
            && drop_param_names.contains(&param.name)
            && is_type_then_name(line)
        {
            drop_param_names.remove(&param.name);
            continue;
        }
        if drop_return && docblock::parse_return_line(line).is_some() {
            drop_return = false;
            continue;
        }
        kept.push(line);
    }
    Some(docblock::tidy(&kept.join("\n")))
}

/// The names a docblock line declares through a template or type-alias tag,
/// plus an `as Alias` rename of an imported type.
fn declared_aliases(line: &str) -> Vec<String> {
    let text = line.trim();
    let text = text.strip_prefix("/**").unwrap_or(text);
    let text = text.strip_prefix('*').unwrap_or(text);
    let fields: Vec<&str> = text.split_whitespace().collect();
    let mut names = Vec::new();
    if fields.len() < 2 || !ALIAS_TAGS.contains(&fields[0]) {
        return names;
    }
    names.push(fields[1].strip_suffix('=').unwrap_or(fields[1]).to_string());
    for index in 2..fields.len().saturating_sub(1) {
        if fields[index] == "as" {
            names.push(fields[index + 1].to_string());
        }
    }
    names
}

/// Whether a `@param` line holds exactly a type followed by the variable.
fn is_type_then_name(line: &str) -> bool {
    let Some(start) = line.find("@param") else {
        return false;
    };
    let fields: Vec<&str> = line[start..].split_whitespace().collect();
    fields.len() == 3 && fields[2].starts_with('$')
}

/// Whether every non-null member of a docblock type is a class name.
fn is_class_only(type_text: &str, aliases: &HashSet<String>) -> bool {
    let stripped = type_text.strip_prefix('?').unwrap_or(type_text);
    let mut class_count = 0;
    for member in stripped.split('|') {
        if member.eq_ignore_ascii_case("null") {
            continue;
        }
        if !is_class_name(member) {
            return false;
        }
        let short_name = member.rsplit('\\').next().unwrap_or(member).to_lowercase();
        if RESERVED_TYPE_NAMES.contains(&short_name.as_str()) || aliases.contains(&member.to_lowercase()) {
            return false;
        }
        class_count += 1;
    }
    class_count > 0
}

/// Matches `^(\\[A-Za-z_]\w*|[A-Z]\w*)(\\[A-Za-z_]\w*)*$`: a name starting with
/// an uppercase letter or a namespace separator. A name without a lowercase
/// letter may be a constant, like `MB_CASE_UPPER`, so it is not taken as a class.
fn is_class_name(member: &str) -> bool {
    if !member.bytes().any(|byte| byte.is_ascii_lowercase()) {
        return false;
    }
    let (rest, first_upper) = match member.strip_prefix('\\') {
        Some(rest) => (rest, false),
        None => (member, true),
    };
    rest.split('\\').enumerate().all(|(index, segment)| {
        let mut bytes = segment.bytes();
        let Some(first) = bytes.next() else {
            return false;
        };
        let first_ok = if index == 0 && first_upper {
            first.is_ascii_uppercase()
        } else {
            first.is_ascii_alphabetic() || first == b'_'
        };
        first_ok && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    })
}

/// The names, with their `$`, of the parameters declared with a native scalar
/// or array type.
fn scalar_parameter_names(parameters: Option<&[Node<'_>]>) -> HashSet<String> {
    let mut names = HashSet::new();
    for parameter in parameters.unwrap_or_default() {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        if !parameter
            .r#type
            .as_ref()
            .is_some_and(|parameter_type| is_native_scalar(&docblock::type_to_string(parameter_type)))
        {
            continue;
        }
        if let Some(Node::ExprVariable(variable)) = &parameter.var
            && let Some(Node::Identifier(identifier)) = &variable.name
        {
            names.insert(String::from_utf8_lossy(identifier.value.unwrap_or_default()).into_owned());
        }
    }
    names
}

/// Whether a native type is a scalar or array, nullable or not.
fn is_native_scalar(type_text: &str) -> bool {
    let joined: String = type_text.split_whitespace().collect();
    let stripped = joined.strip_prefix('?').unwrap_or(&joined);
    NATIVE_SCALARS.contains(&stripped.to_lowercase().as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn removes_a_class_return_tag_over_a_native_array() {
        assert_rule(
            &RemoveClassOverScalarTags,
            r#"<?php
class Controller
{
    /**
     * @return \Symfony\Component\HttpFoundation\Response
     */
    public function indexAction(): array
    {
    }
}"#,
            r#"<?php
class Controller
{
    public function indexAction(): array
    {
    }
}"#,
        );
    }

    #[test]
    fn removes_a_class_param_tag_over_a_native_string_keeping_the_others() {
        assert_rule(
            &RemoveClassOverScalarTags,
            r#"<?php
class Controller
{
    /**
     * @param Request $hint
     * @param int $count
     * @return string
     */
    public function run(string $hint, int $count): string
    {
    }
}"#,
            r#"<?php
class Controller
{
    /**
     * @param int $count
     * @return string
     */
    public function run(string $hint, int $count): string
    {
    }
}"#,
        );
    }

    #[test]
    fn removes_a_nullable_class_over_a_nullable_native_int() {
        assert_rule(
            &RemoveClassOverScalarTags,
            r#"<?php
class Controller
{
    /**
     * @return Response|null
     */
    public function find(): ?int
    {
    }
}"#,
            r#"<?php
class Controller
{
    public function find(): ?int
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_tag_carrying_a_description() {
        assert_rule(
            &RemoveClassOverScalarTags,
            r#"<?php
class Controller
{
    /**
     * @return Response the rendered page
     */
    public function indexAction(): array
    {
    }
}"#,
            r#"<?php
class Controller
{
    /**
     * @return Response the rendered page
     */
    public function indexAction(): array
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_class_over_a_native_class_type() {
        assert_rule(
            &RemoveClassOverScalarTags,
            r#"<?php
class Controller
{
    /**
     * @return JsonResponse
     */
    public function indexAction(): Response
    {
    }
}"#,
            r#"<?php
class Controller
{
    /**
     * @return JsonResponse
     */
    public function indexAction(): Response
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_scalar_tag_over_a_scalar_native_type() {
        assert_rule(
            &RemoveClassOverScalarTags,
            r#"<?php
class Controller
{
    /**
     * @return string
     */
    public function indexAction(): array
    {
    }
}"#,
            r#"<?php
class Controller
{
    /**
     * @return string
     */
    public function indexAction(): array
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_lowercase_pseudo_type() {
        assert_rule(
            &RemoveClassOverScalarTags,
            r#"<?php
class Controller
{
    /**
     * @param numeric $amount
     * @return scalar
     */
    public function round(string $amount): int
    {
    }
}"#,
            r#"<?php
class Controller
{
    /**
     * @param numeric $amount
     * @return scalar
     */
    public function round(string $amount): int
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_generic_or_list_type() {
        assert_rule(
            &RemoveClassOverScalarTags,
            r#"<?php
class Controller
{
    /**
     * @return Response[]
     */
    public function all(): array
    {
    }
}"#,
            r#"<?php
class Controller
{
    /**
     * @return Response[]
     */
    public function all(): array
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_union_with_a_scalar_member() {
        assert_rule(
            &RemoveClassOverScalarTags,
            r#"<?php
class Controller
{
    /**
     * @return Response|array
     */
    public function all(): array
    {
    }
}"#,
            r#"<?php
class Controller
{
    /**
     * @return Response|array
     */
    public function all(): array
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_method_template_name() {
        assert_rule(
            &RemoveClassOverScalarTags,
            r#"<?php
class Controller
{
    /**
     * @template T of array
     * @param T $rows
     * @return T
     */
    public function pass(array $rows): array
    {
    }
}"#,
            r#"<?php
class Controller
{
    /**
     * @template T of array
     * @param T $rows
     * @return T
     */
    public function pass(array $rows): array
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_an_untyped_native_parameter() {
        assert_rule(
            &RemoveClassOverScalarTags,
            r#"<?php
class Controller
{
    /**
     * @param Request $request
     */
    public function handle($request)
    {
    }
}"#,
            r#"<?php
class Controller
{
    /**
     * @param Request $request
     */
    public function handle($request)
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_malformed_param_tag_with_prose_before_the_variable() {
        assert_rule(
            &RemoveClassOverScalarTags,
            r#"<?php
class Sender
{
    /**
     * @param bool 0 = no SMS sending, 1 = send SMS $send_sms
     */
    public function send(bool $send_sms)
    {
    }
}"#,
            r#"<?php
class Sender
{
    /**
     * @param bool 0 = no SMS sending, 1 = send SMS $send_sms
     */
    public function send(bool $send_sms)
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_class_level_template_and_a_type_alias() {
        assert_rule(
            &RemoveClassOverScalarTags,
            r#"<?php
/**
 * @template TRow
 * @phpstan-type Rows array<int, TRow>
 */
class Repository
{
    /**
     * @param TRow $row
     * @return Rows
     */
    public function save(string $row): array
    {
    }
}"#,
            r#"<?php
/**
 * @template TRow
 * @phpstan-type Rows array<int, TRow>
 */
class Repository
{
    /**
     * @param TRow $row
     * @return Rows
     */
    public function save(string $row): array
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_union_of_constants_over_a_native_int() {
        let source = r#"<?php
class Str
{
    /**
     * @param  MB_CASE_UPPER|MB_CASE_LOWER|MB_CASE_FOLD  $mode
     */
    public static function convertCase(string $string, int $mode = MB_CASE_FOLD)
    {
    }
}"#;
        assert_rule(&RemoveClassOverScalarTags, source, source);
    }
}
