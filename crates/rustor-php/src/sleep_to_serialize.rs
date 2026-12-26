//! Turns `__sleep()`, deprecated in PHP 8.5, into `__serialize(): array`, each
//! returned property name becoming a `'name' => $this->name` pair. The method
//! must return a literal array of plain property name strings on every path.

use std::collections::HashSet;

use php_parser::ast::{Arena, ExprArray, ExprPropertyFetch, ExprVariable, IntoNode, Node, StmtClass, StmtClassMethod};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{identifier, node_id, text};
use rustor_base::rule::internal::{funccall, methodreturn, nodewalk, tokens};

/// Turns `__sleep()` into `__serialize()`.
#[derive(Default)]
pub struct SleepToSerialize {
    php_version: Option<Version>,
}

impl SleepToSerialize {
    pub fn with_version(php_version: Option<Version>) -> Self {
        SleepToSerialize { php_version }
    }
}

impl Rule for SleepToSerialize {
    fn name(&self) -> &'static str {
        "sleep-to-serialize"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["__sleep"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 5)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if method_index(class, "__serialize").is_some() {
                return true;
            }
            if let Some(index) = method_index(class, "__sleep")
                && let Some(Node::StmtClassMethod(sleep)) = class.stmts.as_mut().and_then(|stmts| stmts.get_mut(index))
            {
                changed |= convert(arena, sleep);
            }
            true
        });
        changed
    }
}

/// The position of the class's own method of the given name.
fn method_index(class: &StmtClass<'_>, name: &str) -> Option<usize> {
    class.stmts.iter().flatten().position(|statement| {
        matches!(statement, Node::StmtClassMethod(method)
            if matches!(&method.name, Some(Node::Identifier(identifier)) if text(identifier.value).eq_ignore_ascii_case(name)))
    })
}

/// Rewrites a `__sleep()` whose every return is an array of property names, at
/// least one of them non-empty.
fn convert<'a>(arena: &'a Arena, sleep: &mut StmtClassMethod<'a>) -> bool {
    let Some(arrays) = sleep.stmt.as_ref().and_then(property_name_arrays) else {
        return false;
    };
    if let Some(body) = sleep.stmt.as_mut() {
        nodewalk::inspect_mut(body, &mut |node| {
            if arrays.contains(&node_id(node))
                && let Node::ExprArray(array) = node
            {
                for item in array.items.iter_mut().flatten() {
                    if let Node::ExprArrayItem(item) = item {
                        pair_with_property(arena, item);
                    }
                }
            }
            true
        });
    }

    if let Some(Node::Identifier(name)) = sleep.name.as_mut() {
        let value: &'a str = arena.alloc_str("__serialize");
        name.value = Some(value.as_bytes());
        if let Some(token) = name.identifier_tkn {
            name.identifier_tkn = Some(tokens::with_value(arena, token, "__serialize"));
        }
    }
    if sleep.colon_tkn.is_none() {
        sleep.colon_tkn = Some(tokens::char_token(arena, b':'));
    }
    sleep.return_type = Some(methodreturn::type_identifier(arena, "array"));
    true
}

/// The non-empty returned arrays, by address, when every return of the body is
/// an array of property names and at least one is non-empty.
fn property_name_arrays(body: &Node<'_>) -> Option<HashSet<usize>> {
    if !matches!(body, Node::StmtStmtList(_))
        || methodreturn::contains_yield(body)
        || !methodreturn::always_returns(body)
    {
        return None;
    }
    let returns = methodreturn::collect_returns(body);
    if returns.is_empty() {
        return None;
    }
    let mut arrays = HashSet::new();
    for return_statement in returns {
        let Some(expr @ Node::ExprArray(array)) = return_statement.expr.as_ref() else {
            return None;
        };
        if !only_property_names(array) {
            return None;
        }
        if array.items.as_ref().is_some_and(|items| !items.is_empty()) {
            arrays.insert(node_id(expr));
        }
    }
    (!arrays.is_empty()).then_some(arrays)
}

/// Whether every item of the array is a keyless plain string naming a property.
fn only_property_names(array: &ExprArray<'_>) -> bool {
    array.items.iter().flatten().all(|item| {
        let Node::ExprArrayItem(array_item) = item else {
            return false;
        };
        if array_item.key.is_some() || array_item.ellipsis_tkn.is_some() || array_item.ampersand_tkn.is_some() {
            return false;
        }
        array_item
            .val
            .as_ref()
            .and_then(funccall::plain_string)
            .is_some_and(is_property_name)
            && nodewalk::comment_text(item).is_empty()
    })
}

