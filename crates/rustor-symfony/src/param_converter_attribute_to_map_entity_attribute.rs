//! Moves a Sensio #[ParamConverter] or #[Entity] attribute of a controller action onto its parameter as the
//! #[MapEntity] attribute of Symfony 6.2.

use php_parser::ast::{Arena, Attribute, Node, StmtClassMethod, Vec};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::doctrineannotation::parse_attribute;
use rustor_base::rule::internal::nodewalk::{indentation, inspect_mut, leading_token, set_leading_trivia, token_text};
use rustor_base::rule::internal::phpstring;
use rustor_base::rule::internal::symfony::print_node;
use rustor_base::rule::internal::tokens::{self, Trivia};

const MAP_ENTITY_ATTRIBUTE: &str = "Symfony\\Bridge\\Doctrine\\Attribute\\MapEntity";

const CONVERTER_ATTRIBUTES: &[&str] = &[
    "Sensio\\Bundle\\FrameworkExtraBundle\\Configuration\\ParamConverter",
    "Sensio\\Bundle\\FrameworkExtraBundle\\Configuration\\Entity",
];

/// The Doctrine converter options and the MapEntity arguments they map to.
const OPTION_ARGUMENTS: &[(&str, &str)] = &[
    ("mapping", "mapping"),
    ("exclude", "exclude"),
    ("id", "id"),
    ("expr", "expr"),
    ("entity_manager", "objectManager"),
    ("strip_null", "stripNull"),
    ("evict_cache", "evictCache"),
];

/// Turns `#[ParamConverter('post', options: ['mapping' => [...]])]` above an action into
/// `#[MapEntity(mapping: [...])]` on its `$post` parameter, and `#[Entity('post', expr: '...')]` into
/// `#[MapEntity(expr: '...')]`.
///
/// As in Rector, the other arguments stay, isOptional is dropped, and the new attribute replaces those the parameter
/// had.
pub struct ParamConverterAttributeToMapEntityAttribute;

impl Rule for ParamConverterAttributeToMapEntityAttribute {
    fn name(&self) -> &'static str {
        "param-converter-attribute-to-map-entity-attribute"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if matches!(node, Node::StmtClassMethod(method) if is_public(method)) {
                changed |= convert_method(arena, node);
            }
            true
        });
        changed
    }
}

fn convert_method<'a>(arena: &'a Arena, node: &mut Node<'a>) -> bool {
    let Node::StmtClassMethod(method) = node else {
        return false;
    };
    let mut changed = false;
    let candidates: std::vec::Vec<usize> = method.attr_groups.iter().flatten().map(node_address).collect();
    for address in candidates {
        let Node::StmtClassMethod(method) = &mut *node else {
            return changed;
        };
        let groups = method.attr_groups.as_deref().unwrap_or_default();
        let Some(index) = groups.iter().position(|group| node_address(group) == address) else {
            continue;
        };
        let Node::AttributeGroup(group) = &groups[index] else {
            continue;
        };
        let [Node::Attribute(attribute)] = group.attrs.as_deref().unwrap_or_default() else {
            continue;
        };
        if !is_converter(attribute.name.as_ref().and_then(resolved_name).unwrap_or_default()) {
            continue;
        }
        let Some((parameter_index, text)) = convert(method, attribute) else {
            continue;
        };
        let Some(map_entity) = parse_attribute(arena, &format!("\\{MAP_ENTITY_ATTRIBUTE}({text})")) else {
            continue;
        };
        remove_group(arena, method, index);
        changed = true;
        if let Some(parameter_index) = parameter_index {
            let method_indent = indentation(node);
            let Node::StmtClassMethod(method) = &mut *node else {
                return true;
            };
            add_to_parameter(arena, method, parameter_index, map_entity, &method_indent);
        }
    }
    changed
}

/// The parameter the converter names, and the arguments of the MapEntity attribute replacing it.
fn convert(method: &StmtClassMethod<'_>, attribute: &Attribute<'_>) -> Option<(Option<usize>, String)> {
    let arguments = attribute.args.as_deref().unwrap_or_default();
    let Node::Argument(first) = arguments.first()? else {
        return None;
    };
    if first.name.as_ref().is_some_and(|name| token_text(name) != "name") {
        return None;
    }
    let Some(Node::ScalarString(name_node)) = first.expr.as_ref() else {
        return None;
    };
    let (name, _) = phpstring::decode(name_node.value.unwrap_or_default())?;
    let parameter = find_parameter(method, &String::from_utf8_lossy(&name));

    let mut kept = std::vec::Vec::new();
    let mut added = std::vec::Vec::new();
    let (mut has_options, mut has_expr) = (false, false);
    for argument_node in &arguments[1..] {
        let Node::Argument(argument) = argument_node else {
            return None;
        };
        let argument_name = token_text(argument.name.as_ref()?);
        match argument_name.as_str() {
            "options" => {
                has_options = true;
                let mut options = options_arguments(argument.expr.as_ref())?;
                options.append(&mut added);
                added = options;
            }
            "expr" => {
                has_expr = true;
                let expr @ Node::ScalarString(_) = argument.expr.as_ref()? else {
                    return None;
                };
                added.push(format!("expr: {}", printed(expr)));
            }
            // MapEntity has no isOptional, a nullable parameter type makes it optional
            "isOptional" => {}
            _ => kept.push(printed(argument_node)),
        }
    }
    if !has_options && !has_expr || added.is_empty() {
        return None;
    }
    kept.append(&mut added);
    Some((parameter, kept.join(", ")))
}

