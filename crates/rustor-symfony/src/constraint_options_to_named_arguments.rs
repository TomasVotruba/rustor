//! Turns the options array of a validator constraint into named arguments, as Symfony 7.3 deprecates the array.

use std::collections::HashSet;

use php_parser::ast::{Arena, Argument, ExprArrayItem, ExprNew, Identifier, IntoNode, Node};
use php_parser::token::TokenId;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{identifier_name, is_boolean_constant, text};
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token};
use rustor_base::rule::internal::paramremove::remove_items;
use rustor_base::rule::internal::phpstring;
use rustor_base::rule::internal::snippet;
use rustor_base::rule::internal::symfony::{append_to_list, is_name, set_leading, space};
use rustor_base::rule::internal::tokens::{self, Trivia};

const COLLECTION_CLASS: &str = "Symfony\\Component\\Validator\\Constraints\\Collection";

const CONSTRAINT_NAMESPACES: &[&str] = &[
    "Symfony\\Component\\Validator\\Constraints\\",
    "Symfony\\Bridge\\Doctrine\\Validator\\Constraints\\",
];

/// Turns `new NotBlank(['message' => 'x'])` into `new NotBlank(message: 'x')`, wrapping a scalar `groups` in an
/// array, and names the first argument of `new Collection([...])` `fields`, dropping an `allowExtraFields: false`.
///
/// Unlike Rector, which drops them silently, an array with an item that is not a `'name' => value` pair stops the
/// rule.
pub struct ConstraintOptionsToNamedArguments;

impl Rule for ConstraintOptionsToNamedArguments {
    fn name(&self) -> &'static str {
        "constraint-options-to-named-arguments"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::ExprNew(new_expr) = node else {
                return true;
            };
            let resolved = new_expr
                .class
                .as_ref()
                .and_then(resolved_name)
                .unwrap_or_default()
                .to_string();
            if !is_constraint(&resolved) {
                return true;
            }
            let Some(Node::Argument(first)) = new_expr.args.as_deref().and_then(<[Node<'a>]>::first) else {
                return true;
            };
            if first.variadic_tkn.is_some() || first.placeholder_tkn.is_some() {
                return true;
            }
            let Some(Node::ExprArray(_)) = first.expr.as_ref() else {
                return true;
            };
            let first_name = identifier_name(first.name.as_ref());
            if first_name.is_some_and(|name| name != "options") {
                return true;
            }
            if is_name(&resolved, COLLECTION_CLASS) {
                if first_name.is_none() {
                    to_collection_fields(arena, new_expr);
                    changed = true;
                }
                return true;
            }
            changed |= to_named_arguments(arena, new_expr);
            true
        });
        changed
    }
}

fn is_constraint(resolved: &str) -> bool {
    let resolved = resolved.strip_prefix('\\').unwrap_or(resolved);
    CONSTRAINT_NAMESPACES
        .iter()
        .any(|namespace| resolved.starts_with(namespace))
}

fn to_collection_fields<'a>(arena: &'a Arena, new_expr: &mut ExprNew<'a>) {
    let Some(arguments) = new_expr.args.as_mut() else {
        return;
    };
    let Some(first_node) = arguments.first_mut() else {
        return;
    };
    let trivia = leading_token(first_node).and_then(|leading| leading.free_floating);
    let Node::Argument(first) = first_node else {
        return;
    };
    if let Some(expr) = first.expr.as_mut() {
        set_leading(arena, expr, space(arena));
    }
    first.name = Some(name_identifier(arena, "fields", trivia));
    first.colon_tkn = Some(tokens::char_token(arena, b':'));

    let mut drop = Vec::new();
    for (index, argument) in arguments.iter().enumerate() {
        let Node::Argument(argument) = argument else {
            continue;
        };
        if identifier_name(argument.name.as_ref()) == Some("allowExtraFields")
            && argument.expr.as_ref().is_some_and(is_false)
        {
            drop.push(index);
        }
    }
    if !drop.is_empty() {
        remove_items(
            arena,
            &mut new_expr.args,
            &mut new_expr.separator_tkns,
            &mut new_expr.close_parenthesis_tkn,
            &drop,
        );
    }
}

fn is_false(expr: &Node<'_>) -> bool {
    let Node::ExprConstFetch(constant) = expr else {
        return false;
    };
    if !is_boolean_constant(constant) {
        return false;
    }
    let Some(Node::Name(name)) = constant.r#const.as_ref() else {
        return false;
    };
    matches!(
        name.parts.as_deref().unwrap_or_default(),
        [Node::NamePart(part)] if text(part.value).eq_ignore_ascii_case("false")
    )
}

