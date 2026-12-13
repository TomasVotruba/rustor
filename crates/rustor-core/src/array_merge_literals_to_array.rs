//! Replaces `array_merge()` of array literals with one array literal holding
//! all their items: `array_merge([$a], [$b])` becomes `[$a, $b]`.
//! `array_merge()` renumbers integer keys where a literal keeps them, so every
//! item key must be a non-numeric string literal, a `self::` constant holding
//! one, or absent; a by-reference item or a comment inside the call is left
//! alone too.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Arena, ExprArray, ExprClassConstFetch, ExprFunctionCall, IntoNode, Node, StmtClass, Vec};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{
    comment_text, inspect, leading_token, replace, set_leading_trivia, token_comments,
};
use rustor_base::rule::internal::tokens;

/// Merges array literals passed to `array_merge()` into one literal.
#[derive(Default)]
pub struct ArrayMergeLiteralsToArray {
    pub php_version: Option<Version>,
}

impl ArrayMergeLiteralsToArray {
    pub fn new(php_version: Option<Version>) -> Self {
        ArrayMergeLiteralsToArray { php_version }
    }
}

impl Rule for ArrayMergeLiteralsToArray {
    fn name(&self) -> &'static str {
        "array-merge-literals-to-array"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        // PHP 5.4 introduced the short `[]` array the rewrite prints
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(5, 4)))
        {
            return false;
        }
        let mergeable = mergeable_calls(root);
        let mut changed = false;
        replace(root, &mut |node| {
            if !mergeable.contains(&address(node)) {
                return None;
            }
            let leading = leading_token(node).and_then(|token| token.free_floating);
            let Node::ExprFunctionCall(call) = node else {
                return None;
            };
            changed = true;
            Some(new_array(context.arena, call, leading))
        });
        changed
    }
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

/// The mergeable calls by address, each judged with the string constants of
/// its innermost enclosing class.
fn mergeable_calls(root: &Node<'_>) -> HashSet<usize> {
    let mut calls = HashMap::new();
    mark_calls(root, &HashMap::new(), &mut calls);
    inspect(root, &mut |node| {
        if let Node::StmtClass(class) = node {
            mark_calls(node, &string_constants(class), &mut calls);
        }
        true
    });
    calls
        .into_iter()
        .filter_map(|(call, mergeable)| mergeable.then_some(call))
        .collect()
}

fn mark_calls(scope: &Node<'_>, constants: &HashMap<&str, &str>, calls: &mut HashMap<usize, bool>) {
    inspect(scope, &mut |node| {
        if matches!(node, Node::ExprFunctionCall(_)) {
            calls.insert(address(node), is_mergeable(node, constants));
        }
        true
    });
}

/// The class constants holding a plain string literal, by name.
fn string_constants<'a>(class: &StmtClass<'a>) -> HashMap<&'a str, &'a str> {
    let mut constants = HashMap::new();
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassConstList(list) = statement else {
            continue;
        };
        for constant in list.consts.iter().flatten() {
            if let Node::StmtConstant(constant) = constant
                && let Some(name) = identifier_name(constant.name.as_ref())
                && let Some(value) = constant.expr.as_ref().and_then(funccall::plain_string)
            {
                constants.insert(name, value);
            }
        }
    }
    constants
}

/// Whether the node is an `array_merge()` call of array literals whose every
/// item can move into one literal, with at least one item.
fn is_mergeable(node: &Node<'_>, constants: &HashMap<&str, &str>) -> bool {
    let Node::ExprFunctionCall(call) = node else {
        return false;
    };
    let Some(part) = funccall::single_name_part(call.function.as_ref()) else {
        return false;
    };
    if !text(part.value).eq_ignore_ascii_case("array_merge") {
        return false;
    }
    if comment_text(node) != token_comments(leading_token(node)) {
        return false;
    }

    let mut count = 0;
    for argument in call.args.iter().flatten() {
        let Node::Argument(argument) = argument else {
            return false;
        };
        if argument.name.is_some()
            || argument.variadic_tkn.is_some()
            || argument.placeholder_tkn.is_some()
            || argument.ampersand_tkn.is_some()
        {
            return false;
        }
        let Some(Node::ExprArray(array)) = &argument.expr else {
            return false;
        };
        for item in array.items.iter().flatten() {
            let Node::ExprArrayItem(item) = item else {
                return false;
            };
            if item.val.is_none() && item.ellipsis_tkn.is_none() {
                continue;
            }
            if item.ampersand_tkn.is_some() || !is_string_key(item.key.as_ref(), constants) {
                return false;
            }
            count += 1;
        }
    }
    count > 0
}

/// Whether an item has no key, or a string literal key, direct or through a
/// `self::` constant, PHP keeps as a string.
fn is_string_key(key: Option<&Node<'_>>, constants: &HashMap<&str, &str>) -> bool {
    let Some(key) = key else {
        return true;
    };
    let value = match key {
        Node::ExprClassConstFetch(fetch) => self_constant(fetch, constants),
        _ => funccall::plain_string(key),
    };
    value.is_some_and(|value| !is_integer_key(value))
}