/// Maps an options array holding a Doctrine mapping or entity manager option to named arguments, an option of
/// another name kept as named.
fn options_arguments(expr: Option<&Node<'_>>) -> Option<std::vec::Vec<String>> {
    let Some(Node::ExprArray(array)) = expr else {
        return None;
    };
    let mut arguments = std::vec::Vec::new();
    let mut probably_entity = false;
    for item in array.items.iter().flatten() {
        let Node::ExprArrayItem(item) = item else {
            continue;
        };
        let Some(Node::ScalarString(key_node)) = item.key.as_ref() else {
            continue;
        };
        let (key, _) = phpstring::decode(key_node.value.unwrap_or_default())?;
        let key = String::from_utf8_lossy(&key).into_owned();
        if key == "mapping" || key == "entity_manager" {
            probably_entity = true;
        }
        let argument_name = OPTION_ARGUMENTS
            .iter()
            .find(|(option, _)| *option == key)
            .map_or(key.as_str(), |(_, argument)| argument);
        let value = item.val.as_ref().map(printed).unwrap_or_default();
        arguments.push(format!("{argument_name}: {value}"));
    }
    probably_entity.then_some(arguments)
}

fn find_parameter(method: &StmtClassMethod<'_>, name: &str) -> Option<usize> {
    let variable = format!("${name}");
    method.params.iter().flatten().position(|parameter| {
        matches!(parameter, Node::Parameter(parameter)
            if parameter.var.as_ref().is_some_and(|var| token_text(var) == variable))
    })
}

/// Drops the group, handing its leading trivia to what follows when it was the first.
fn remove_group<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>, index: usize) {
    let Some(groups) = method.attr_groups.as_mut() else {
        return;
    };
    let removed = groups.remove(index);
    if index != 0 {
        return;
    }
    let Node::AttributeGroup(removed) = removed else {
        return;
    };
    let trivia = removed.open_attribute_tkn.and_then(|token| token.free_floating);
    if let Some(next) = groups.first_mut() {
        set_leading_trivia(arena, next, trivia);
    } else if let Some(slot) = docblock::leading_token_mut(method) {
        *slot = tokens::with_trivia(arena, slot, trivia);
    }
}

/// Puts the attribute in front of the parameter, which moves to the next line like Rector prints it.
fn add_to_parameter<'a>(
    arena: &'a Arena,
    method: &mut StmtClassMethod<'a>,
    parameter_index: usize,
    mut group: Node<'a>,
    method_indent: &str,
) {
    let Some(parameter_node) = method
        .params
        .as_mut()
        .and_then(|parameters| parameters.get_mut(parameter_index))
    else {
        return;
    };
    let leading: Trivia<'a> = leading_token(parameter_node).and_then(|token| token.free_floating);
    let mut indent = indentation(parameter_node);
    if indent.is_empty() || !trivia_text(leading).contains('\n') {
        indent = method_indent.to_string();
    }
    set_leading_trivia(arena, &mut group, leading);
    let Node::Parameter(parameter) = &mut *parameter_node else {
        return;
    };
    parameter.attr_groups = None;
    set_leading_trivia(arena, parameter_node, tokens::whitespace(arena, &format!("\n{indent}")));
    let Node::Parameter(parameter) = parameter_node else {
        return;
    };
    let mut groups = Vec::new_in(arena);
    groups.push(group);
    parameter.attr_groups = Some(groups);
}

fn trivia_text(trivia: Trivia<'_>) -> String {
    trivia
        .unwrap_or_default()
        .iter()
        .map(|token| String::from_utf8_lossy(token.bytes()).into_owned())
        .collect()
}

fn is_converter(resolved: &str) -> bool {
    let resolved = resolved.strip_prefix('\\').unwrap_or(resolved);
    CONVERTER_ATTRIBUTES
        .iter()
        .any(|converter| converter.eq_ignore_ascii_case(resolved))
}

