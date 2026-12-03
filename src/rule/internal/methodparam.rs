//! Declares a built-in type on an untyped method parameter.

use php_parser::ast::{Arena, IntoNode, Node, Nullable, Parameter};
use php_parser::token::TokenId;

use super::nodeutil::identifier;
use super::nodewalk::set_leading_trivia;
use super::tokens;

/// Declares the given built-in type on the parameter. The variable's own
/// leading trivia moves ahead of the new type, and a single space goes between
/// the type and the variable, so `, $count` becomes `, int $count`. A leading
/// `?` declares the nullable form, `?int $count`.
pub fn add_type<'a>(arena: &'a Arena, parameter: &mut Parameter<'a>, type_name: &str) {
    let Some(Node::ExprVariable(variable)) = &mut parameter.var else {
        return;
    };
    let Some(Node::Identifier(name)) = &mut variable.name else {
        return;
    };
    let Some(name_token) = name.identifier_tkn else {
        return;
    };

    let (bare_name, nullable) = match type_name.strip_prefix('?') {
        Some(bare_name) => (bare_name, true),
        None => (type_name, false),
    };
    let mut type_node = identifier(arena, TokenId::T_STRING, bare_name);
    if nullable {
        let question = tokens::with_trivia(arena, tokens::char_token(arena, b'?'), name_token.free_floating);
        type_node = Nullable {
            question_tkn: Some(question),
            expr: Some(type_node),
            ..Default::default()
        }
        .node(arena);
    } else {
        set_leading_trivia(arena, &mut type_node, name_token.free_floating);
    }
    parameter.r#type = Some(type_node);
    name.identifier_tkn = Some(tokens::with_trivia(arena, name_token, tokens::whitespace(arena, " ")));
}

/// Whether a parameter is a plain, untyped, by-value, non-variadic,
/// defaultless variable - the only shape these rules type, so the declared
/// type and its spacing are always sound.
pub fn is_typeable(parameter: &Parameter<'_>) -> bool {
    parameter.default_value.is_none() && is_plain_untyped_variable(parameter)
}

fn is_plain_untyped_variable(parameter: &Parameter<'_>) -> bool {
    if parameter.r#type.is_some() || parameter.ampersand_tkn.is_some() || parameter.variadic_tkn.is_some() {
        return false;
    }
    let Some(Node::ExprVariable(variable)) = &parameter.var else {
        return false;
    };
    matches!(&variable.name, Some(Node::Identifier(name)) if name.identifier_tkn.is_some())
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;
    use php_parser::visitor::printer::Printer;
    use php_parser::{Config, parse};

    use super::super::nodewalk::inspect_mut;
    use super::*;

    fn type_and_print(source: &str, types: &[&str]) -> String {
        let arena = Arena::new();
        let mut root = parse(
            &arena,
            source.as_bytes(),
            Config {
                version: Some(Version::new(8, 0)),
            },
        )
        .expect("version")
        .root
        .expect("root");
        let mut types = types.iter();
        inspect_mut(&mut root, &mut |node| {
            if let Node::Parameter(parameter) = node
                && is_typeable(parameter)
                && let Some(type_name) = types.next()
            {
                add_type(&arena, parameter, type_name);
            }
            true
        });
        let mut printer = Printer::new(Vec::new());
        printer.print(&root).expect("print");
        String::from_utf8(printer.into_inner()).expect("utf-8")
    }

    #[test]
    fn adds_types() {
        assert_eq!(
            type_and_print("<?php function render($label, $count) {}", &["string", "?int"]),
            "<?php function render(string $label, ?int $count) {}"
        );
        assert_eq!(
            type_and_print("<?php function render( $label,\n    $count) {}", &["string", "int"]),
            "<?php function render( string $label,\n    int $count) {}"
        );
    }

    #[test]
    fn skips_parameters_it_cannot_type() {
        let source = "<?php function render(int $typed, &$reference, ...$rest, $default = 'yes') {}";
        assert_eq!(
            type_and_print(source, &["string", "string", "string", "string"]),
            source
        );
    }
}