/// The value of a `self::NAME` constant of the enclosing class.
fn self_constant<'c>(fetch: &ExprClassConstFetch<'_>, constants: &HashMap<&str, &'c str>) -> Option<&'c str> {
    let Some(Node::Name(class_name)) = &fetch.class else {
        return None;
    };
    let Some([Node::NamePart(part)]) = class_name.parts.as_deref() else {
        return None;
    };
    if !text(part.value).eq_ignore_ascii_case("self") {
        return None;
    }
    constants.get(identifier_name(fetch.r#const.as_ref())?).copied()
}

/// Matches `^(0|-?[1-9][0-9]*)$`, the string keys PHP casts to an integer key.
fn is_integer_key(key: &str) -> bool {
    if key == "0" {
        return true;
    }
    let digits = key.strip_prefix('-').unwrap_or(key);
    let bytes = digits.as_bytes();
    !bytes.is_empty() && bytes[0] != b'0' && bytes.iter().all(u8::is_ascii_digit)
}

/// Builds `[item, item, ...]` on one line, in the call's place.
fn new_array<'a>(arena: &'a Arena, call: &mut ExprFunctionCall<'a>, leading: tokens::Trivia<'a>) -> Node<'a> {
    let mut items = Vec::new_in(arena);
    let mut separators = Vec::new_in(arena);
    for argument in call.args.iter_mut().flatten() {
        let Node::Argument(argument) = argument else {
            continue;
        };
        let Some(Node::ExprArray(array)) = &mut argument.expr else {
            continue;
        };
        for mut item in array.items.take().into_iter().flatten() {
            if let Node::ExprArrayItem(array_item) = &item
                && array_item.val.is_none()
                && array_item.ellipsis_tkn.is_none()
            {
                continue;
            }
            let trivia = if items.is_empty() {
                None
            } else {
                separators.push(tokens::char_token(arena, b','));
                tokens::whitespace(arena, " ")
            };
            set_leading_trivia(arena, &mut item, trivia);
            items.push(item);
        }
    }
    ExprArray {
        open_bracket_tkn: Some(tokens::with_trivia(arena, tokens::char_token(arena, b'['), leading)),
        items: Some(items),
        separator_tkns: (!separators.is_empty()).then_some(separators),
        close_bracket_tkn: Some(tokens::char_token(arena, b']')),
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn rule() -> ArrayMergeLiteralsToArray {
        ArrayMergeLiteralsToArray::new(Some(Version::new(8, 0)))
    }

    #[test]
    fn merges_list_literals() {
        assert_rule(
            &rule(),
            "<?php\nreturn array_merge([$value], [$value2]);",
            "<?php\nreturn [$value, $value2];",
        );
    }

    #[test]
    fn merges_string_keyed_literals() {
        assert_rule(
            &rule(),
            "<?php\n$result = array_merge(['results' => []], ['query' => $query, 'type' => $type]);",
            "<?php\n$result = ['results' => [], 'query' => $query, 'type' => $type];",
        );
    }

    #[test]
    fn merges_a_multi_line_call_with_a_spread_onto_one_line() {
        assert_rule(
            &rule(),
            "<?php\n$values = array_merge(\n    [\n        ['foo' => 'bar'],\n        ...$this->items(),\n    ]\n);",
            "<?php\n$values = [['foo' => 'bar'], ...$this->items()];",
        );
    }

    #[test]
    fn merges_long_array_syntax() {
        assert_rule(
            &rule(),
            "<?php\n$values = \\array_merge(array(1), array(2));",
            "<?php\n$values = [1, 2];",
        );
    }

    #[test]
    fn keeps_a_non_literal_argument() {
        let source = "<?php\nreturn array_merge(self::LOOP_NODES, [1]);";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn keeps_an_integer_key_array_merge_renumbers() {
        let source = "<?php\nreturn array_merge([5 => 'a'], ['7' => 'b']);";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn keeps_a_computed_key() {
        let source = "<?php\nreturn array_merge([$key => 'a']);";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn keeps_integer_keys() {
        let source = r"<?php
final class SkipIntegerKeys
{
    private const int DRAFT = 1;

    private const int PAID = 2;

    public function literal()
    {
        return array_merge([1 => 'first'], [1 => 'second']);
    }

    public function constant()
    {
        return array_merge([self::DRAFT => 'Draft', self::PAID => 'Paid'], [self::PAID => 'Paid online']);
    }

    public function numericString()
    {
        return array_merge(['5' => 'first'], ['5' => 'second']);
    }

    public function single()
    {
        return array_merge([5 => 'first', 'second']);
    }

    public function possiblyNumeric(string $first, int $second)
    {
        return array_merge([$first => 'first'], [$second => 'second']);
    }
}";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn keeps_an_unpacked_argument() {
        let source = "<?php\nreturn array_merge([], ...[$first, $second]);";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn merges_string_constant_keys() {
        assert_rule(
            &rule(),
            r"<?php
final class StringConstantKeys
{
    private const string NAME = 'name';

    public function run()
    {
        return array_merge([self::NAME => 'first', 'plain'], [self::NAME => 'second', 'another']);
    }
}",
            r"<?php
final class StringConstantKeys
{
    private const string NAME = 'name';

    public function run()
    {
        return [self::NAME => 'first', 'plain', self::NAME => 'second', 'another'];
    }
}",
        );
    }

    #[test]
    fn keeps_a_numeric_string_constant_key() {
        let source = "<?php\nclass A\n{\n    const KEY = '5';\n\n    function run()\n    {\n        return array_merge([self::KEY => 1]);\n    }\n}";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn keeps_a_constant_key_of_another_class() {
        let source = "<?php\nclass A\n{\n    const KEY = 'a';\n\n    function run()\n    {\n        return array_merge([B::KEY => 1]);\n    }\n}";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn keeps_a_by_reference_item() {
        let source = "<?php\nreturn array_merge([&$value]);";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn keeps_empty_arrays() {
        let source = "<?php\nreturn array_merge([], []);";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn keeps_a_comment() {
        let source = "<?php\nreturn array_merge([1], /* two */ [2]);";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn keeps_a_namespaced_function() {
        let source = "<?php\nreturn Foo\\array_merge([1], [2]);";
        assert_rule(&rule(), source, source);
    }
}
