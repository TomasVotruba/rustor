//! Turns a string passed to assert(), deprecated in PHP 7.2, into the code it
//! holds: `assert('$value > 0')` becomes `assert($value > 0)`. Only a string
//! holding a single expression statement is unwrapped; a double-quoted one
//! only when it holds no escape or `$`.

use php_parser::ast::{Arena, Node};
use php_parser::version::Version;
use php_parser::{Config, parse};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::{funccall, nodewalk};

/// Unwraps a string assertion into the expression it holds.
#[derive(Default)]
pub struct StringsAssertNaked {
    php_version: Option<Version>,
}

impl StringsAssertNaked {
    pub fn with_version(php_version: Option<Version>) -> Self {
        StringsAssertNaked { php_version }
    }

    /// Parses code holding exactly one expression statement.
    fn parse_expression<'a>(&self, arena: &'a Arena, code: &str) -> Option<Node<'a>> {
        let source = arena.alloc_str(&format!("<?php {code};"));
        let config = Config {
            version: Some(self.php_version.unwrap_or(Version::new(8, 4))),
        };
        let parsed = parse(arena, source.as_bytes(), config).ok()?;
        if !parsed.errors.is_empty() {
            return None;
        }
        let Some(Node::Root(root)) = parsed.root else {
            return None;
        };
        let mut statements = root.stmts.take()?;
        if statements.len() != 1 {
            return None;
        }
        let Some(Node::StmtExpression(expression)) = statements.pop() else {
            return None;
        };
        expression.expr.take()
    }
}

impl Rule for StringsAssertNaked {
    fn name(&self) -> &'static str {
        "strings-assert-naked"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["assert"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 2)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let Node::ExprFunctionCall(call) = node else {
                return true;
            };
            if !funccall::single_name_part(call.function.as_ref())
                .is_some_and(|part| text(part.value).eq_ignore_ascii_case("assert"))
            {
                return true;
            }
            let Some(Node::Argument(argument)) = call.args.as_mut().and_then(|args| args.first_mut()) else {
                return true;
            };
            if argument.name.is_some() || argument.variadic_tkn.is_some() {
                return true;
            }
            let Some(code) = argument.expr.as_ref().and_then(string_value) else {
                return true;
            };
            let Some(mut expr) = self.parse_expression(arena, &code) else {
                return true;
            };
            let trivia = argument
                .expr
                .as_ref()
                .and_then(nodewalk::leading_token)
                .and_then(|leading| leading.free_floating);
            nodewalk::set_leading_trivia(arena, &mut expr, trivia);
            argument.expr = Some(expr);
            changed = true;
            true
        });
        changed
    }
}

/// Decodes a single-quoted string, or a double-quoted one free of escapes and `$`.
fn string_value(expr: &Node<'_>) -> Option<String> {
    let Node::ScalarString(literal) = expr else {
        return None;
    };
    if literal.minus_tkn.is_some() {
        return None;
    }
    let raw = text(literal.value);
    let bytes = raw.as_bytes();
    if bytes.len() < 2 || bytes[0] != bytes[bytes.len() - 1] {
        return None;
    }
    let content = &raw[1..raw.len() - 1];
    match bytes[0] {
        b'\'' => {
            let mut decoded = String::with_capacity(content.len());
            let mut characters = content.chars().peekable();
            while let Some(character) = characters.next() {
                if character == '\\'
                    && let Some(&next) = characters.peek()
                    && (next == '\\' || next == '\'')
                {
                    decoded.push(next);
                    characters.next();
                    continue;
                }
                decoded.push(character);
            }
            Some(decoded)
        }
        b'"' if !content.contains(['\\', '$']) => Some(content.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::StringsAssertNaked;
    use rustor_base::testing::assert_rule;

    fn assert(source: &str, expected: &str) {
        assert_rule(&StringsAssertNaked::default(), source, expected);
    }

    #[test]
    fn unwraps_a_single_quoted_assertion() {
        assert(
            "<?php\nassert('is_string($value) && $value !== \\'\\'');\n",
            "<?php\nassert(is_string($value) && $value !== '');\n",
        );
    }

    #[test]
    fn unwraps_a_double_quoted_assertion_and_keeps_the_message() {
        assert(
            "<?php\nassert(\"true === true\", 'message');\n",
            "<?php\nassert(true === true, 'message');\n",
        );
    }

    #[test]
    fn skips_a_double_quoted_string_with_an_escape() {
        assert(
            "<?php\nassert(\"strlen('\\n') === 1\");\n",
            "<?php\nassert(\"strlen('\\n') === 1\");\n",
        );
    }

    #[test]
    fn skips_several_statements() {
        assert(
            "<?php\nassert('first(); second()');\n",
            "<?php\nassert('first(); second()');\n",
        );
    }

    #[test]
    fn skips_invalid_code() {
        assert(
            "<?php\nassert('not valid code (');\n",
            "<?php\nassert('not valid code (');\n",
        );
    }

    #[test]
    fn skips_a_non_string_assertion() {
        assert("<?php\nassert($value);\n", "<?php\nassert($value);\n");
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php\nassert('true === true');\n";
        assert_rule(
            &StringsAssertNaked::with_version(Some(Version::new(7, 1))),
            source,
            source,
        );
    }
}
