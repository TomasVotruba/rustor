//! Rewrites a cast written with one keyword to another keyword of the same
//! cast, a port of Rector's RenameCastRector.

use php_parser::ast::Node;
use php_parser::token::Token;
use serde_json::Value;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::tokens::{self, whitespace_only};

/// Per php-parser cast class, the keyword of each kind constant; index 0 is
/// unused, as the kinds start at 1. A cast class with no kinds never matches.
const CAST_KEYWORDS: [(&str, &[&str]); 8] = [
    ("PhpParser\\Node\\Expr\\Cast\\Double", &["", "double", "float", "real"]),
    ("PhpParser\\Node\\Expr\\Cast\\Int_", &["", "int", "integer"]),
    ("PhpParser\\Node\\Expr\\Cast\\String_", &["", "string", "binary"]),
    ("PhpParser\\Node\\Expr\\Cast\\Bool_", &["", "bool", "boolean"]),
    ("PhpParser\\Node\\Expr\\Cast\\Array_", &[]),
    ("PhpParser\\Node\\Expr\\Cast\\Object_", &[]),
    ("PhpParser\\Node\\Expr\\Cast\\Unset_", &[]),
    ("PhpParser\\Node\\Expr\\Cast\\Void_", &[]),
];

/// Rector's RenameCast value object as dump-config renders it.
struct RenameCastValue {
    from_cast_expr_class: String,
    from_cast_kind: i64,
    to_cast_kind: i64,
}

/// Rewrites each cast matching a configured class and kind to the configured
/// kind.
#[derive(Default)]
pub struct RenameCast {
    rename_casts: Vec<RenameCastValue>,
}

impl RenameCast {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads the list of RenameCast value objects.
    pub fn configure(&mut self, configuration: &str) -> Result<(), String> {
        let trimmed = configuration.trim();
        let items: Vec<Value> = if trimmed.is_empty() || trimmed == "null" {
            Vec::new()
        } else {
            serde_json::from_str(trimmed).map_err(|error| error.to_string())?
        };
        let mut rename_casts = Vec::new();
        for item in items {
            let class = field(&item, "fromCastExprClass")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let class = class.strip_prefix('\\').unwrap_or(class).to_string();
            if keywords(&class).is_none() {
                return Err(format!("{class:?} is not a php-parser cast class"));
            }
            rename_casts.push(RenameCastValue {
                from_cast_expr_class: class,
                from_cast_kind: field(&item, "fromCastKind").and_then(Value::as_i64).unwrap_or_default(),
                to_cast_kind: field(&item, "toCastKind").and_then(Value::as_i64).unwrap_or_default(),
            });
        }
        self.rename_casts = rename_casts;
        Ok(())
    }
}

/// A JSON object field, its key matched case-insensitively as Go's decoder
/// does.
fn field<'v>(item: &'v Value, name: &str) -> Option<&'v Value> {
    item.as_object()?
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value)
}

fn keywords(class: &str) -> Option<&'static [&'static str]> {
    CAST_KEYWORDS
        .iter()
        .find(|(name, _)| *name == class)
        .map(|(_, keywords)| *keywords)
}

impl Rule for RenameCast {
    fn name(&self) -> &'static str {
        "rename-cast"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self.rename_casts.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Some((class, cast_token, expr)) = cast_parts(node) else {
                return true;
            };
            let Some(current) = *cast_token else {
                return true;
            };
            let keywords = keywords(class).unwrap_or_default();
            let kind = cast_kind(current, keywords);
            for cast in &self.rename_casts {
                if cast.from_cast_expr_class != class || cast.from_cast_kind != kind {
                    continue;
                }
                let Some(keyword) = usize::try_from(cast.to_cast_kind)
                    .ok()
                    .filter(|&index| index >= 1)
                    .and_then(|index| keywords.get(index))
                else {
                    return true;
                };
                // Rector reprints the cast as "(keyword) " followed by its expression
                *cast_token = Some(tokens::with_value(arena, current, &format!("({keyword})")));
                changed = true;
                if let Some(expr) = expr
                    && leading_token(expr).is_some_and(|leading| whitespace_only(leading.free_floating))
                {
                    set_leading_trivia(arena, expr, tokens::whitespace(arena, " "));
                }
                return true;
            }
            true
        });
        changed
    }
}

type CastParts<'t, 'a> = (&'static str, &'t mut Option<&'a Token<'a>>, Option<&'t mut Node<'a>>);

