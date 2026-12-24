//! Turns a PHPUnit data provider that returns an array literal into one that
//! yields each item, typed `\Iterator`.
//!
//! Only a provider whose body is plain assignments followed by a final `return
//! [...]` (or `yield from [...]`) qualifies. It is kept when anything in the
//! file calls it or names it in a string, when a parent declares it or a
//! subclass overrides it, when its keys could collide, and when its `@return`
//! tag is an array type it cannot rewrite: a plain `array<int, ...>` or
//! `list<...>` becomes the `\Iterator<...>` Rector prints.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, ExprArray, ExprYield, IntoNode, Node, StmtClassMethod, StmtExpression};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::classresolver::Registry;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry as ClassRegistry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::arraydoc;
use rustor_base::rule::internal::docblock::{self, doc_comment, method_leading_token, method_leading_token_mut};
use rustor_base::rule::internal::literalvalue;
use rustor_base::rule::internal::methodreturn::{overridden_methods, type_identifier};
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{
    indentation, inspect, inspect_mut, leading_token, reindent, set_leading_trivia, token_comments,
};
use rustor_base::rule::internal::phpstring;
use rustor_base::rule::internal::phpunit::{TestClasses, data_provider_names};
use rustor_base::rule::internal::tokens::{self, Trivia};

/// Turns array-returning data providers into generators. The class registry
/// is built from the file alone.
#[derive(Default)]
pub struct YieldDataProvider {
    class_registry: Option<Arc<ClassRegistry>>,
}

impl YieldDataProvider {
    pub fn with_class_registry(mut self, class_registry: Arc<ClassRegistry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for YieldDataProvider {
    fn name(&self) -> &'static str {
        "yield-data-provider"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let targets = provider_methods(root, &test_classes);
        if targets.is_empty() {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node
                && targets.contains(&std::ptr::from_ref(&**method))
            {
                changed |= to_yields(context.arena, method);
            }
            true
        });
        changed
    }
}

/// The data providers no caller, parent or subclass ties to an array.
fn provider_methods<'a>(root: &Node<'a>, test_classes: &TestClasses) -> HashSet<*const StmtClassMethod<'a>> {
    let mut registry = Registry::new();
    registry.collect_with_resolved_names(root);
    let mut overridden = None;
    let mut referenced = None;
    let mut targets = HashSet::new();
    test_classes.each(root, &mut |class| {
        let providers = data_provider_names(class);
        if providers.is_empty() {
            return;
        }
        let overridden = overridden.get_or_insert_with(|| overridden_methods(root, Some(&registry)));
        let referenced = referenced.get_or_insert_with(|| referenced_names(root));
        let parent_name = class.extends.as_ref().and_then(resolved_name).unwrap_or_default();
        let parent_name = parent_name.strip_prefix('\\').unwrap_or(parent_name);
        for statement in class.stmts.iter().flatten() {
            let Node::StmtClassMethod(method) = statement else {
                continue;
            };
            let method = &**method;
            if overridden.contains(&std::ptr::from_ref(method)) {
                continue;
            }
            let Some(name) = identifier_name(method.name.as_ref()) else {
                continue;
            };
            let lower = name.to_lowercase();
            if !providers.contains(&lower) || referenced.contains(&lower) {
                continue;
            }
            if registry.inherits_visible_method(parent_name, name).0 {
                continue;
            }
            targets.insert(std::ptr::from_ref(method));
        }
    });
    targets
}

/// The lowercased names called as a method anywhere in the file, and every
/// string literal outside an attribute.
fn referenced_names(root: &Node<'_>) -> HashSet<String> {
    let mut names = HashSet::new();
    inspect(root, &mut |node| {
        let method = match node {
            Node::AttributeGroup(_) => return false,
            Node::ExprMethodCall(typed) => typed.method.as_ref(),
            Node::ExprNullsafeMethodCall(typed) => typed.method.as_ref(),
            Node::ExprStaticCall(typed) => typed.call.as_ref(),
            Node::ScalarString(typed) => {
                if let Some((value, _)) = phpstring::decode(typed.value.unwrap_or_default()) {
                    names.insert(String::from_utf8_lossy(&value).to_lowercase());
                }
                None
            }
            _ => None,
        };
        if let Some(name) = identifier_name(method) {
            names.insert(name.to_lowercase());
        }
        true
    });
    names
}

