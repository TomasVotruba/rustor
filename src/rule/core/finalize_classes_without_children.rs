//! Marks a class `final` when no collected class extends it, preserving
//! indentation and any existing modifier. A Doctrine-mapped or mocked class
//! is left alone.

use std::sync::Arc;

use php_parser::ast::{Arena, Identifier, IntoNode, Node, StmtClass, Vec};
use php_parser::token::TokenId;
use php_parser::visitor::nsresolver::attributes_resolved_name;

use crate::classresolver::Registry;
use crate::rector::{FileContext, Rule};
use crate::rule::internal::doctrine;
use crate::rule::internal::mock::Collector;
use crate::rule::internal::nodeutil::text;
use crate::rule::internal::nodewalk;
use crate::rule::internal::tokens;

/// Marks every leaf class - one that no collected class extends - as final.
#[derive(Default)]
pub struct FinalizeClassesWithoutChildren {
    class_registry: Option<Arc<Registry>>,
    mock_collector: Option<Arc<Collector>>,
}

impl FinalizeClassesWithoutChildren {
    pub fn new() -> Self {
        FinalizeClassesWithoutChildren::default()
    }

    /// Decides leaf status and mock skipping against project-wide data, so it
    /// sees declarations in other files.
    pub fn with_registry(class_registry: Arc<Registry>, mock_collector: Arc<Collector>) -> Self {
        FinalizeClassesWithoutChildren {
            class_registry: Some(class_registry),
            mock_collector: Some(mock_collector),
        }
    }
}

impl Rule for FinalizeClassesWithoutChildren {
    fn name(&self) -> &'static str {
        "finalize-classes-without-children"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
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
        let file_collector;
        let mock_collector = match self.mock_collector.as_deref() {
            Some(mock_collector) => mock_collector,
            None => {
                let mut collector = Collector::new();
                collector.collect(root);
                file_collector = collector;
                &file_collector
            }
        };
        let extended = class_registry.extended_class_names();

        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if class.name.is_none() {
                return true;
            }
            let Some(class_fqn) = attributes_resolved_name(&class.attributes) else {
                return true;
            };
            if !class_registry.is_unique(class_fqn)
                || extended.contains(class_fqn)
                || has_modifier(class, "abstract")
                || has_modifier(class, "final")
                || doctrine::is_mapped(class)
                || mock_collector.is_mocked(class_fqn)
            {
                return true;
            }
            prepend_final(arena, class);
            changed = true;
            true
        });
        changed
    }
}

/// Turns `class Foo` into `final class Foo`, moving the leading whitespace of
/// the first keyword onto the new modifier.
fn prepend_final<'a>(arena: &'a Arena, class: &mut StmtClass<'a>) {
    let mut final_token = tokens::token(arena, TokenId::T_FINAL, "final");
    let leading = match class.modifiers.as_mut().and_then(|modifiers| modifiers.first_mut()) {
        Some(Node::Identifier(identifier)) => identifier.identifier_tkn.as_mut(),
        _ => class.class_tkn.as_mut(),
    };
    if let Some(leading) = leading {
        final_token = tokens::with_trivia(arena, final_token, leading.free_floating);
        *leading = tokens::with_trivia(arena, leading, tokens::whitespace(arena, " "));
    }
    let mut modifiers = Vec::new_in(arena);
    modifiers.push(
        Identifier {
            identifier_tkn: Some(final_token),
            value: final_token.value,
            ..Default::default()
        }
        .node(arena),
    );
    modifiers.extend(class.modifiers.take().into_iter().flatten());
    class.modifiers = Some(modifiers);
}

fn has_modifier(class: &StmtClass<'_>, name: &str) -> bool {
    class.modifiers.iter().flatten().any(|modifier| {
        matches!(modifier, Node::Identifier(identifier) if text(identifier.value).eq_ignore_ascii_case(name))
    })
}

