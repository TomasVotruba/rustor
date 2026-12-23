//! Pulls a known class name out of a string calling into it, so
//! `'App\Foo::run()'` becomes `\App\Foo::class . '::run()'`. The concatenation
//! spells the same string: `::class` reads the name exactly as written.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, ExprBinaryConcat, ExprClassConstFetch, IntoNode, Node, ScalarString};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil;
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::tokens::{self, Trivia};

/// Splits `Class::` references out of string literals into `::class`.
#[derive(Default)]
pub struct UseClassKeywordForClassNameResolution {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl UseClassKeywordForClassNameResolution {
    /// Knows the classes declared in the file and, given a registry, those
    /// declared once in the project.
    pub fn with_registry(php_version: Option<Version>, class_registry: Option<Arc<Registry>>) -> Self {
        UseClassKeywordForClassNameResolution {
            php_version,
            class_registry,
        }
    }
}

impl Rule for UseClassKeywordForClassNameResolution {
    fn name(&self) -> &'static str {
        "use-class-keyword-for-class-name-resolution"
    }

    /// Rewrites each single-quoted string naming a known class followed by `::`.
    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        // PHP 5.6 allows a concatenation in a constant expression
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(5, 6)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        let declared_names = collect_declared_names(root);
        let is_known = |class_name: &str| {
            declared_names.contains(&class_name.to_lowercase())
                || self
                    .class_registry
                    .as_ref()
                    .is_some_and(|registry| registry.is_unique(class_name))
        };
        nodewalk::replace_with_parent(
            root,
            &mut |node, parent| {
                matches!(node, Node::ScalarString(string) if split_pieces(string, &is_known).is_some())
                    && is_concat_safe_parent(parent)
            },
            &mut |node| {
                let Node::ScalarString(string) = node else {
                    return None;
                };
                let pieces = split_pieces(string, &is_known)?;
                let trivia = string.string_tkn.and_then(|token| token.free_floating);
                let concat = build_concat(arena, pieces, trivia);
                changed |= concat.is_some();
                concat
            },
        );
        changed
    }
}

/// The slots where a bare `a . b . c` chain reads the same as the one string
/// it replaces: none binds tighter than `.`.
fn is_concat_safe_parent(parent: &Node<'_>) -> bool {
    matches!(
        parent,
        Node::Argument(_)
            | Node::StmtReturn(_)
            | Node::StmtEcho(_)
            | Node::ExprAssign(_)
            | Node::ExprAssignConcat(_)
            | Node::ExprAssignCoalesce(_)
            | Node::ExprArrayItem(_)
            | Node::ExprBinaryConcat(_)
            | Node::ExprBinaryIdentical(_)
            | Node::ExprBinaryNotIdentical(_)
            | Node::ExprBinaryEqual(_)
            | Node::ExprBinaryNotEqual(_)
            | Node::ExprTernary(_)
            | Node::ExprBinaryCoalesce(_)
            | Node::StmtConstant(_)
            | Node::StmtProperty(_)
            | Node::Parameter(_)
            | Node::StmtStaticVar(_)
            | Node::MatchArm(_)
    )
}

/// One operand of the concatenation: a class name or a run of text.
struct Piece {
    text: String,
    is_class: bool,
}

/// Cuts a single-quoted string around every known `Foo\Bar::`. Names are
/// matched on its value, escapes decoded, while each text run keeps its
/// source spelling.
fn split_pieces(string: &ScalarString<'_>, is_known: &dyn Fn(&str) -> bool) -> Option<Vec<Piece>> {
    if string.minus_tkn.is_some() {
        return None;
    }
    let raw = string.string_tkn?.value.unwrap_or_default();
    if raw.len() < 2 || raw[0] != b'\'' || raw[raw.len() - 1] != b'\'' {
        return None;
    }
    let body = &raw[1..raw.len() - 1];
    let (value, raw_offsets) = decode_single_quoted(body);

    let mut pieces = Vec::new();
    let mut text_start = 0;
    let mut index = 0;
    while index + 1 < value.len() {
        if value[index] != b':' || value[index + 1] != b':' {
            index += 1;
            continue;
        }
        let mut name_start = index;
        while name_start > 0 && is_name_byte(value[name_start - 1]) {
            name_start -= 1;
        }
        let class_name = String::from_utf8_lossy(&value[name_start..index]);
        if name_start < text_start || !is_qualified_class_name(&class_name) || !is_known(&class_name) {
            index += 1;
            continue;
        }
        if name_start > text_start {
            pieces.push(Piece {
                text: lossy(&body[raw_offsets[text_start]..raw_offsets[name_start]]),
                is_class: false,
            });
        }
        pieces.push(Piece {
            text: class_name.into_owned(),
            is_class: true,
        });
        text_start = index;
        index += 2;
    }
    if pieces.is_empty() {
        return None;
    }
    if text_start < value.len() {
        pieces.push(Piece {
            text: lossy(&body[raw_offsets[text_start]..]),
            is_class: false,
        });
    }
    Some(pieces)
}