/// Whether a name matches `^[a-zA-Z_\x80-\xff][a-zA-Z0-9_\x80-\xff]*$`, read
/// per character as Go's regexp does.
fn is_property_name(name: &str) -> bool {
    let allowed = |character: char, first: bool| {
        character.is_ascii_alphabetic()
            || character == '_'
            || ('\u{80}'..='\u{ff}').contains(&character)
            || (!first && character.is_ascii_digit())
    };
    let mut characters = name.chars();
    characters.next().is_some_and(|first| allowed(first, true)) && characters.all(|character| allowed(character, false))
}

/// Turns a `'name'` item into `'name' => $this->name`.
fn pair_with_property<'a>(arena: &'a Arena, item: &mut php_parser::ast::ExprArrayItem<'a>) {
    let Some(name) = item.val.as_ref().and_then(funccall::plain_string) else {
        return;
    };
    let this_token = tokens::with_trivia(
        arena,
        tokens::token(arena, TokenId::T_VARIABLE, "$this"),
        tokens::whitespace(arena, " "),
    );
    let property = ExprPropertyFetch {
        var: Some(
            ExprVariable {
                name: Some(
                    php_parser::ast::Identifier {
                        identifier_tkn: Some(this_token),
                        value: this_token.value,
                        ..Default::default()
                    }
                    .node(arena),
                ),
                ..Default::default()
            }
            .node(arena),
        ),
        object_operator_tkn: Some(tokens::token(arena, TokenId::T_OBJECT_OPERATOR, "->")),
        prop: Some(identifier(arena, TokenId::T_STRING, name)),
        ..Default::default()
    }
    .node(arena);
    item.key = item.val.take();
    item.double_arrow_tkn = Some(tokens::with_trivia(
        arena,
        tokens::token(arena, TokenId::T_DOUBLE_ARROW, "=>"),
        tokens::whitespace(arena, " "),
    ));
    item.val = Some(property);
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::SleepToSerialize;
    use rustor_base::testing::assert_rule;

    fn assert(source: &str, expected: &str) {
        assert_rule(&SleepToSerialize::default(), source, expected);
    }

    #[test]
    fn turns_the_property_names_into_pairs() {
        assert(
            "<?php\nclass User {\n    public function __sleep() {\n        return ['id', 'name'];\n    }\n}\n",
            "<?php\nclass User {\n    public function __serialize(): array {\n        return ['id' => $this->id, 'name' => $this->name];\n    }\n}\n",
        );
    }

    #[test]
    fn converts_every_return() {
        assert(
            "<?php\nclass User {\n    public function __sleep(): ?array {\n        if ($this->short) {\n            return [];\n        }\n        return array('id');\n    }\n}\n",
            "<?php\nclass User {\n    public function __serialize(): array {\n        if ($this->short) {\n            return [];\n        }\n        return array('id' => $this->id);\n    }\n}\n",
        );
    }

    #[test]
    fn converts_a_method_declaring_an_array_return() {
        assert(
            "<?php\nclass User {\n    public function __sleep(): array {\n        return ['id'];\n    }\n}\n",
            "<?php\nclass User {\n    public function __serialize(): array {\n        return ['id' => $this->id];\n    }\n}\n",
        );
    }

    #[test]
    fn keeps_every_return_when_one_names_a_property_by_a_constant() {
        let source = "<?php\nclass User {\n    public function __sleep() {\n        if ($this->id === null) {\n            return ['name'];\n        }\n        return ['id', self::NAME];\n    }\n}\n";
        assert(source, source);
    }

    #[test]
    fn keeps_a_method_returning_something_other_than_names() {
        assert(
            "<?php\nclass User {\n    public function __sleep() {\n        return ['id', $this->extra];\n    }\n}\n",
            "<?php\nclass User {\n    public function __sleep() {\n        return ['id', $this->extra];\n    }\n}\n",
        );
    }

    #[test]
    fn keeps_a_method_that_may_not_return() {
        assert(
            "<?php\nclass User {\n    public function __sleep() {\n        if ($this->id) {\n            return ['id'];\n        }\n    }\n}\n",
            "<?php\nclass User {\n    public function __sleep() {\n        if ($this->id) {\n            return ['id'];\n        }\n    }\n}\n",
        );
    }

    #[test]
    fn keeps_a_class_that_already_serializes() {
        assert(
            "<?php\nclass User {\n    public function __sleep() {\n        return ['id'];\n    }\n    public function __serialize(): array {\n        return [];\n    }\n}\n",
            "<?php\nclass User {\n    public function __sleep() {\n        return ['id'];\n    }\n    public function __serialize(): array {\n        return [];\n    }\n}\n",
        );
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php\nclass User {\n    public function __sleep() {\n        return ['id'];\n    }\n}\n";
        assert_rule(
            &SleepToSerialize::with_version(Some(Version::new(8, 4))),
            source,
            source,
        );
    }
}
