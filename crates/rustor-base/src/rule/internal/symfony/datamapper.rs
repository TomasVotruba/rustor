//! Builds the DataMapper standing in for a PropertyPathMapper.

use php_parser::ast::{Arena, Node};

use super::snippet::space;
use crate::rule::internal::nodeutil::fully_qualified_name;
use crate::rule::internal::snippet::parse_expression;
use crate::rule::internal::tokens;

const DATA_MAPPER_CLASS: &str = "Symfony\\Component\\Form\\Extension\\Core\\DataMapper\\DataMapper";
const PROPERTY_PATH_ACCESSOR_CLASS: &str =
    "Symfony\\Component\\Form\\Extension\\Core\\DataAccessor\\PropertyPathAccessor";

/// Builds `new \...\DataMapper(new \...\PropertyPathAccessor($accessor))` from a `new PropertyPathMapper($accessor)`,
/// reusing that node as the accessor and keeping only its first argument. Hands the node back when it is no `new`.
pub fn new_property_path_data_mapper<'a>(arena: &'a Arena, mut new_mapper: Node<'a>) -> Result<Node<'a>, Node<'a>> {
    let Some(mut data_mapper) = parse_expression(arena, &format!("new \\{DATA_MAPPER_CLASS}(null)")) else {
        return Err(new_mapper);
    };
    let (Node::ExprNew(outer), Node::ExprNew(mapper)) = (&mut data_mapper, &mut new_mapper) else {
        return Err(new_mapper);
    };
    if let (Some(outer_new), Some(mapper_new)) = (outer.new_tkn, mapper.new_tkn) {
        outer.new_tkn = Some(tokens::with_trivia(arena, outer_new, mapper_new.free_floating));
        mapper.new_tkn = Some(tokens::with_trivia(arena, mapper_new, None));
    }
    mapper.class = Some(fully_qualified_name(arena, PROPERTY_PATH_ACCESSOR_CLASS, space(arena)));
    if mapper.open_parenthesis_tkn.is_none() {
        mapper.open_parenthesis_tkn = Some(tokens::char_token(arena, b'('));
        mapper.close_parenthesis_tkn = Some(tokens::char_token(arena, b')'));
    }
    if let Some(arguments) = mapper.args.as_mut() {
        arguments.truncate(1);
    }
    mapper.separator_tkns = None;
    let Some(Node::Argument(argument)) = outer.args.as_mut().and_then(|arguments| arguments.first_mut()) else {
        return Err(new_mapper);
    };
    argument.expr = Some(new_mapper);
    Ok(data_mapper)
}
