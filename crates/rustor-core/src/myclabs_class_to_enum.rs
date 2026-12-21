//! Turns a class extending MyCLabs\Enum\Enum into a native enum - port of
//! Rector's MyCLabsClassToEnumRector. Each constant becomes a case, trait uses
//! and methods stay. It requires PHP 8.1+. A class the enum would lose or break
//! part of is declined.

use std::sync::Arc;

use php_parser::ast::{Arena, Node, StmtClass, StmtClassConstList, Vec};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::{enumclass, nodewalk};

const ENUM_BASE: &str = "MyCLabs\\Enum\\Enum";

/// Turns MyCLabs enum classes into native enums.
#[derive(Default)]
pub struct MyCLabsClassToEnum {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl MyCLabsClassToEnum {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        MyCLabsClassToEnum {
            php_version: Some(php_version),
            ..Self::default()
        }
    }

    /// Also converts a non-final class the project-wide registry proves
    /// nothing extends.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        MyCLabsClassToEnum {
            php_version,
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for MyCLabsClassToEnum {
    fn name(&self) -> &'static str {
        "myclabs-class-to-enum"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["myclabs"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 1)))
        {
            return false;
        }
        let file_registry;
        let class_registry = match self.class_registry.as_deref() {
            Some(class_registry) => class_registry,
            None => {
                let mut registry = Registry::new();
                registry.collect(root);
                file_registry = registry;
                &file_registry
            }
        };
        let arena = context.arena;
        let mut changed = false;
        nodewalk::replace(root, &mut |node| {
            let leading = nodewalk::leading_token(node).and_then(|leading| leading.free_floating);
            let Node::StmtClass(class) = node else {
                return None;
            };
            if !enumclass::convertible(class, ENUM_BASE, class_registry) {
                return None;
            }
            let scalar_type = scalar_type(class)?;
            changed = true;
            Some(to_enum(arena, class, leading, scalar_type))
        });
        changed
    }
}

/// The scalar type of the enum the class body can become, "" for no case, or
/// none when some member would be lost or broken.
fn scalar_type(class: &StmtClass<'_>) -> Option<&'static str> {
    let mut scalar_type = "";
    for statement in class.stmts.as_deref().unwrap_or_default() {
        match statement {
            Node::StmtTraitUse(_) => {}
            Node::StmtClassMethod(method) => {
                if !enumclass::allows_method(method) {
                    return None;
                }
            }
            Node::StmtClassConstList(constants) => {
                let value_type = constant_type(constants)?;
                if !scalar_type.is_empty() && value_type != scalar_type {
                    return None;
                }
                scalar_type = value_type;
            }
            _ => return None,
        }
    }
    Some(scalar_type)
}

/// The value type of a single-constant declaration with a string or integer
/// literal value.
fn constant_type(constants: &StmtClassConstList<'_>) -> Option<&'static str> {
    let [Node::StmtConstant(constant)] = constants.consts.as_deref()? else {
        return None;
    };
    if !constants.attr_groups.as_deref().unwrap_or_default().is_empty() {
        return None;
    }
    identifier_name(constant.name.as_ref())?;
    match constant.expr.as_ref()? {
        Node::ScalarString(_) => Some("string"),
        Node::ScalarLnumber(_) => Some("int"),
        _ => None,
    }
}

/// Orders the enum body as Rector does: trait uses, cases, methods.
fn to_enum<'a>(
    arena: &'a Arena,
    class: &mut StmtClass<'a>,
    leading: Option<&'a [Token<'a>]>,
    scalar_type: &str,
) -> Node<'a> {
    let mut trait_uses = std::vec::Vec::new();
    let mut cases = std::vec::Vec::new();
    let mut methods = std::vec::Vec::new();
    for statement in class.stmts.take().into_iter().flatten() {
        match statement {
            Node::StmtTraitUse(_) => trait_uses.push(statement),
            Node::StmtClassConstList(_) => cases.push(constant_case(arena, statement)),
            _ => methods.push(statement),
        }
    }
    let mut statements = Vec::new_in(arena);
    for mut statement in trait_uses.into_iter().chain(cases).chain(methods) {
        without_blank_line_before(arena, &mut statement);
        statements.push(statement);
    }
    enumclass::from_class(arena, class, leading, scalar_type, statements)
}

/// The case a checked single-constant declaration turns into, keeping the
/// comments before it.
fn constant_case<'a>(arena: &'a Arena, constants: Node<'a>) -> Node<'a> {
    let leading = nodewalk::leading_token(&constants).and_then(|leading| leading.free_floating);
    let Node::StmtClassConstList(list) = constants else {
        return constants;
    };
    let Some(Node::StmtConstant(constant)) = list.consts.as_mut().and_then(|consts| consts.first_mut()) else {
        return Node::StmtClassConstList(list);
    };
    let (Some(name), Some(value)) = (identifier_name(constant.name.as_ref()), constant.expr.take()) else {
        return Node::StmtClassConstList(list);
    };
    enumclass::case(arena, name, value, leading)
}