/// Whether the method changed.
fn to_yields<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>) -> bool {
    if !is_replaceable_return_type(method.return_type.as_ref()) {
        return false;
    }
    let Some(Node::StmtStmtList(body)) = &method.stmt else {
        return false;
    };
    let statements = body.stmts.as_deref().unwrap_or_default();
    let Some((last, leading_statements)) = statements.split_last() else {
        return false;
    };
    let Some(array) = returned_array(last) else {
        return false;
    };
    if !has_distinct_keys(array) || !leading_statements.iter().all(is_assignment) {
        return false;
    }
    let carrier = method_leading_token(method);
    let mut iterator_type = None;
    if has_array_return_tag(carrier) {
        let Some(found) = iterator_return_type(carrier) else {
            return false;
        };
        iterator_type = Some(found);
    }
    // a comment on the closing bracket or between key and value would be lost
    if !token_comments(array.close_bracket_tkn).is_empty() {
        return false;
    }
    if !array
        .items
        .iter()
        .flatten()
        .any(|item| matches!(item, Node::ExprArrayItem(item) if item.val.is_some()))
    {
        return false;
    }

    let indent = indentation(last);
    let mut comments = comment_texts(leading_token(last), &indent, &indent);
    comments.extend(comment_texts(array.array_tkn, &indent, &indent));
    comments.extend(comment_texts(array.open_bracket_tkn, &indent, &indent));

    if let Some(iterator_type) = iterator_type {
        if !arraydoc::set_tag_type(arena, method_leading_token_mut(method), "@return", "", &iterator_type) {
            return false;
        }
    } else {
        docblock::remove_tags(arena, method_leading_token_mut(method), |tag| tag.name == "@return");
    }
    set_return_type(arena, method);

    let Some(Node::StmtStmtList(body)) = &mut method.stmt else {
        return true;
    };
    let Some(statements) = &mut body.stmts else {
        return true;
    };
    let Some(mut last) = statements.pop() else {
        return true;
    };
    let Some(Node::ExprArray(array)) = take_returned_array(&mut last) else {
        return true;
    };
    let mut item_indent = format!("{indent}    ");
    for mut item_node in array.items.take().into_iter().flatten() {
        if !matches!(&item_node, Node::ExprArrayItem(item) if item.val.is_some()) {
            continue;
        }
        let item_leading = leading_token(&item_node);
        if let Some(line_indent) = own_line_indent(item_leading) {
            item_indent = line_indent;
        }
        comments.extend(comment_texts(item_leading, &item_indent, &indent));
        reindent(arena, &mut item_node, &item_indent, &indent);
        let Node::ExprArrayItem(item) = item_node else {
            continue;
        };
        let yield_tkn = tokens::with_trivia(
            arena,
            tokens::token(arena, TokenId::T_YIELD, "yield"),
            line_trivia(arena, &std::mem::take(&mut comments), &indent),
        );
        let space = tokens::whitespace(arena, " ");
        let mut key = item.key.take();
        let mut val = item.val.take();
        match &mut key {
            Some(key) => set_leading_trivia(arena, key, space),
            None => {
                if let Some(val) = &mut val {
                    set_leading_trivia(arena, val, space);
                }
            }
        }
        let double_arrow_tkn = if key.is_some() { item.double_arrow_tkn } else { None };
        let expr = ExprYield {
            yield_tkn: Some(yield_tkn),
            key,
            double_arrow_tkn,
            val,
            ..Default::default()
        }
        .node(arena);
        statements.push(
            StmtExpression {
                expr: Some(expr),
                semi_colon_tkn: Some(tokens::char_token(arena, b';')),
                ..Default::default()
            }
            .node(arena),
        );
    }
    true
}

/// Reads the array of a final `return [...]` or `yield from [...]`.
fn returned_array<'t, 'a>(statement: &'t Node<'a>) -> Option<&'t ExprArray<'a>> {
    let expr = match statement {
        Node::StmtReturn(typed) => typed.expr.as_ref(),
        Node::StmtExpression(typed) => match &typed.expr {
            Some(Node::ExprYieldFrom(yield_from)) => yield_from.expr.as_ref(),
            _ => None,
        },
        _ => None,
    };
    match expr {
        Some(Node::ExprArray(array)) => Some(array),
        _ => None,
    }
}

