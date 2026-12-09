//! Replaces the CacheableSupportsMethodInterface Symfony 7.0 removes with the getSupportedTypes() method of a
//! normalizer.

use php_parser::ast::{Arena, Node, StmtClass, StmtClassMethod};
use php_parser::token::{Token, TokenId};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classmember::parse_members;
use rustor_base::rule::internal::localcallee;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{indentation, inspect, inspect_mut, leading_token, remove_statements};
use rustor_base::rule::internal::symfony::{implements_directly, remove_implements, set_leading, space};

const CACHEABLE_SUPPORTS_METHOD_INTERFACE: &str =
    "Symfony\\Component\\Serializer\\Normalizer\\CacheableSupportsMethodInterface";
const CACHEABLE_METHOD: &str = "hasCacheableSupportsMethod";

/// Drops CacheableSupportsMethodInterface from the implements clause and turns
/// `hasCacheableSupportsMethod(): bool { return $cacheable; }` into
/// `getSupportedTypes(?string $format): array { return ['*' => $cacheable]; }`, or drops it when the class declares
/// getSupportedTypes() already.
#[derive(Default)]
pub struct CacheableSupportsMethodToGetSupportedTypes;

impl CacheableSupportsMethodToGetSupportedTypes {
    pub fn new() -> Self {
        CacheableSupportsMethodToGetSupportedTypes
    }
}

impl Rule for CacheableSupportsMethodToGetSupportedTypes {
    fn name(&self) -> &'static str {
        "cacheable-supports-method-to-get-supported-types"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node {
                changed |= refactor(arena, class);
            }
            true
        });
        changed
    }
}

fn is_cacheable_method(node: &Node<'_>) -> bool {
    matches!(node, Node::StmtClassMethod(method)
        if identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case(CACHEABLE_METHOD)))
}

fn refactor<'a>(arena: &'a Arena, class: &mut StmtClass<'a>) -> bool {
    if !implements_directly(class, CACHEABLE_SUPPORTS_METHOD_INTERFACE) {
        return false;
    }
    // a call of the dropped method would break
    if calls_cacheable_method(class) {
        return false;
    }
    let has_get_supported_types = localcallee::method(class, "getSupportedTypes").is_some();
    let mut replacements = Vec::new();
    if !has_get_supported_types {
        for (index, statement) in class.stmts.iter().flatten().enumerate() {
            if !is_cacheable_method(statement) {
                continue;
            }
            let Some(replacement) = get_supported_types_method(arena, statement) else {
                return false;
            };
            replacements.push((index, replacement));
        }
    }
    remove_implements(arena, class, CACHEABLE_SUPPORTS_METHOD_INTERFACE);
    let Some(statements) = class.stmts.as_mut() else {
        return true;
    };
    if has_get_supported_types {
        remove_statements(arena, statements, &mut |statement| is_cacheable_method(statement));
        return true;
    }
    for (index, mut replacement) in replacements {
        // the returned expression moves over from the replaced method
        if let Node::StmtClassMethod(method) = &mut statements[index]
            && let Some(mut cacheable) = take_returned_expression(method)
            && let Node::StmtClassMethod(built) = &mut replacement
            && let Some(Node::ExprArray(array)) = returned_expression_mut(built)
            && let Some(Node::ExprArrayItem(item)) = array.items.as_mut().and_then(|items| items.first_mut())
        {
            set_leading(arena, &mut cacheable, space(arena));
            item.val = Some(cacheable);
        }
        statements[index] = replacement;
    }
    true
}

/// Whether the class calls hasCacheableSupportsMethod().
fn calls_cacheable_method(class: &StmtClass<'_>) -> bool {
    let mut found = false;
    for statement in class.stmts.iter().flatten() {
        inspect(statement, &mut |node| {
            let method = match node {
                Node::ExprMethodCall(call) => call.method.as_ref(),
                Node::ExprNullsafeMethodCall(call) => call.method.as_ref(),
                Node::ExprStaticCall(call) => call.call.as_ref(),
                _ => return !found,
            };
            if identifier_name(method).is_some_and(|name| name.eq_ignore_ascii_case(CACHEABLE_METHOD)) {
                found = true;
            }
            !found
        });
    }
    found
}

