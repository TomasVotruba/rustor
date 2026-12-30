//! Changes `formatLocalized()`, removed in Carbon 3, to `translatedFormat()` with a `date()` format - port of Rector's
//! FormatLocalizedToTranslatedFormatRector.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, IntoNode, Node, ScalarString};
use php_parser::token::TokenId;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::string_value;
use rustor_base::rule::internal::carbontype::is_carbon_or_null;
use rustor_base::rule::internal::nodeutil::{identifier_name, move_leading_trivia, node_id};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::symfony::rename;
use rustor_base::rule::internal::{phpstring, scope, tokens};

/// Turns `$date->formatLocalized('%A %d %B %Y')` into `$date->translatedFormat('l d F Y')`.
#[derive(Default)]
pub struct FormatLocalizedToTranslatedFormat {
    class_registry: Option<Arc<Registry>>,
}

impl FormatLocalizedToTranslatedFormat {
    /// Also reads the classes and types other files declare.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        FormatLocalizedToTranslatedFormat {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for FormatLocalizedToTranslatedFormat {
    fn name(&self) -> &'static str {
        "format-localized-to-translated-format"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["formatlocalized"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        // the date() format of each call to change
        let mut formats: HashMap<usize, String> = HashMap::new();
        {
            let tree = &*root;
            let types = context.object_types(tree, self.class_registry.as_deref());
            scope::walk(tree, &mut |node, scope| {
                let (var, method, args) = match node {
                    Node::ExprMethodCall(call) => (&call.var, &call.method, &call.args),
                    Node::ExprNullsafeMethodCall(call) => (&call.var, &call.method, &call.args),
                    _ => return,
                };
                if identifier_name(method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("formatLocalized"))
                    && let Some(Node::Argument(argument)) = args.as_deref().and_then(|args| args.first())
                    && let Some(format) = argument.expr.as_ref().and_then(string_value)
                    && let Some(format) = String::from_utf8(format).ok().as_deref().and_then(date_format)
                    && var.as_ref().is_some_and(|var| is_carbon_or_null(&types, var, scope))
                {
                    formats.insert(node_id(node), format);
                }
            });
        }
        if formats.is_empty() {
            return false;
        }

        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let Some(format) = formats.get(&node_id(node)) else {
                return true;
            };
            let (method, args) = match node {
                Node::ExprMethodCall(call) => (&mut call.method, &mut call.args),
                Node::ExprNullsafeMethodCall(call) => (&mut call.method, &mut call.args),
                _ => return true,
            };
            if let Some(method) = method {
                rename(arena, method, "translatedFormat");
            }
            if let Some(Node::Argument(argument)) = args.as_mut().and_then(|args| args.first_mut())
                && let Some(old) = &argument.expr
            {
                let mut literal = string_literal(arena, format);
                move_leading_trivia(arena, old, &mut literal);
                argument.expr = Some(literal);
            }
            true
        });
        true
    }
}

fn string_literal<'a>(arena: &'a Arena, value: &str) -> Node<'a> {
    let raw = String::from_utf8_lossy(&phpstring::encode(value.as_bytes(), b'\'')).into_owned();
    let token = tokens::token(arena, TokenId::T_CONSTANT_ENCAPSED_STRING, &raw);
    ScalarString {
        string_tkn: Some(token),
        value: token.value,
        ..Default::default()
    }
    .node(arena)
}

/// The `date()` format of a `strftime()` one, none when a conversion has no exact match.
fn date_format(strftime_format: &str) -> Option<String> {
    let mut format = String::new();
    let mut characters = strftime_format.chars();
    while let Some(character) = characters.next() {
        if character == '%' {
            format.push_str(date_part(characters.next()?)?);
            continue;
        }
        // plain letters have a meaning in date(), escape them
        if character.is_ascii_alphabetic() || character == '\\' {
            format.push('\\');
        }
        format.push(character);
    }
    Some(format)
}

/// Conversions without an exact match, e.g. %c, %x, %X or %j, are left out.
fn date_part(conversion: char) -> Option<&'static str> {
    Some(match conversion {
        // day
        'a' => "D",
        'A' => "l",
        'd' => "d",
        'e' => "j",
        'u' => "N",
        'w' => "w",
        // week
        'V' => "W",
        'G' => "o",
        // month
        'b' | 'h' => "M",
        'B' => "F",
        'm' => "m",
        // year
        'y' => "y",
        'Y' => "Y",
        // time
        'H' => "H",
        'k' => "G",
        'I' => "h",
        'l' => "g",
        'M' => "i",
        'S' => "s",
        'p' => "A",
        'P' => "a",
        'R' => "H:i",
        'T' => "H:i:s",
        'z' => "O",
        'Z' => "T",
        // date and time
        'D' => "m/d/y",
        'F' => "Y-m-d",
        's' => "U",
        '%' => "%",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn in_method(params: &str, body: &str) -> String {
        format!("<?php\nuse Carbon\\CarbonInterface;\nclass A {{ function run({params}) {{ {body} }} }}\n")
    }

    fn check(params: &str, body: &str, expected: &str) {
        assert_rule(
            &FormatLocalizedToTranslatedFormat::default(),
            &in_method(params, body),
            &in_method(params, expected),
        );
    }

    #[test]
    fn converts_the_format() {
        check(
            "CarbonInterface $date",
            "return $date->formatLocalized('%A %d %B %Y');",
            "return $date->translatedFormat('l d F Y');",
        );
    }

    #[test]
    fn escapes_letters() {
        check(
            "CarbonInterface $date",
            "return $date->formatLocalized('%e de %B, 100%% %H:%M');",
            r"return $date->translatedFormat('j \d\e F, 100% H:i');",
        );
    }

    #[test]
    fn converts_a_nullsafe_call() {
        check(
            "?CarbonInterface $date",
            "return $date?->formatLocalized('%F');",
            "return $date?->translatedFormat('Y-m-d');",
        );
    }

    #[test]
    fn keeps_unknown_formats_and_types() {
        for (params, body) in [
            ("CarbonInterface $date", "$date->formatLocalized('%c');"),
            ("CarbonInterface $date", "$date->formatLocalized('%d %');"),
            (
                "CarbonInterface $date, string $format",
                "$date->formatLocalized($format);",
            ),
            ("$date", "$date->formatLocalized('%d');"),
        ] {
            check(params, body, body);
        }
    }
}