fn is_public(method: &StmtClassMethod<'_>) -> bool {
    !method.modifiers.iter().flatten().any(|modifier| {
        let modifier = token_text(modifier).to_lowercase();
        modifier == "private" || modifier == "protected"
    })
}

fn printed(node: &Node<'_>) -> String {
    print_node(node).trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::ParamConverterAttributeToMapEntityAttribute;
    use rustor_base::testing::assert_rule;

    #[test]
    fn moves_a_mapping_onto_the_parameter_on_its_own_line() {
        assert_rule(
            &ParamConverterAttributeToMapEntityAttribute,
            "<?php
use Sensio\\Bundle\\FrameworkExtraBundle\\Configuration\\ParamConverter;
use Symfony\\Component\\Routing\\Annotation\\Route;

class ReplaceParamConverterWithMapping
{
    #[Route('/blog/{blogSlug}', name: 'blog_detail')]
    #[ParamConverter('blog', options: ['mapping' => ['blogSlug' => 'slug']])]
    public function convert(
        Request $request,
        stdClass $blog,
    ): Response
    {
    }
}",
            "<?php
use Sensio\\Bundle\\FrameworkExtraBundle\\Configuration\\ParamConverter;
use Symfony\\Component\\Routing\\Annotation\\Route;

class ReplaceParamConverterWithMapping
{
    #[Route('/blog/{blogSlug}', name: 'blog_detail')]
    public function convert(
        Request $request,
        #[\\Symfony\\Bridge\\Doctrine\\Attribute\\MapEntity(mapping: ['blogSlug' => 'slug'])]
        stdClass $blog,
    ): Response
    {
    }
}",
        );
    }

    #[test]
    fn moves_entity_expressions_onto_inline_parameters() {
        assert_rule(
            &ParamConverterAttributeToMapEntityAttribute,
            "<?php
use Sensio\\Bundle\\FrameworkExtraBundle\\Configuration\\Entity;

class MultipleEntity {
    #[Entity('post', expr: \"repository.find(id)\")]
    #[Entity('comment', expr: \"repository.find(comment_id)\")]
    public function showComment(Post $post, Comment $comment)
    {
    }
}",
            "<?php
use Sensio\\Bundle\\FrameworkExtraBundle\\Configuration\\Entity;

class MultipleEntity {
    public function showComment(#[\\Symfony\\Bridge\\Doctrine\\Attribute\\MapEntity(expr: \"repository.find(id)\")]
    Post $post, #[\\Symfony\\Bridge\\Doctrine\\Attribute\\MapEntity(expr: \"repository.find(comment_id)\")]
    Comment $comment)
    {
    }
}",
        );
    }

    #[test]
    fn renames_the_entity_manager_option() {
        assert_rule(
            &ParamConverterAttributeToMapEntityAttribute,
            "<?php
use Sensio\\Bundle\\FrameworkExtraBundle\\Configuration\\ParamConverter;

class MoreOptions
{
    #[ParamConverter('post', options: ['exclude' => ['date'], 'entity_manager' => 'foo'])]
    public function show(Post $post)
    {
    }
}",
            "<?php
use Sensio\\Bundle\\FrameworkExtraBundle\\Configuration\\ParamConverter;

class MoreOptions
{
    public function show(#[\\Symfony\\Bridge\\Doctrine\\Attribute\\MapEntity(exclude: ['date'], objectManager: 'foo')]
    Post $post)
    {
    }
}",
        );
    }

    #[test]
    fn leaves_a_date_time_converter_untouched() {
        let source = "<?php
use Sensio\\Bundle\\FrameworkExtraBundle\\Configuration\\ParamConverter;

class BlogController
{
    #[ParamConverter('start', options: ['format' => '!Y-m-d'])]
    public function archive(\\DateTime $start)
    {
    }
}";
        assert_rule(&ParamConverterAttributeToMapEntityAttribute, source, source);
    }

    #[test]
    fn drops_isoptional_which_mapentity_lacks() {
        assert_rule(
            &ParamConverterAttributeToMapEntityAttribute,
            "<?php
use Sensio\\Bundle\\FrameworkExtraBundle\\Configuration\\ParamConverter;

class OptionalDocument
{
    #[ParamConverter('document', options: ['mapping' => ['document' => 'id']], isOptional: true)]
    public function show(Document $document)
    {
    }
}",
            "<?php
use Sensio\\Bundle\\FrameworkExtraBundle\\Configuration\\ParamConverter;

class OptionalDocument
{
    public function show(#[\\Symfony\\Bridge\\Doctrine\\Attribute\\MapEntity(mapping: ['document' => 'id'])]
    Document $document)
    {
    }
}",
        );
    }
}
