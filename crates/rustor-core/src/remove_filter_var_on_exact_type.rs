//! Unwraps `filter_var($value, FILTER_VALIDATE_INT)` to `$value` when $value
//! is already an int, and the same for FILTER_VALIDATE_FLOAT on a float and
//! FILTER_VALIDATE_BOOL(EAN) on a bool. The value's native type must be
//! certain, and a call with options or flags is left alone.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Node, StmtClass};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::{self, adopt_leading_trivia, single_name_part};
use rustor_base::rule::internal::nativetype::{Kind, LazyResolver, Resolver};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{inspect, replace};

/// Removes filter_var() calls that cannot change their value.
#[derive(Default)]
pub struct RemoveFilterVarOnExactType;

impl RemoveFilterVarOnExactType {
    pub fn new() -> Self {
        RemoveFilterVarOnExactType
    }
}

impl Rule for RemoveFilterVarOnExactType {
    fn name(&self) -> &'static str {
        "remove-filter-var-on-exact-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["filter_var"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut unwrapped = HashSet::new();
        {
            let resolver = LazyResolver::new(root);
            let constant_kinds = self_constant_kinds(root, &resolver);
            inspect(root, &mut |node| {
                if is_unwrappable(node, &resolver, &constant_kinds) {
                    unwrapped.insert(address(node));
                }
                true
            });
        }
        if unwrapped.is_empty() {
            return false;
        }
        let arena = context.arena;
        replace(root, &mut |node| {
            if !unwrapped.contains(&address(node)) {
                return None;
            }
            let Node::ExprFunctionCall(call) = node else {
                return None;
            };
            let mut value = funccall::take_argument_expressions(call).into_iter().next()?;
            adopt_leading_trivia(arena, &mut value, node);
            Some(value)
        });
        true
    }
}

/// The kind each validate filter passes through as is.
fn filter_kind(name: &str) -> Option<Kind> {
    match name {
        "FILTER_VALIDATE_INT" => Some(Kind::Int),
        "FILTER_VALIDATE_FLOAT" => Some(Kind::Float),
        "FILTER_VALIDATE_BOOLEAN" | "FILTER_VALIDATE_BOOL" => Some(Kind::Bool),
        _ => None,
    }
}

fn is_unwrappable(node: &Node<'_>, resolver: &Resolver<'_, '_>, constant_kinds: &HashMap<usize, Kind>) -> bool {
    let Some(call) = funccall::named(node, "filter_var", 2) else {
        return false;
    };
    let arguments = call.args.as_deref().unwrap_or_default();
    let (Some(Node::Argument(value)), Some(Node::Argument(filter))) = (arguments.first(), arguments.get(1)) else {
        return false;
    };
    let Some(Node::ExprConstFetch(filter)) = &filter.expr else {
        return false;
    };
    let Some(part) = single_name_part(filter.r#const.as_ref()) else {
        return false;
    };
    let Some(filter_kind) = filter_kind(text(part.value)) else {
        return false;
    };
    let Some(value) = &value.expr else {
        return false;
    };
    let kind = match value {
        Node::ExprClassConstFetch(_) => constant_kinds.get(&address(value)).copied().unwrap_or_default(),
        _ => resolver.kind(value),
    };
    kind == filter_kind
}

/// Types each `self::NAME` fetch of a constant the enclosing class declares
/// with a value of a known kind.
fn self_constant_kinds(root: &Node<'_>, resolver: &Resolver<'_, '_>) -> HashMap<usize, Kind> {
    let mut kinds = HashMap::new();
    inspect(root, &mut |node| {
        let Node::StmtClass(class) = node else {
            return true;
        };
        let declared = declared_constant_kinds(class, resolver);
        if declared.is_empty() {
            return true;
        }
        for statement in class.stmts.iter().flatten() {
            inspect(statement, &mut |child| match child {
                Node::StmtClass(_) => false,
                Node::ExprClassConstFetch(fetch) => {
                    if is_self(fetch.class.as_ref())
                        && let Some(Node::Identifier(identifier)) = &fetch.r#const
                        && let Some(kind) = declared.get(text(identifier.value))
                    {
                        kinds.insert(address(child), *kind);
                    }
                    true
                }
                _ => true,
            });
        }
        true
    });
    kinds
}

fn declared_constant_kinds(class: &StmtClass<'_>, resolver: &Resolver<'_, '_>) -> HashMap<String, Kind> {
    let mut declared = HashMap::new();
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassConstList(constant_list) = statement else {
            continue;
        };
        for constant in constant_list.consts.iter().flatten() {
            let Node::StmtConstant(constant) = constant else {
                continue;
            };
            let Some(Node::Identifier(name)) = &constant.name else {
                continue;
            };
            let kind = constant
                .expr
                .as_ref()
                .map(|expr| resolver.kind(expr))
                .unwrap_or_default();
            if kind != Kind::Unknown {
                declared.insert(text(name.value).to_string(), kind);
            }
        }
    }
    declared
}

fn is_self(class: Option<&Node<'_>>) -> bool {
    let Some(Node::Name(name)) = class else {
        return false;
    };
    matches!(name.parts.as_deref(), Some([Node::NamePart(part)]) if text(part.value).eq_ignore_ascii_case("self"))
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

#[cfg(test)]
mod tests {
    use super::RemoveFilterVarOnExactType;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveFilterVarOnExactType::new(), source, expected);
    }

    #[test]
    fn unwraps_an_int_parameter() {
        check(
            "<?php
function run(int $number) {
    return filter_var($number, FILTER_VALIDATE_INT);
}
",
            "<?php
function run(int $number) {
    return $number;
}
",
        );
    }

    #[test]
    fn unwraps_a_self_constant_of_int_value() {
        check(
            "<?php
final class Numbers {
    private const NUMBER = 123;
    public function run() {
        return filter_var(self::NUMBER, FILTER_VALIDATE_INT);
    }
}
",
            "<?php
final class Numbers {
    private const NUMBER = 123;
    public function run() {
        return self::NUMBER;
    }
}
",
        );
    }

    #[test]
    fn unwraps_a_bool_parameter_with_the_bool_filter() {
        check(
            "<?php
function run(bool $flag) {
    $result = \\filter_var($flag, \\FILTER_VALIDATE_BOOL);
}
",
            "<?php
function run(bool $flag) {
    $result = $flag;
}
",
        );
    }

    #[test]
    fn keeps_another_filter() {
        let source = "<?php
function run(int $value) {
    return filter_var($value, FILTER_VALIDATE_EMAIL);
}
";
        check(source, source);
    }

    #[test]
    fn keeps_a_docblock_only_type() {
        let source = "<?php
/**
 * @param int $value
 */
function run($value) {
    return filter_var($value, FILTER_VALIDATE_INT);
}
";
        check(source, source);
    }

    #[test]
    fn keeps_a_call_with_options() {
        let source = "<?php
function run(int $value, array $options) {
    return filter_var($value, FILTER_VALIDATE_INT, $options);
}
";
        check(source, source);
    }

    #[test]
    fn keeps_a_numeric_string() {
        let source = "<?php
function run() {
    return filter_var('0755', FILTER_VALIDATE_INT);
}
";
        check(source, source);
    }

    #[test]
    fn keeps_a_constant_of_a_parent_class() {
        let source = "<?php
final class Numbers extends Base {
    public function run() {
        return filter_var(self::NUMBER, FILTER_VALIDATE_INT);
    }
}
";
        check(source, source);
    }
}