fn take_returned_array<'a>(statement: &mut Node<'a>) -> Option<Node<'a>> {
    match statement {
        Node::StmtReturn(typed) => typed.expr.take(),
        Node::StmtExpression(typed) => match &mut typed.expr {
            Some(Node::ExprYieldFrom(yield_from)) => yield_from.expr.take(),
            _ => None,
        },
        _ => None,
    }
}

fn is_assignment(statement: &Node<'_>) -> bool {
    let Node::StmtExpression(expression) = statement else {
        return false;
    };
    matches!(
        expression.expr,
        Some(
            Node::ExprAssign(_)
                | Node::ExprAssignReference(_)
                | Node::ExprAssignBitwiseAnd(_)
                | Node::ExprAssignBitwiseOr(_)
                | Node::ExprAssignBitwiseXor(_)
                | Node::ExprAssignCoalesce(_)
                | Node::ExprAssignConcat(_)
                | Node::ExprAssignDiv(_)
                | Node::ExprAssignMinus(_)
                | Node::ExprAssignMod(_)
                | Node::ExprAssignMul(_)
                | Node::ExprAssignPlus(_)
                | Node::ExprAssignPow(_)
                | Node::ExprAssignShiftLeft(_)
                | Node::ExprAssignShiftRight(_)
        )
    )
}

/// Whether the items, without spread or reference, have keys that are absent,
/// integer literals or non-numeric string literals, never repeated - keys an
/// array and a generator hand over the same way.
fn has_distinct_keys(array: &ExprArray<'_>) -> bool {
    let mut seen = HashSet::new();
    for item in array.items.iter().flatten() {
        let Node::ExprArrayItem(item) = item else {
            return false;
        };
        if item.ellipsis_tkn.is_some() || item.ampersand_tkn.is_some() {
            return false;
        }
        let Some(key) = &item.key else {
            continue;
        };
        let Some(key) = literalvalue::from_expr(key) else {
            return false;
        };
        if seen.contains(&key.key) {
            return false;
        }
        if key.key.starts_with("s:") {
            if is_numeric(&key.key) {
                return false;
            }
        } else if !key.key.starts_with("i:") {
            return false;
        }
        seen.insert(key.key);
    }
    true
}

/// Whether PHP would cast the string key to an integer in an array.
fn is_numeric(key: &str) -> bool {
    let text = key.strip_prefix("s:").unwrap_or(key).trim_matches('"');
    if text.is_empty() {
        return false;
    }
    let text = text.strip_prefix('-').unwrap_or(text);
    text.trim_matches(|character: char| character.is_ascii_digit())
        .is_empty()
}

fn is_replaceable_return_type(return_type: Option<&Node<'_>>) -> bool {
    let Some(return_type) = return_type else {
        return true;
    };
    let name = match return_type {
        Node::Identifier(identifier) => text(identifier.value),
        Node::Name(name) => match name.parts.as_deref() {
            Some([Node::NamePart(part)]) => text(part.value),
            _ => return false,
        },
        _ => return false,
    };
    name.eq_ignore_ascii_case("array") || name.eq_ignore_ascii_case("iterable")
}

fn set_return_type<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>) {
    let mut replacement = type_identifier(arena, "\\Iterator");
    if let Some(leading) = method.return_type.as_ref().and_then(leading_token) {
        set_leading_trivia(arena, &mut replacement, leading.free_floating);
    }
    method.return_type = Some(replacement);
}

/// Whether a `@return` tag is typed as an array.
fn has_array_return_tag(carrier: Option<&Token<'_>>) -> bool {
    let Some((_, comment)) = doc_comment(carrier) else {
        return false;
    };
    comment.split('\n').any(|line| {
        let Some(tag) = docblock::parse_tag_line(line) else {
            return false;
        };
        tag.name == "@return"
            && tag.r#type.to_lowercase().split('|').any(|member| {
                let member = member.trim();
                let member = member.strip_prefix('?').unwrap_or(member);
                member.starts_with("array")
                    || member.starts_with("list")
                    || member.starts_with("non-empty-")
                    || member.ends_with(']')
            })
    })
}

/// Whether the text is a single class or keyword type name.
fn is_simple_type(type_text: &str) -> bool {
    let name = type_text.strip_prefix('\\').unwrap_or(type_text);
    name.split('\\').all(|segment| {
        let mut characters = segment.chars();
        characters
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
            && characters.all(|character| character.is_ascii_alphanumeric() || character == '_')
    })
}