/// Builds the getSupportedTypes() method standing in for hasCacheableSupportsMethod(), caching by false; the caller
/// moves in the expression the replaced method's only statement returns, when it is one.
fn get_supported_types_method<'a>(arena: &'a Arena, method: &Node<'a>) -> Option<Node<'a>> {
    let indent = indentation(method);
    let mut members = parse_members(
        arena,
        &format!(
            "\n{indent}public function getSupportedTypes(?string $format): array\n{indent}{{\n{indent}    return ['*' \
             => false];\n{indent}}}"
        ),
    )?;
    if members.len() != 1 {
        return None;
    }
    let mut replacement = members.pop()?;
    let Node::StmtClassMethod(built) = &mut replacement else {
        return None;
    };
    let returns_single = matches!(method, Node::StmtClassMethod(own) if returned_expression(own).is_some());
    if returns_single
        && !matches!(returned_expression_mut(built), Some(Node::ExprArray(array))
        if matches!(array.items.as_deref().and_then(<[Node<'a>]>::first), Some(Node::ExprArrayItem(_))))
    {
        return None;
    }
    // the whitespace before the method, its docblock dropped as Rector does
    let whitespace: Vec<Token<'a>> = leading_token(method)
        .and_then(|token| token.free_floating)
        .unwrap_or_default()
        .iter()
        .take_while(|trivia| trivia.id == TokenId::T_WHITESPACE)
        .copied()
        .collect();
    let trivia = (!whitespace.is_empty()).then(|| &*arena.alloc_slice_copy(&whitespace));
    set_leading(arena, &mut replacement, trivia);
    Some(replacement)
}

/// The expression of a method body that is a single return statement.
fn returned_expression<'t, 'a>(method: &'t StmtClassMethod<'a>) -> Option<&'t Node<'a>> {
    let Some(Node::StmtStmtList(body)) = method.stmt.as_ref() else {
        return None;
    };
    let [Node::StmtReturn(returned)] = body.stmts.as_deref()? else {
        return None;
    };
    returned.expr.as_ref()
}

fn returned_expression_mut<'t, 'a>(method: &'t mut StmtClassMethod<'a>) -> Option<&'t mut Node<'a>> {
    let Some(Node::StmtStmtList(body)) = method.stmt.as_mut() else {
        return None;
    };
    let [Node::StmtReturn(returned)] = body.stmts.as_deref_mut()? else {
        return None;
    };
    returned.expr.as_mut()
}

fn take_returned_expression<'a>(method: &mut StmtClassMethod<'a>) -> Option<Node<'a>> {
    let Some(Node::StmtStmtList(body)) = method.stmt.as_mut() else {
        return None;
    };
    let [Node::StmtReturn(returned)] = body.stmts.as_deref_mut()? else {
        return None;
    };
    returned.expr.take()
}

#[cfg(test)]
mod tests {
    use super::CacheableSupportsMethodToGetSupportedTypes;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&CacheableSupportsMethodToGetSupportedTypes::new(), source, expected);
    }

    #[test]
    fn turns_hascacheablesupportsmethod_into_getsupportedtypes() {
        check(
            "<?php
use Symfony\\Component\\Serializer\\Normalizer\\CacheableSupportsMethodInterface;
use Symfony\\Component\\Serializer\\Normalizer\\NormalizerInterface;
final class CacheableNormalizer implements NormalizerInterface, CacheableSupportsMethodInterface
{
    public function supportsNormalization($data, ?string $format = null, array $context = []): bool
    {
        return $data instanceof \\stdClass;
    }

    /**
     * Cached.
     */
    public function hasCacheableSupportsMethod(): bool
    {
        return __CLASS__ === static::class;
    }
}",
            "<?php
use Symfony\\Component\\Serializer\\Normalizer\\CacheableSupportsMethodInterface;
use Symfony\\Component\\Serializer\\Normalizer\\NormalizerInterface;
final class CacheableNormalizer implements NormalizerInterface
{
    public function supportsNormalization($data, ?string $format = null, array $context = []): bool
    {
        return $data instanceof \\stdClass;
    }

    public function getSupportedTypes(?string $format): array
    {
        return ['*' => __CLASS__ === static::class];
    }
}",
        );
    }

    #[test]
    fn caches_by_false_a_method_that_does_more_than_return() {
        check(
            "<?php
use Symfony\\Component\\Serializer\\Normalizer\\CacheableSupportsMethodInterface;
class Normalizer implements CacheableSupportsMethodInterface
{
    public function hasCacheableSupportsMethod(): bool
    {
        $cacheable = true;
        return $cacheable;
    }
}",
            "<?php
use Symfony\\Component\\Serializer\\Normalizer\\CacheableSupportsMethodInterface;
class Normalizer
{
    public function getSupportedTypes(?string $format): array
    {
        return ['*' => false];
    }
}",
        );
    }

    #[test]
    fn drops_hascacheablesupportsmethod_next_to_getsupportedtypes() {
        check(
            "<?php
use Symfony\\Component\\Serializer\\Normalizer\\CacheableSupportsMethodInterface;
use Symfony\\Component\\Serializer\\Normalizer\\NormalizerInterface;
final class Normalizer implements NormalizerInterface, CacheableSupportsMethodInterface
{
    public function getSupportedTypes(?string $format): array
    {
        return [\\stdClass::class => true];
    }

    public function hasCacheableSupportsMethod(): bool
    {
        return true;
    }
}",
            "<?php
use Symfony\\Component\\Serializer\\Normalizer\\CacheableSupportsMethodInterface;
use Symfony\\Component\\Serializer\\Normalizer\\NormalizerInterface;
final class Normalizer implements NormalizerInterface
{
    public function getSupportedTypes(?string $format): array
    {
        return [\\stdClass::class => true];
    }
}",
        );
    }

    #[test]
    fn leaves_a_class_without_the_interface_or_calling_the_method_untouched() {
        let source = "<?php
use Symfony\\Component\\Serializer\\Normalizer\\CacheableSupportsMethodInterface;
use Symfony\\Component\\Serializer\\Normalizer\\NormalizerInterface;
final class PlainNormalizer implements NormalizerInterface
{
    public function hasCacheableSupportsMethod(): bool
    {
        return true;
    }
}
final class CallingNormalizer implements CacheableSupportsMethodInterface
{
    public function hasCacheableSupportsMethod(): bool
    {
        return true;
    }

    public function isCached(): bool
    {
        return $this->hasCacheableSupportsMethod();
    }
}";
        check(source, source);
    }
}