#[cfg(test)]
mod tests {
    use super::FinalizeClassesWithoutChildren;
    use crate::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&FinalizeClassesWithoutChildren::new(), source, expected);
    }

    #[test]
    fn finalizes_a_class_with_no_children() {
        check(
            r#"<?php
class Calculator
{
}"#,
            r#"<?php
final class Calculator
{
}"#,
        );
    }

    #[test]
    fn leaves_a_class_that_is_extended_untouched_finalizes_the_leaf() {
        check(
            r#"<?php
class BaseController
{
}

class HomeController extends BaseController
{
}"#,
            r#"<?php
class BaseController
{
}

final class HomeController extends BaseController
{
}"#,
        );
    }

    #[test]
    fn keeps_indentation_of_a_namespaced_leaf_under_a_brace_namespace() {
        check(
            r#"<?php
namespace App {
    class Handler
    {
    }
}"#,
            r#"<?php
namespace App {
    final class Handler
    {
    }
}"#,
        );
    }

    #[test]
    fn prepends_final_before_readonly_keeping_the_blank_line_after_the_use() {
        check(
            r#"<?php
use App\Logger;

readonly class Finder
{
}"#,
            r#"<?php
use App\Logger;

final readonly class Finder
{
}"#,
        );
    }

    #[test]
    fn leaves_an_abstract_class_untouched() {
        let source = r#"<?php
abstract class Shape
{
}"#;
        check(source, source);
    }

    #[test]
    fn leaves_an_already_final_class_untouched() {
        let source = r#"<?php
final class Money
{
}"#;
        check(source, source);
    }

    #[test]
    fn leaves_an_anonymous_class_untouched() {
        let source = r#"<?php
$logger = new class {
};"#;
        check(source, source);
    }

    #[test]
    fn leaves_a_class_whose_name_is_declared_twice_untouched() {
        let source = r#"<?php
class Ledger
{
}

class Ledger
{
}"#;
        check(source, source);
    }

    #[test]
    fn leaves_a_doctrine_entity_marked_by_attribute_untouched() {
        let source = r#"<?php
#[ORM\Entity]
class Product
{
}"#;
        check(source, source);
    }

    #[test]
    fn leaves_a_doctrine_entity_marked_by_annotation_untouched() {
        let source = r#"<?php
/**
 * @ORM\Entity
 */
class Customer
{
}"#;
        check(source, source);
    }

    #[test]
    fn leaves_a_doctrine_mapped_superclass_untouched() {
        let source = r#"<?php
#[ORM\MappedSuperclass]
class BaseEntity
{
}"#;
        check(source, source);
    }

    #[test]
    fn leaves_a_class_with_a_loadmetadata_static_mapping_untouched() {
        let source = r#"<?php
class Legacy
{
    public static function loadMetadata($metadata)
    {
    }
}"#;
        check(source, source);
    }

    #[test]
    fn leaves_a_class_mocked_by_createmock_untouched() {
        check(
            r#"<?php
class Mailer
{
}

class MailerTest
{
    public function test()
    {
        $this->createMock(Mailer::class);
    }
}"#,
            r#"<?php
class Mailer
{
}

final class MailerTest
{
    public function test()
    {
        $this->createMock(Mailer::class);
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_class_mocked_by_mockery_untouched() {
        check(
            r#"<?php
class Payment
{
}

class PaymentTest
{
    public function test()
    {
        Mockery::mock(Payment::class);
    }
}"#,
            r#"<?php
class Payment
{
}

final class PaymentTest
{
    public function test()
    {
        Mockery::mock(Payment::class);
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_class_extended_by_an_anonymous_class_untouched() {
        let source = r#"<?php
class CampaignSubscriber
{
}

$subscriber = new class extends CampaignSubscriber {
};"#;
        check(source, source);
    }

    #[test]
    fn leaves_a_class_extended_by_an_anonymous_class_with_arguments_untouched() {
        let source = r#"<?php
namespace App;

class CampaignSubscriber
{
}

$subscriber = new class(static::getContainer()->get('translator')) extends CampaignSubscriber {
    protected const MAX_PLAYER_IDS_PER_REQUEST = 2;
};"#;
        check(source, source);
    }

    #[test]
    fn resolves_children_across_namespaces() {
        check(
            r#"<?php
namespace App;

class Entity
{
}

class Product extends Entity
{
}"#,
            r#"<?php
namespace App;

class Entity
{
}

final class Product extends Entity
{
}"#,
        );
    }
}