/// The iterator type Rector prints for the single `@return` array type:
/// `array<int, array<string>>` becomes `\Iterator<int, string[]>` and
/// `list<...>` keys by `int<0, max>`. Any other shape gives none.
fn iterator_return_type(carrier: Option<&Token<'_>>) -> Option<String> {
    let (_, comment) = doc_comment(carrier)?;
    let mut return_type = String::new();
    for line in comment.split('\n') {
        let Some(tag) = docblock::parse_tag_line(line) else {
            continue;
        };
        if tag.name != "@return" {
            continue;
        }
        if !return_type.is_empty() {
            return None;
        }
        return_type = tag.r#type.trim().to_string();
    }
    let (key_type, mut value_type) = if let Some(inner) = generic_argument(&return_type, "list") {
        ("int<0, max>".to_string(), inner.to_string())
    } else {
        let inner = generic_argument(&return_type, "array")?;
        match split_top_level(inner, ',').as_slice() {
            [value] => ("int|string".to_string(), value.trim().to_string()),
            [key, value] if matches!(key.trim(), "int" | "string") => {
                (key.trim().to_string(), value.trim().to_string())
            }
            _ => return None,
        }
    };
    if let Some(shape) = list_shape(&value_type) {
        value_type = shape;
    } else {
        match generic_argument(&value_type, "array") {
            Some(inner) if is_simple_type(inner) => value_type = format!("{inner}[]"),
            _ if !is_simple_type(value_type.strip_suffix("[]").unwrap_or(&value_type)) => return None,
            _ => {}
        }
    }
    Some(format!("\\Iterator<{key_type}, {value_type}>"))
}

/// The `array{0: bool|null, 1: string}` shape printed as PHPStan does a list,
/// `array{bool|null, string}`. None unless the keys count up from zero, or are
/// left out, and each item is a simple type, nullable at most by a closing `|null`.
fn list_shape(type_text: &str) -> Option<String> {
    let inner = type_text.strip_prefix("array{")?.strip_suffix('}')?;
    let mut items = std::vec::Vec::new();
    for (index, item) in split_top_level(inner, ',').into_iter().enumerate() {
        let item = match item.split_once(':') {
            Some((key, item)) if key.trim() == index.to_string() => item.trim(),
            Some(_) => return None,
            None => item.trim(),
        };
        if !is_simple_type(item.strip_suffix("|null").unwrap_or(item)) {
            return None;
        }
        items.push(item);
    }
    (!items.is_empty()).then(|| format!("array{{{}}}", items.join(", ")))
}