fn to_named_arguments<'a>(arena: &'a Arena, new_expr: &mut ExprNew<'a>) -> bool {
    let Some(names) = option_names(new_expr) else {
        return false;
    };
    let Some(old_arguments) = new_expr.args.take() else {
        return false;
    };
    let mut old_arguments = old_arguments.into_iter();
    let mut values = Vec::new();
    if let Some(Node::Argument(first)) = old_arguments.next()
        && let Some(Node::ExprArray(options)) = first.expr.take()
    {
        for item in options.items.take().into_iter().flatten() {
            if let Node::ExprArrayItem(item) = item
                && let Some(value) = item.val.take()
            {
                values.push(value);
            }
        }
    }

    let mut arguments = None;
    let mut separators = None;
    for (name, mut value) in names.iter().zip(values) {
        if name == "groups" && !matches!(value, Node::ExprArray(_)) {
            value = wrap_in_array(arena, value);
        }
        set_leading(arena, &mut value, space(arena));
        let argument = Argument {
            name: Some(name_identifier(arena, name, None)),
            colon_tkn: Some(tokens::char_token(arena, b':')),
            expr: Some(value),
            ..Default::default()
        }
        .node(arena);
        append_to_list(arena, &mut arguments, &mut separators, argument);
    }
    for argument in old_arguments {
        append_to_list(arena, &mut arguments, &mut separators, argument);
    }
    new_expr.args = arguments;
    new_expr.separator_tkns = separators;
    true
}

/// The option names of the first argument's array, in order, when every item is a `'name' => value` pair, no name
/// repeats and every further argument is named after none of them.
fn option_names(new_expr: &ExprNew<'_>) -> Option<Vec<String>> {
    let arguments = new_expr.args.as_deref().unwrap_or_default();
    let Some(Node::Argument(first)) = arguments.first() else {
        return None;
    };
    let Some(Node::ExprArray(options)) = first.expr.as_ref() else {
        return None;
    };
    let items = options.items.as_deref().unwrap_or_default();
    let mut names = Vec::new();
    let mut seen = HashSet::new();
    for (index, item) in items.iter().enumerate() {
        let item = match item {
            Node::ExprArrayItem(item) => item,
            _ => return None,
        };
        if index == items.len() - 1 && item.val.is_none() {
            // the empty slot after a trailing comma
            continue;
        }
        if item.ellipsis_tkn.is_some() || item.ampersand_tkn.is_some() {
            return None;
        }
        let Some(Node::ScalarString(key)) = item.key.as_ref() else {
            return None;
        };
        let (name, _) = phpstring::decode(key.value.unwrap_or_default())?;
        let name = String::from_utf8(name).ok()?;
        if !is_identifier(&name) || seen.contains(&name) || has_comment(item) {
            return None;
        }
        seen.insert(name.clone());
        names.push(name);
    }
    if names.is_empty() {
        return None;
    }
    for argument in &arguments[1..] {
        let Node::Argument(argument) = argument else {
            return None;
        };
        if argument.variadic_tkn.is_some() || argument.placeholder_tkn.is_some() {
            return None;
        }
        let name = identifier_name(argument.name.as_ref())?;
        if seen.contains(name) {
            return None;
        }
    }
    Some(names)
}