/// The php-parser class of a cast node, its cast token slot and its
/// expression.
fn cast_parts<'t, 'a>(node: &'t mut Node<'a>) -> Option<CastParts<'t, 'a>> {
    Some(match node {
        Node::ExprCastDouble(cast) => (
            "PhpParser\\Node\\Expr\\Cast\\Double",
            &mut cast.cast_tkn,
            cast.expr.as_mut(),
        ),
        Node::ExprCastInt(cast) => (
            "PhpParser\\Node\\Expr\\Cast\\Int_",
            &mut cast.cast_tkn,
            cast.expr.as_mut(),
        ),
        Node::ExprCastString(cast) => (
            "PhpParser\\Node\\Expr\\Cast\\String_",
            &mut cast.cast_tkn,
            cast.expr.as_mut(),
        ),
        Node::ExprCastBool(cast) => (
            "PhpParser\\Node\\Expr\\Cast\\Bool_",
            &mut cast.cast_tkn,
            cast.expr.as_mut(),
        ),
        Node::ExprCastArray(cast) => (
            "PhpParser\\Node\\Expr\\Cast\\Array_",
            &mut cast.cast_tkn,
            cast.expr.as_mut(),
        ),
        Node::ExprCastObject(cast) => (
            "PhpParser\\Node\\Expr\\Cast\\Object_",
            &mut cast.cast_tkn,
            cast.expr.as_mut(),
        ),
        Node::ExprCastUnset(cast) => (
            "PhpParser\\Node\\Expr\\Cast\\Unset_",
            &mut cast.cast_tkn,
            cast.expr.as_mut(),
        ),
        Node::ExprCastVoid(cast) => (
            "PhpParser\\Node\\Expr\\Cast\\Void_",
            &mut cast.cast_tkn,
            cast.expr.as_mut(),
        ),
        _ => return None,
    })
}

/// The kind php-parser assigns a cast from its keyword, or 0 for a cast class
/// with no kinds.
fn cast_kind(cast_token: &Token<'_>, keywords: &[&str]) -> i64 {
    let keyword = text(cast_token.value)
        .trim_matches(|character| matches!(character, '(' | ')' | ' ' | '\t' | '\r' | '\n'))
        .to_lowercase();
    (1..keywords.len())
        .find(|&kind| keywords[kind] == keyword)
        .and_then(|kind| i64::try_from(kind).ok())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::{Config, parse};

    use super::RenameCast;
    use rustor_base::rector::{FileContext, Rule};
    use rustor_base::testing::print;

    const CONFIGURATION: &str = r#"[
	{"@class": "Rector\\Renaming\\ValueObject\\RenameCast", "fromCastExprClass": "PhpParser\\Node\\Expr\\Cast\\Double", "fromCastKind": 3, "toCastKind": 2},
	{"@class": "Rector\\Renaming\\ValueObject\\RenameCast", "fromCastExprClass": "PhpParser\\Node\\Expr\\Cast\\Double", "fromCastKind": 1, "toCastKind": 2},
	{"@class": "Rector\\Renaming\\ValueObject\\RenameCast", "fromCastExprClass": "PhpParser\\Node\\Expr\\Cast\\Int_", "fromCastKind": 2, "toCastKind": 1}
]"#;

    /// (real) is gone from PHP 8, so parse as 7.4.
    fn apply_and_print(rule: &RenameCast, source: &str) -> String {
        let arena = Arena::new();
        let config = Config {
            version: Some(Version::new(7, 4)),
        };
        let result = parse(&arena, source.as_bytes(), config).expect("supported version");
        assert!(result.errors.is_empty(), "parse errors: {:?}", result.errors);
        let mut root = result.root.expect("root node");
        let context = FileContext::new(&arena, &mut root);
        let before = print(&root);
        let changed = rule.apply(&mut root, &context);
        let after = print(&root);
        assert!(
            changed || before == after,
            "the rule changed the tree but reported no change"
        );
        after
    }

    #[test]
    fn applies() {
        let cases = [
            // renames real and double casts to float
            (
                "<?php\n$real = (real) $real;\n$double = (double) $double;",
                "<?php\n$real = (float) $real;\n$double = (float) $double;",
            ),
            // keeps the parentheses of the cast expression
            ("<?php return (integer) ($i * $i);", "<?php return (int) ($i * $i);"),
            // leaves an already wanted kind alone
            ("<?php return (int) ($i * $i);", "<?php return (int) ($i * $i);"),
            // prints the new keyword as Rector does
            ("<?php $a = ( Integer )$b;", "<?php $a = (int) $b;"),
            // leaves an unconfigured cast class alone
            ("<?php $a = (boolean) $b;", "<?php $a = (boolean) $b;"),
        ];
        for (source, expected) in cases {
            let mut rule = RenameCast::new();
            rule.configure(CONFIGURATION).expect("configuration");
            let actual = apply_and_print(&rule, source);
            assert_eq!(actual, expected, "\nexpected:\n{expected}\n\ngot:\n{actual}");
        }
    }

    #[test]
    fn without_configuration_changes_nothing() {
        let source = "<?php $a = (real) $b;";
        assert_eq!(apply_and_print(&RenameCast::new(), source), source);
    }

    #[test]
    fn configure_rejects_an_unknown_cast_class() {
        let result = RenameCast::new().configure(
            r#"[{"fromCastExprClass": "PhpParser\\Node\\Expr\\Variable", "fromCastKind": 1, "toCastKind": 2}]"#,
        );
        assert!(result.is_err());
    }
}