/// The parts between the separators that sit outside every bracket.
fn split_top_level(type_text: &str, separator: char) -> std::vec::Vec<&str> {
    let mut parts = std::vec::Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    for (index, character) in type_text.char_indices() {
        match character {
            '<' | '{' | '(' | '[' => depth += 1,
            '>' | '}' | ')' | ']' => depth = depth.saturating_sub(1),
            _ if character == separator && depth == 0 => {
                parts.push(&type_text[start..index]);
                start = index + character.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(&type_text[start..]);
    parts
}

/// The text between the brackets of `name<...>`.
fn generic_argument<'t>(type_text: &'t str, name: &str) -> Option<&'t str> {
    let rest = type_text.strip_prefix(name)?.strip_prefix('<')?;
    Some(rest.strip_suffix('>')?.trim())
}

/// The comments in a token's leading trivia, their inner lines moved from
/// from_indent to indent.
fn comment_texts(carrier: Option<&Token<'_>>, from_indent: &str, indent: &str) -> std::vec::Vec<String> {
    let trivia = carrier.and_then(|carrier| carrier.free_floating).unwrap_or_default();
    trivia
        .iter()
        .filter(|each| each.id == TokenId::T_COMMENT || each.id == TokenId::T_DOC_COMMENT)
        .map(|each| {
            let comment = text(each.value).trim_end_matches('\n');
            comment.replace(&format!("\n{from_indent}"), &format!("\n{indent}"))
        })
        .collect()
}

/// The indentation a token starts its line with, when it starts one.
fn own_line_indent(carrier: Option<&Token<'_>>) -> Option<String> {
    let last = carrier?.free_floating?.last()?;
    if last.id != TokenId::T_WHITESPACE {
        return None;
    }
    let (_, indent) = text(last.value).rsplit_once('\n')?;
    Some(indent.to_string())
}

/// Lays the comments out one per line at the statement indentation, then a
/// line break before the statement itself.
fn line_trivia<'a>(arena: &'a Arena, comments: &[String], indent: &str) -> Trivia<'a> {
    let line_break = format!("\n{indent}");
    let mut trivia = std::vec::Vec::new();
    for comment in comments {
        let comment_id = if comment.starts_with("/**") {
            TokenId::T_DOC_COMMENT
        } else {
            TokenId::T_COMMENT
        };
        trivia.push(*tokens::token(arena, TokenId::T_WHITESPACE, &line_break));
        trivia.push(*tokens::token(arena, comment_id, comment));
    }
    trivia.push(*tokens::token(arena, TokenId::T_WHITESPACE, &line_break));
    Some(arena.alloc_slice_copy(&trivia))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn yields_the_returned_items_after_the_assignments() {
        assert_rule(
            &YieldDataProvider::default(),
            "<?php\nuse PHPUnit\\Framework\\TestCase;\nfinal class MultiTest extends TestCase\n{\n    #[\\PHPUnit\\Framework\\Attributes\\DataProvider('dataProvider')]\n    public function test(string $one, string $two): void\n    {\n    }\n\n    public static function dataProvider(): iterable\n    {\n        $a = 1;\n        $b = 2;\n\n        return [\n            [$a, $b],\n            'named' => [$b, $a]\n        ];\n    }\n}",
            "<?php\nuse PHPUnit\\Framework\\TestCase;\nfinal class MultiTest extends TestCase\n{\n    #[\\PHPUnit\\Framework\\Attributes\\DataProvider('dataProvider')]\n    public function test(string $one, string $two): void\n    {\n    }\n\n    public static function dataProvider(): \\Iterator\n    {\n        $a = 1;\n        $b = 2;\n        yield [$a, $b];\n        yield 'named' => [$b, $a];\n    }\n}",
        );
    }

    #[test]
    fn keeps_comments_and_drops_a_non_array_return_tag() {
        assert_rule(
            &YieldDataProvider::default(),
            "<?php\nfinal class CommentsTest extends TestCase\n{\n    /**\n     * @dataProvider provideData()\n     */\n    public function testSomething(string $value): void\n    {\n    }\n\n    /**\n     * @return mixed\n     */\n    public function provideData()\n    {\n        // Important.\n        return [\n            // Another.\n            ['item1'],\n\n            /**\n             * Final.\n             */\n            ['item2'],\n        ];\n    }\n}",
            "<?php\nfinal class CommentsTest extends TestCase\n{\n    /**\n     * @dataProvider provideData()\n     */\n    public function testSomething(string $value): void\n    {\n    }\n\n    public function provideData(): \\Iterator\n    {\n        // Important.\n        // Another.\n        yield ['item1'];\n        /**\n         * Final.\n         */\n        yield ['item2'];\n    }\n}",
        );
    }

    #[test]
    fn turns_a_yield_from_into_yields() {
        assert_rule(
            &YieldDataProvider::default(),
            "<?php\nfinal class YieldFromTest extends TestCase\n{\n    #[\\PHPUnit\\Framework\\Attributes\\DataProvider('dataProvider')]\n    public function test(string $value): void\n    {\n    }\n\n    public static function dataProvider(): iterable\n    {\n        yield from [\n            ['value1'],\n            ['value2'],\n        ];\n    }\n}",
            "<?php\nfinal class YieldFromTest extends TestCase\n{\n    #[\\PHPUnit\\Framework\\Attributes\\DataProvider('dataProvider')]\n    public function test(string $value): void\n    {\n    }\n\n    public static function dataProvider(): \\Iterator\n    {\n        yield ['value1'];\n        yield ['value2'];\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_provider_called_as_an_array() {
        assert_rule(
            &YieldDataProvider::default(),
            "<?php\nfinal class UsedTest extends TestCase\n{\n    #[\\PHPUnit\\Framework\\Attributes\\DataProvider('provideData')]\n    public function test(string $value): void\n    {\n        $first = self::provideData()[0];\n    }\n\n    public static function provideData()\n    {\n        return [['value']];\n    }\n}",
            "<?php\nfinal class UsedTest extends TestCase\n{\n    #[\\PHPUnit\\Framework\\Attributes\\DataProvider('provideData')]\n    public function test(string $value): void\n    {\n        $first = self::provideData()[0];\n    }\n\n    public static function provideData()\n    {\n        return [['value']];\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_provider_with_control_flow_duplicate_keys_or_an_array_return_tag() {
        assert_rule(
            &YieldDataProvider::default(),
            "<?php\nfinal class SkipTest extends TestCase\n{\n    /**\n     * @dataProvider provideIf\n     * @dataProvider provideDuplicate\n     * @dataProvider provideTagged\n     */\n    public function test(string $value): void\n    {\n    }\n\n    public static function provideIf()\n    {\n        if (PHP_VERSION_ID < 80100) {\n            return [];\n        }\n        return [['value']];\n    }\n\n    public static function provideDuplicate()\n    {\n        return ['a' => ['one'], 'a' => ['two']];\n    }\n\n    /** @return string[][] */\n    public static function provideTagged()\n    {\n        return [['value']];\n    }\n}",
            "<?php\nfinal class SkipTest extends TestCase\n{\n    /**\n     * @dataProvider provideIf\n     * @dataProvider provideDuplicate\n     * @dataProvider provideTagged\n     */\n    public function test(string $value): void\n    {\n    }\n\n    public static function provideIf()\n    {\n        if (PHP_VERSION_ID < 80100) {\n            return [];\n        }\n        return [['value']];\n    }\n\n    public static function provideDuplicate()\n    {\n        return ['a' => ['one'], 'a' => ['two']];\n    }\n\n    /** @return string[][] */\n    public static function provideTagged()\n    {\n        return [['value']];\n    }\n}",
        );
    }

    #[test]
    fn rewrites_an_array_return_tag_to_the_iterator_type() {
        assert_rule(
            &YieldDataProvider::default(),
            "<?php\nfinal class SomeTest extends TestCase\n{\n    /**\n     * @dataProvider provideList\n     * @dataProvider provideArray\n     */\n    public function test(string $value): void\n    {\n    }\n\n    /** @return list<array<string>> */\n    public static function provideList()\n    {\n        return [['one'], ['two']];\n    }\n\n    /** @return array<int, string> */\n    public static function provideArray()\n    {\n        return ['one'];\n    }\n}",
            "<?php\nfinal class SomeTest extends TestCase\n{\n    /**\n     * @dataProvider provideList\n     * @dataProvider provideArray\n     */\n    public function test(string $value): void\n    {\n    }\n\n    /** @return \\Iterator<int<0, max>, string[]> */\n    public static function provideList(): \\Iterator\n    {\n        yield ['one'];\n        yield ['two'];\n    }\n\n    /** @return \\Iterator<int, string> */\n    public static function provideArray(): \\Iterator\n    {\n        yield 'one';\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_method_outside_a_test_case() {
        assert_rule(
            &YieldDataProvider::default(),
            "<?php\nfinal class SkipNonTestCase\n{\n    /**\n     * @dataProvider provideData\n     */\n    public function test($value)\n    {\n    }\n\n    public static function provideData()\n    {\n        return [['value']];\n    }\n}",
            "<?php\nfinal class SkipNonTestCase\n{\n    /**\n     * @dataProvider provideData\n     */\n    public function test($value)\n    {\n    }\n\n    public static function provideData()\n    {\n        return [['value']];\n    }\n}",
        );
    }

    #[test]
    fn prints_a_keyless_array_tag_and_a_list_shape_as_phpstan_does() {
        assert_rule(
            &YieldDataProvider::default(),
            "<?php\nfinal class SomeTest extends TestCase\n{\n    /**\n     * @dataProvider provideData\n     */\n    public function test(?bool $first, string $second): void\n    {\n    }\n\n    /**\n     * @return array<array{0: bool|null, 1: string}>\n     */\n    public static function provideData(): array\n    {\n        return [\n            'one' => [null, 'string'],\n        ];\n    }\n}",
            "<?php\nfinal class SomeTest extends TestCase\n{\n    /**\n     * @dataProvider provideData\n     */\n    public function test(?bool $first, string $second): void\n    {\n    }\n\n    /**\n     * @return \\Iterator<int|string, array{bool|null, string}>\n     */\n    public static function provideData(): \\Iterator\n    {\n        yield 'one' => [null, 'string'];\n    }\n}",
        );
    }
}
