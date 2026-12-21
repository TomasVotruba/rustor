//! Documents the item type of PHP CS Fixer's fixed-array token collections: a
//! `Tokens $tokens` parameter gains
//! `@param \PhpCsFixer\Tokenizer\Tokens<\PhpCsFixer\Tokenizer\Token> $tokens`.

use php_parser::ast::{Arena, Node, Parameter};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{
    self, doc_comment, function_leading_token_mut, method_leading_token_mut, parse_tag_line,
};
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::tokens;

/// Adds the generic @param tag.
pub struct AddParamTypeSplFixedArray;

impl Rule for AddParamTypeSplFixedArray {
    fn name(&self) -> &'static str {
        "add-param-type-spl-fixed-array"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["phpcsfixer"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            match node {
                Node::StmtClassMethod(method) => {
                    let parameters = fixed_array_parameters(method.params.as_deref());
                    changed |= document(arena, method_leading_token_mut(method), &parameters);
                }
                Node::StmtFunction(function) => {
                    let parameters = fixed_array_parameters(function.params.as_deref());
                    changed |= document(arena, function_leading_token_mut(function), &parameters);
                }
                _ => {}
            }
            true
        });
        changed
    }
}

/// The class of the items of a fixed-array class, given lowercase.
fn item_class(class_name: &str) -> Option<&'static str> {
    match class_name {
        "phpcsfixer\\tokenizer\\tokens" => Some("PhpCsFixer\\Tokenizer\\Token"),
        "phpcsfixer\\doctrine\\annotation\\tokens" => Some("PhpCsFixer\\Doctrine\\Annotation\\Token"),
        _ => None,
    }
}

/// The variable name and doc type of every fixed-array parameter.
fn fixed_array_parameters(params: Option<&[Node<'_>]>) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for parameter in params.unwrap_or_default() {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        if let Some(entry) = fixed_array_parameter(parameter) {
            found.push(entry);
        }
    }
    found
}

fn fixed_array_parameter(parameter: &Parameter<'_>) -> Option<(String, String)> {
    let class_name = resolved_name(parameter.r#type.as_ref()?)?;
    let class_name = class_name.strip_prefix('\\').unwrap_or(class_name);
    let item_class = item_class(&class_name.to_lowercase())?;
    let Some(Node::ExprVariable(variable)) = &parameter.var else {
        return None;
    };
    let Some(Node::Identifier(_)) = &variable.name else {
        return None;
    };
    let name = identifier_name(variable.name.as_ref())?;
    Some((name.to_string(), format!("\\{class_name}<\\{item_class}>")))
}

/// Writes a tag for every fixed-array parameter: into a new docblock, as a new
/// line of the existing one, or over a plain @param type naming no item type.
/// Returns whether there was any parameter to write a tag for.
fn document<'a>(arena: &'a Arena, carrier: Option<&mut &'a Token<'a>>, parameters: &[(String, String)]) -> bool {
    let Some(carrier) = carrier else {
        return false;
    };
    let mut new_tags = Vec::new();
    for (variable_name, doc_type) in parameters {
        if let Some(tag) = replace_tag(arena, carrier, variable_name, doc_type) {
            new_tags.push(tag);
        }
    }
    if !new_tags.is_empty() {
        add_tags(arena, carrier, &new_tags);
    }
    !parameters.is_empty()
}