/// Drops the blank lines in front of a statement, as Rector prints the members
/// of the enum it builds one after another.
fn without_blank_line_before<'a>(arena: &'a Arena, statement: &mut Node<'a>) {
    let Some(trivia) = nodewalk::leading_token(statement).and_then(|leading| leading.free_floating) else {
        return;
    };
    let Some(first) = trivia.first().filter(|first| first.id == TokenId::T_WHITESPACE) else {
        return;
    };
    let whitespace = text(first.value);
    if whitespace.matches('\n').count() < 2 {
        return;
    }
    let indent = whitespace.rfind('\n').map_or("", |newline| &whitespace[newline + 1..]);
    let trimmed = rustor_base::rule::internal::tokens::whitespace(arena, &format!("\n{indent}"));
    let mut rewritten: std::vec::Vec<Token<'a>> = trimmed.unwrap_or_default().to_vec();
    rewritten.extend_from_slice(&trivia[1..]);
    nodewalk::set_leading_trivia(arena, statement, Some(arena.alloc_slice_copy(&rewritten)));
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::MyCLabsClassToEnum;
    use rustor_base::testing::assert_rule;

    fn assert(source: &str, expected: &str) {
        assert_rule(&MyCLabsClassToEnum::with_version(Version::new(8, 1)), source, expected);
    }

    #[test]
    fn turns_constants_into_cases_and_drops_the_class_docblock() {
        assert(
            r#"<?php
use MyCLabs\Enum\Enum;

/**
 * @method static SomeClass VIEW()
 */
final class SomeClass extends Enum
{
    /**
     * Some comment
     */
    private const VIEW = 'view';
    private const EDIT = 'edit';
}"#,
            r#"<?php
use MyCLabs\Enum\Enum;

enum SomeClass : string
{
    /**
     * Some comment
     */
    case VIEW = 'view';
    case EDIT = 'edit';
}"#,
        );
    }

    #[test]
    fn drops_the_blank_lines_between_the_members() {
        assert(
            r#"<?php
final class SomeClass extends \MyCLabs\Enum\Enum
{
    private const VIEW = 'view';

    private const EDIT = 'edit';

    public function isView(): bool
    {
        return $this === self::VIEW;
    }
}"#,
            r#"<?php
enum SomeClass : string
{
    case VIEW = 'view';
    case EDIT = 'edit';
    public function isView(): bool
    {
        return $this === self::VIEW;
    }
}"#,
        );
    }

    #[test]
    fn keeps_trait_uses_first_and_methods_last() {
        assert(
            r#"<?php final class Some extends \MyCLabs\Enum\Enum { public function same(self $other): bool { return $this === $other; } const ONE = 1; use Comparing; }"#,
            r#"<?php enum Some : int { use Comparing; case ONE = 1; public function same(self $other): bool { return $this === $other; } }"#,
        );
    }

    #[test]
    fn converts_a_non_final_class_nothing_extends() {
        assert(
            r#"<?php class Some extends \MyCLabs\Enum\Enum { const ONE = 1; }"#,
            r#"<?php enum Some : int { case ONE = 1; }"#,
        );
    }

    #[test]
    fn keeps_a_class_something_extends() {
        assert(
            r#"<?php class Some extends \MyCLabs\Enum\Enum { const ONE = 1; } class Other extends Some {}"#,
            r#"<?php class Some extends \MyCLabs\Enum\Enum { const ONE = 1; } class Other extends Some {}"#,
        );
    }

    #[test]
    fn keeps_a_class_extending_another_enum_class() {
        assert(
            r#"<?php final class Some extends BaseEnum { const ONE = 1; }"#,
            r#"<?php final class Some extends BaseEnum { const ONE = 1; }"#,
        );
    }

    #[test]
    fn keeps_a_class_with_a_property() {
        assert(
            r#"<?php final class Some extends \MyCLabs\Enum\Enum { const ONE = 1; private $cache; }"#,
            r#"<?php final class Some extends \MyCLabs\Enum\Enum { const ONE = 1; private $cache; }"#,
        );
    }

    #[test]
    fn keeps_a_class_with_mixed_constant_values() {
        assert(
            r#"<?php final class Some extends \MyCLabs\Enum\Enum { const ONE = 1; const TWO = 'two'; }"#,
            r#"<?php final class Some extends \MyCLabs\Enum\Enum { const ONE = 1; const TWO = 'two'; }"#,
        );
    }

    #[test]
    fn keeps_a_constant_group() {
        assert(
            r#"<?php final class Some extends \MyCLabs\Enum\Enum { const ONE = 1, TWO = 2; }"#,
            r#"<?php final class Some extends \MyCLabs\Enum\Enum { const ONE = 1, TWO = 2; }"#,
        );
    }

    #[test]
    fn keeps_a_class_with_a_constructor() {
        assert(
            r#"<?php final class Some extends \MyCLabs\Enum\Enum { const ONE = 1; public function __construct($value) { parent::__construct($value); } }"#,
            r#"<?php final class Some extends \MyCLabs\Enum\Enum { const ONE = 1; public function __construct($value) { parent::__construct($value); } }"#,
        );
    }

    #[test]
    fn keeps_a_class_implementing_an_interface() {
        assert(
            r#"<?php final class Some extends \MyCLabs\Enum\Enum implements Labeled { const ONE = 1; }"#,
            r#"<?php final class Some extends \MyCLabs\Enum\Enum implements Labeled { const ONE = 1; }"#,
        );
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php final class Some extends \\MyCLabs\\Enum\\Enum { const ONE = 1; }";
        assert_rule(&MyCLabsClassToEnum::with_version(Version::new(8, 0)), source, source);
    }
}