/// Whether a name matches `[A-Za-z_][A-Za-z0-9_]*`.
fn is_identifier(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// Whether a comment sits between the key and the value of an item, such as a translation marker, which named
/// arguments would lose.
fn has_comment(item: &ExprArrayItem<'_>) -> bool {
    let value_leading = item.val.as_ref().and_then(leading_token);
    [item.double_arrow_tkn, value_leading]
        .into_iter()
        .flatten()
        .flat_map(|carrier| carrier.free_floating.unwrap_or_default())
        .any(|floating| floating.id != TokenId::T_WHITESPACE)
}

fn wrap_in_array<'a>(arena: &'a Arena, mut value: Node<'a>) -> Node<'a> {
    let Some(mut built) = snippet::parse_expression(arena, "[null]") else {
        return value;
    };
    set_leading(arena, &mut value, None);
    let Node::ExprArray(array) = &mut built else {
        return value;
    };
    let Some(Node::ExprArrayItem(item)) = array.items.as_mut().and_then(|items| items.first_mut()) else {
        return value;
    };
    item.val = Some(value);
    built
}

fn name_identifier<'a>(arena: &'a Arena, name: &str, trivia: Trivia<'a>) -> Node<'a> {
    let token = tokens::with_trivia(arena, tokens::token(arena, TokenId::T_STRING, name), trivia);
    Identifier {
        identifier_tkn: Some(token),
        value: token.value,
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&ConstraintOptionsToNamedArguments, source, expected);
    }

    #[test]
    fn wraps_a_scalar_groups_option_in_an_array() {
        check(
            "<?php
use Symfony\\Component\\Validator\\Constraints\\NotBlank;
class GroupsScalarToArray
{
    public function run()
    {
        return new NotBlank(['groups' => 'indexableFieldWithLimits']);
    }
}",
            "<?php
use Symfony\\Component\\Validator\\Constraints\\NotBlank;
class GroupsScalarToArray
{
    public function run()
    {
        return new NotBlank(groups: ['indexableFieldWithLimits']);
    }
}",
        );
    }

    #[test]
    fn keeps_a_named_argument_next_to_the_options() {
        check(
            "<?php
use Symfony\\Component\\Validator\\Constraints\\Count;
new Count(['min' => 1, 'message' => 'This field cannot be blank'], groups: ['my_validation_group']);",
            "<?php
use Symfony\\Component\\Validator\\Constraints\\Count;
new Count(min: 1, message: 'This field cannot be blank', groups: ['my_validation_group']);",
        );
    }

    #[test]
    fn converts_nested_constraints_and_keeps_a_list_of_constraints() {
        check(
            r"<?php
use Symfony\Component\Form\AbstractType;
use Symfony\Component\Form\Extension\Core\Type\CollectionType;
use Symfony\Component\Form\Extension\Core\Type\IntegerType;
use Symfony\Component\Form\Extension\Core\Type\TextType;
use Symfony\Component\Form\FormBuilderInterface;
use Symfony\Component\Validator\Constraints\All;
use Symfony\Component\Validator\Constraints\AtLeastOneOf;
use Symfony\Component\Validator\Constraints\Count;
use Symfony\Component\Validator\Constraints\DivisibleBy;
use Symfony\Component\Validator\Constraints\EqualTo;
use Symfony\Component\Validator\Constraints\GreaterThanOrEqual;
use Symfony\Component\Validator\Constraints\Length;
use Symfony\Component\Validator\Constraints\LessThanOrEqual;
use Symfony\Component\Validator\Constraints\NotBlank;
use Symfony\Component\Validator\Constraints\Regex;
class NestedConstraintForm extends AbstractType
{
    public function buildForm(FormBuilderInterface $builder, array $options): void
    {
        $builder
            ->add('foo', CollectionType::class, [
                'entry_type' => TextType::class,
                'allow_add' => true,
                'allow_delete' => true,
                'required' => false,
                'constraints' => [
                    new Count(['min' => 3, 'max' => 30]),
                    new All([
                        new Length([
                            'min' => 2,
                            'max' => 50,
                            'minMessage' => 'Your foo must be at least {{ limit }} characters long',
                            'maxMessage' => 'Your foo cannot be longer than {{ limit }} characters',
                        ]),
                        new NotBlank(['allowNull' => false]),
                        new Regex([
                            'pattern' => '/\d/',
                            'message' => 'Your foo cannot contain a number',
                            'match' => false,
                        ]),
                    ]),
                ],
            ])
            ->add('bar', CollectionType::class, [
                'entry_type' => IntegerType::class,
                'allow_add' => true,
                'allow_delete' => true,
                'required' => false,
                'constraints' => new AtLeastOneOf([
                    new All([new LessThanOrEqual(10), new GreaterThanOrEqual(5)]),
                    new All(new EqualTo(value: 50)),
                    new All(new DivisibleBy(0.25)),
                ]),
            ]);
    }
}",
            r"<?php
use Symfony\Component\Form\AbstractType;
use Symfony\Component\Form\Extension\Core\Type\CollectionType;
use Symfony\Component\Form\Extension\Core\Type\IntegerType;
use Symfony\Component\Form\Extension\Core\Type\TextType;
use Symfony\Component\Form\FormBuilderInterface;
use Symfony\Component\Validator\Constraints\All;
use Symfony\Component\Validator\Constraints\AtLeastOneOf;
use Symfony\Component\Validator\Constraints\Count;
use Symfony\Component\Validator\Constraints\DivisibleBy;
use Symfony\Component\Validator\Constraints\EqualTo;
use Symfony\Component\Validator\Constraints\GreaterThanOrEqual;
use Symfony\Component\Validator\Constraints\Length;
use Symfony\Component\Validator\Constraints\LessThanOrEqual;
use Symfony\Component\Validator\Constraints\NotBlank;
use Symfony\Component\Validator\Constraints\Regex;
class NestedConstraintForm extends AbstractType
{
    public function buildForm(FormBuilderInterface $builder, array $options): void
    {
        $builder
            ->add('foo', CollectionType::class, [
                'entry_type' => TextType::class,
                'allow_add' => true,
                'allow_delete' => true,
                'required' => false,
                'constraints' => [
                    new Count(min: 3, max: 30),
                    new All([
                        new Length(min: 2, max: 50, minMessage: 'Your foo must be at least {{ limit }} characters long', maxMessage: 'Your foo cannot be longer than {{ limit }} characters'),
                        new NotBlank(allowNull: false),
                        new Regex(pattern: '/\d/', message: 'Your foo cannot contain a number', match: false),
                    ]),
                ],
            ])
            ->add('bar', CollectionType::class, [
                'entry_type' => IntegerType::class,
                'allow_add' => true,
                'allow_delete' => true,
                'required' => false,
                'constraints' => new AtLeastOneOf([
                    new All([new LessThanOrEqual(10), new GreaterThanOrEqual(5)]),
                    new All(new EqualTo(value: 50)),
                    new All(new DivisibleBy(0.25)),
                ]),
            ]);
    }
}",
        );
    }

    #[test]
    fn names_the_collection_fields_and_drops_allow_extra_fields_false() {
        check(
            r"<?php
use Symfony\Component\Validator\Constraints as Assert;
final class WithAllowExtraFieldsFalse
{
    public function run(bool $param)
    {
        $constraints = new Assert\Collection([
            'example1' => [new Assert\NotBlank(), new Assert\Type('string')],
            'example2' => [new Assert\Type('string')],
            'example3' => [new Assert\NotBlank(), new Assert\Type('string')],
            'example4' => [new Assert\NotBlank(), new Assert\Type('string')],
        ], allowExtraFields: false);
    }
}",
            r"<?php
use Symfony\Component\Validator\Constraints as Assert;
final class WithAllowExtraFieldsFalse
{
    public function run(bool $param)
    {
        $constraints = new Assert\Collection(fields: [
            'example1' => [new Assert\NotBlank(), new Assert\Type('string')],
            'example2' => [new Assert\Type('string')],
            'example3' => [new Assert\NotBlank(), new Assert\Type('string')],
            'example4' => [new Assert\NotBlank(), new Assert\Type('string')],
        ]);
    }
}",
        );
    }

    #[test]
    fn converts_a_doctrine_bridge_constraint() {
        check(
            r"<?php
use Symfony\Bridge\Doctrine\Validator\Constraints\UniqueEntity;
final class UniqueEntityDoctrineBridge
{
    public function __construct()
    {
        new UniqueEntity(['fields' => 'email', 'message' => 'Duplicate email.']);
    }
}",
            r"<?php
use Symfony\Bridge\Doctrine\Validator\Constraints\UniqueEntity;
final class UniqueEntityDoctrineBridge
{
    public function __construct()
    {
        new UniqueEntity(fields: 'email', message: 'Duplicate email.');
    }
}",
        );
    }

    #[test]
    fn leaves_an_option_passed_twice_untouched() {
        let source = r"<?php
use Symfony\Component\Validator\Constraints\Count;
new Count(['min' => 1, 'groups' => ['one']], groups: ['two']);";
        check(source, source);
    }

    #[test]
    fn leaves_a_list_without_option_names_untouched() {
        let source = r"<?php
use Symfony\Component\Validator\Constraints\GroupSequence;
final class SkipResultEmptyNamedArguments
{
    public function run(bool $param)
    {
        $constraints = new GroupSequence(['group1', 'group2']);
    }
}";
        check(source, source);
    }

    #[test]
    fn leaves_an_option_with_a_comment_untouched() {
        let source = r"<?php
use Symfony\Component\Form\AbstractType;
use Symfony\Component\Form\Extension\Core\Type\TextType;
use Symfony\Component\Form\FormBuilderInterface;
use Symfony\Component\Validator\Constraints\NotBlank;
class SkipWithTranslateComment extends AbstractType
{
    public function buildForm(FormBuilderInterface $builder, array $options): void
    {
        $builder
            ->add('name', TextType::class, [
                'constraints' => [
                    new NotBlank(['message' =>
                        // @Translate
                        'Name is required.'
                    ]),
                ],
            ]);
    }
}";
        check(source, source);
    }
}