/// Rewrites the @param tag for the variable when its type is a plain name.
/// Returns none when the tag exists - rewritten or left alone - and the new
/// tag line to add otherwise.
fn replace_tag<'a>(
    arena: &'a Arena,
    carrier: &mut &'a Token<'a>,
    variable_name: &str,
    doc_type: &str,
) -> Option<String> {
    let new_tag = format!("@param {doc_type} {variable_name}");
    let Some((doc_index, comment)) = doc_comment(Some(carrier)) else {
        return Some(new_tag);
    };
    let mut lines: Vec<String> = comment.split('\n').map(str::to_string).collect();
    for index in 0..lines.len() {
        let line = &lines[index];
        let Some(tag) = parse_tag_line(line) else {
            continue;
        };
        if tag.name != "@param" || tag.variable_name() != variable_name {
            continue;
        }
        if tag.r#type.is_empty()
            || tag
                .r#type
                .contains(['<', '>', '|', '&', '?', '{', '}', '(', ')', '[', ']'])
            || tag.variable != variable_name
        {
            return None;
        }
        let mut type_start = line.find("@param").map_or(0, |start| start + "@param".len());
        type_start += line[type_start..].find(&tag.r#type).unwrap_or(0);
        lines[index] = format!(
            "{}{doc_type}{}",
            &line[..type_start],
            &line[type_start + tag.r#type.len()..]
        );
        docblock::update(arena, carrier, doc_index, &lines.join("\n"));
        return None;
    }
    Some(new_tag)
}

/// Appends tag lines to the docblock on the carrier, creating one when it has
/// none. A docblock on a single line is left alone.
fn add_tags<'a>(arena: &'a Arena, carrier: &mut &'a Token<'a>, tags: &[String]) {
    let free_floating = carrier.free_floating.unwrap_or_default();
    let Some((doc_index, comment)) = doc_comment(Some(carrier)) else {
        if free_floating.iter().any(|each| each.id != TokenId::T_WHITESPACE) {
            return;
        }
        let Some(whitespace) = free_floating.last() else {
            return;
        };
        let whitespace = text(whitespace.value);
        let indent = whitespace.rsplit_once('\n').map_or(whitespace, |(_, indent)| indent);
        let mut comment = String::from("/**");
        for tag in tags {
            comment.push_str(&format!("\n{indent} * {tag}"));
        }
        comment.push_str(&format!("\n{indent} */"));
        let mut trivia = free_floating.to_vec();
        trivia.push(*tokens::token(arena, TokenId::T_DOC_COMMENT, &comment));
        trivia.push(*tokens::token(arena, TokenId::T_WHITESPACE, &format!("\n{indent}")));
        *carrier = tokens::with_trivia(arena, carrier, Some(arena.alloc_slice_copy(&trivia)));
        return;
    };

    let mut lines: Vec<&str> = comment.split('\n').collect();
    let closer = lines[lines.len() - 1];
    if lines.len() < 2 || closer.trim() != "*/" {
        return;
    }
    let indent = closer.find("*/").map_or("", |index| &closer[..index]);
    lines.pop();
    let added: Vec<String> = tags.iter().map(|tag| format!("{indent}* {tag}")).collect();
    let mut joined: Vec<&str> = lines;
    joined.extend(added.iter().map(String::as_str));
    joined.push(closer);
    let mut trivia = free_floating.to_vec();
    trivia[doc_index] = *tokens::with_value(arena, &trivia[doc_index], &joined.join("\n"));
    *carrier = tokens::with_trivia(arena, carrier, Some(arena.alloc_slice_copy(&trivia)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn adds_a_docblock() {
        assert_rule(
            &AddParamTypeSplFixedArray,
            "<?php\nnamespace Fixture;\n\nuse PhpCsFixer\\Tokenizer\\Tokens;\n\nfinal class SomeFixture\n{\n    public function someFunction(Tokens $tokens)\n    {\n    }\n}",
            "<?php\nnamespace Fixture;\n\nuse PhpCsFixer\\Tokenizer\\Tokens;\n\nfinal class SomeFixture\n{\n    /**\n     * @param \\PhpCsFixer\\Tokenizer\\Tokens<\\PhpCsFixer\\Tokenizer\\Token> $tokens\n     */\n    public function someFunction(Tokens $tokens)\n    {\n    }\n}",
        );
    }

    #[test]
    fn replaces_a_plain_param_type() {
        assert_rule(
            &AddParamTypeSplFixedArray,
            "<?php\nnamespace Fixture;\n\nuse PhpCsFixer\\Tokenizer\\Tokens;\n\nfinal class PlainDoc\n{\n    /**\n     * @param Tokens $tokens\n     */\n    public function someFunction(Tokens $tokens)\n    {\n    }\n}",
            "<?php\nnamespace Fixture;\n\nuse PhpCsFixer\\Tokenizer\\Tokens;\n\nfinal class PlainDoc\n{\n    /**\n     * @param \\PhpCsFixer\\Tokenizer\\Tokens<\\PhpCsFixer\\Tokenizer\\Token> $tokens\n     */\n    public function someFunction(Tokens $tokens)\n    {\n    }\n}",
        );
    }

    #[test]
    fn appends_a_tag_to_a_docblock_without_one() {
        assert_rule(
            &AddParamTypeSplFixedArray,
            "<?php\n/**\n * Fixes things.\n */\nfunction fix(\\PhpCsFixer\\Doctrine\\Annotation\\Tokens $tokens) {}",
            "<?php\n/**\n * Fixes things.\n * @param \\PhpCsFixer\\Doctrine\\Annotation\\Tokens<\\PhpCsFixer\\Doctrine\\Annotation\\Token> $tokens\n */\nfunction fix(\\PhpCsFixer\\Doctrine\\Annotation\\Tokens $tokens) {}",
        );
    }

    #[test]
    fn skips_a_generic_tag_in_the_same_namespace() {
        let source = "<?php\nnamespace PhpCsFixer\\Tokenizer;\n\nfinal class SkipSameNamespaceGenericDoc\n{\n    /**\n     * @param Tokens<Token> $tokens\n     */\n    public function someFunction(Tokens $tokens)\n    {\n    }\n}";
        assert_rule(&AddParamTypeSplFixedArray, source, source);
    }

    #[test]
    fn skips_a_short_named_generic_tag() {
        let source = "<?php\nnamespace Fixture;\n\nuse PhpCsFixer\\Tokenizer\\Token;\nuse PhpCsFixer\\Tokenizer\\Tokens;\n\nfinal class SkipShortNamedGenericDoc\n{\n    /**\n     * @param Tokens<Token> $tokens\n     */\n    public function someFunction(Tokens $tokens)\n    {\n    }\n}";
        assert_rule(&AddParamTypeSplFixedArray, source, source);
    }

    #[test]
    fn skips_a_nullable_parameter() {
        let source = "<?php\nfunction fix(?\\PhpCsFixer\\Tokenizer\\Tokens $tokens) {}";
        assert_rule(&AddParamTypeSplFixedArray, source, source);
    }

    #[test]
    fn skips_another_class() {
        let source = "<?php\nfunction fix(\\Other\\Tokens $tokens) {}";
        assert_rule(&AddParamTypeSplFixedArray, source, source);
    }
}