/// The value of a single-quoted string body and, for each value byte, the
/// offset in the body where its spelling starts.
fn decode_single_quoted(body: &[u8]) -> (Vec<u8>, Vec<usize>) {
    let mut value = Vec::with_capacity(body.len());
    let mut raw_offsets = Vec::with_capacity(body.len() + 1);
    let mut index = 0;
    while index < body.len() {
        raw_offsets.push(index);
        if body[index] == b'\\' && matches!(body.get(index + 1), Some(b'\\' | b'\'')) {
            index += 1;
        }
        value.push(body[index]);
        index += 1;
    }
    raw_offsets.push(body.len());
    (value, raw_offsets)
}

fn is_name_byte(character: u8) -> bool {
    character == b'\\' || character == b'_' || character >= 0x80 || character.is_ascii_alphanumeric()
}

/// Whether text is a namespaced name without a leading separator:
/// `\Foo\Bar::class` evaluates to `Foo\Bar`, so a leading one would be lost.
fn is_qualified_class_name(text: &str) -> bool {
    if text.starts_with('\\') || !text.contains('\\') {
        return false;
    }
    text.split('\\')
        .all(|segment| segment.bytes().next().is_some_and(|first| !first.is_ascii_digit()))
}

fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Chains the pieces left to right, the first one taking the string's leading
/// whitespace and comments.
fn build_concat<'a>(arena: &'a Arena, pieces: Vec<Piece>, leading_trivia: Trivia<'a>) -> Option<Node<'a>> {
    let mut chain: Option<Node<'a>> = None;
    for (index, piece) in pieces.into_iter().enumerate() {
        let trivia = if index == 0 {
            leading_trivia
        } else {
            tokens::whitespace(arena, " ")
        };
        let operand = operand_for(arena, &piece, trivia);
        chain = Some(match chain {
            None => operand,
            Some(left) => ExprBinaryConcat {
                left: Some(left),
                op_tkn: Some(tokens::with_trivia(
                    arena,
                    tokens::char_token(arena, b'.'),
                    tokens::whitespace(arena, " "),
                )),
                right: Some(operand),
                ..Default::default()
            }
            .node(arena),
        });
    }
    chain
}

fn operand_for<'a>(arena: &'a Arena, piece: &Piece, trivia: Trivia<'a>) -> Node<'a> {
    if !piece.is_class {
        let quoted: &'a str = arena.alloc_str(&format!("'{}'", piece.text));
        let token: &'a Token<'a> = arena.alloc(Token {
            id: TokenId::T_CONSTANT_ENCAPSED_STRING,
            value: Some(quoted.as_bytes()),
            position: None,
            free_floating: trivia,
        });
        return ScalarString {
            string_tkn: Some(token),
            value: Some(quoted.as_bytes()),
            ..Default::default()
        }
        .node(arena);
    }
    ExprClassConstFetch {
        class: Some(nodeutil::fully_qualified_name(arena, &piece.text, trivia)),
        double_colon_tkn: Some(tokens::token(arena, TokenId::T_PAAMAYIM_NEKUDOTAYIM, "::")),
        r#const: Some(nodeutil::identifier(arena, TokenId::T_CLASS, "class")),
        ..Default::default()
    }
    .node(arena)
}

/// The lowercased fully qualified names of every class, interface, trait and
/// enum the file declares.
fn collect_declared_names(root: &Node<'_>) -> HashSet<String> {
    let mut names = HashSet::new();
    nodewalk::inspect(root, &mut |node| {
        if matches!(
            node,
            Node::StmtClass(_) | Node::StmtInterface(_) | Node::StmtTrait(_) | Node::StmtEnum(_)
        ) && let Some(name) = resolved_name(node)
        {
            names.insert(name.strip_prefix('\\').unwrap_or(name).to_lowercase());
        }
        true
    });
    names
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::version::Version;

    use super::UseClassKeywordForClassNameResolution;
    use rustor_base::classresolver::Registry;
    use rustor_base::testing::{assert_rule, with_root};

    fn rule() -> UseClassKeywordForClassNameResolution {
        UseClassKeywordForClassNameResolution::with_registry(None, None)
    }

    #[test]
    fn splits_a_class_declared_in_the_file_out_of_the_middle_of_a_string() {
        assert_rule(
            &rule(),
            "<?php namespace App; class Foo {} $code = '<?php if (App\\Foo::run()) { ?>';",
            "<?php namespace App; class Foo {} $code = '<?php if (' . \\App\\Foo::class . '::run()) { ?>';",
        );
    }

    #[test]
    fn splits_a_class_at_the_start_of_a_string() {
        assert_rule(
            &rule(),
            "<?php namespace App; class Foo {} function run() { return 'App\\Foo::run()'; }",
            "<?php namespace App; class Foo {} function run() { return \\App\\Foo::class . '::run()'; }",
        );
    }

    #[test]
    fn splits_only_the_known_class_of_several() {
        assert_rule(
            &rule(),
            "<?php namespace App; class Foo {} $code = 'App\\Foo::run() && App\\Missing::run()';",
            "<?php namespace App; class Foo {} $code = \\App\\Foo::class . '::run() && App\\Missing::run()';",
        );
    }

    #[test]
    fn keeps_the_case_the_string_was_written_in() {
        assert_rule(
            &rule(),
            "<?php namespace App; class Foo {} $code = 'app\\foo::run()';",
            "<?php namespace App; class Foo {} $code = \\app\\foo::class . '::run()';",
        );
    }

    #[test]
    fn keeps_a_class_name_with_a_leading_separator_which_class_would_drop() {
        let source = "<?php namespace App; class Foo {} $code = '\\App\\Foo::run()';";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn keeps_a_class_the_run_does_not_know() {
        let source = "<?php namespace App; $code = 'App\\Missing::run()';";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn keeps_a_short_non_namespaced_name() {
        let source = "<?php class Closure2 {} $text = 'Some Closure2::needs() to be done';";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn keeps_a_double_quoted_string() {
        let source = "<?php namespace App; class Foo {} $code = \"App\\\\Foo::run()\";";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn splits_a_class_spelled_with_escaped_separators() {
        assert_rule(
            &rule(),
            "<?php namespace App\\Controller; class Foo {} $template = 'App\\\\Controller\\\\Foo::indexAction';",
            "<?php namespace App\\Controller; class Foo {} $template = \\App\\Controller\\Foo::class . '::indexAction';",
        );
    }

    #[test]
    fn keeps_the_escapes_of_the_text_around_the_class() {
        assert_rule(
            &rule(),
            "<?php namespace App; class Foo {} $code = 'c:\\\\ App\\Foo::run(\\'x\\')';",
            "<?php namespace App; class Foo {} $code = 'c:\\\\ ' . \\App\\Foo::class . '::run(\\'x\\')';",
        );
    }

    #[test]
    fn keeps_a_nowdoc() {
        let source = "<?php namespace App; class Foo {} $code = <<<'CODE'\nApp\\Foo::run()\nCODE;\n";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn keeps_a_string_operand_of_an_operator_binding_tighter_than_concatenation() {
        let source = "<?php namespace App; class Foo {} $length = 1 + 'App\\Foo::run()';";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn applies_with_registry() {
        let mut registry = Registry::new();
        with_root("<?php namespace App; class Order {}", |_, root| registry.collect(root));
        let rule =
            UseClassKeywordForClassNameResolution::with_registry(Some(Version::new(8, 0)), Some(Arc::new(registry)));
        assert_rule(
            &rule,
            r"<?php $callable = 'App\Order::create';",
            r"<?php $callable = \App\Order::class . '::create';",
        );
    }

    #[test]
    fn skips_before_php_5_6() {
        let source = r"<?php namespace App; class Foo {} $code = 'App\Foo::run()';";
        let rule = UseClassKeywordForClassNameResolution::with_registry(Some(Version::new(5, 5)), None);
        assert_rule(&rule, source, source);
    }
}
