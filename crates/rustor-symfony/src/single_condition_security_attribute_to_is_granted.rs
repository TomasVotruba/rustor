//! Turns a Sensio `#[Security("is_granted('ROLE')")]` checking one role into `#[IsGranted('ROLE')]` - port of
//! Rector's SingleConditionSecurityAttributeToIsGrantedRector.

use php_parser::ast::Node;
use php_parser::visitor::leading::leading_token;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{inspect_mut, set_leading_trivia};
use rustor_base::rule::internal::symfony::{access_right, is_granted, security_expression};

/// Rewrites the attributes.
pub struct SingleConditionSecurityAttributeToIsGranted;

impl Rule for SingleConditionSecurityAttributeToIsGranted {
    fn name(&self) -> &'static str {
        "single-condition-security-attribute-to-is-granted"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::AttributeGroup(group) = node else {
                return true;
            };
            for attribute_node in group.attrs.iter_mut().flatten() {
                let Node::Attribute(attribute) = &*attribute_node else {
                    continue;
                };
                let Some(right) = security_expression(attribute).and_then(|expression| access_right(&expression))
                else {
                    continue;
                };
                let Some(Node::AttributeGroup(replacement)) = is_granted(arena, &right) else {
                    continue;
                };
                let Some(mut granted) = replacement.attrs.as_mut().and_then(|attrs| attrs.pop()) else {
                    continue;
                };
                if leading_token(&granted).is_some()
                    && let Some(replaced) = leading_token(attribute_node)
                {
                    set_leading_trivia(arena, &mut granted, replaced.free_floating);
                }
                *attribute_node = granted;
                changed = true;
                break;
            }
            false
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::SingleConditionSecurityAttributeToIsGranted;
    use rustor_base::testing::assert_rule;

    #[test]
    fn has_role() {
        assert_rule(
            &SingleConditionSecurityAttributeToIsGranted,
            r#"<?php

use Sensio\Bundle\FrameworkExtraBundle\Configuration\Security;

final class ControllerWithSecurityAttribute
{
    #[Security("has_role('SOME_USER')")]
    public function index()
    {
    }
}"#,
            r#"<?php

use Sensio\Bundle\FrameworkExtraBundle\Configuration\Security;

final class ControllerWithSecurityAttribute
{
    #[\Sensio\Bundle\FrameworkExtraBundle\Configuration\IsGranted('SOME_USER')]
    public function index()
    {
    }
}"#,
        );
    }

    #[test]
    fn is_granted() {
        assert_rule(
            &SingleConditionSecurityAttributeToIsGranted,
            r#"<?php

use Sensio\Bundle\FrameworkExtraBundle\Configuration\Security;

final class WithIsGranted
{
    #[Security("is_granted('SOME_USER')")]
    public function index()
    {
    }
}"#,
            r#"<?php

use Sensio\Bundle\FrameworkExtraBundle\Configuration\Security;

final class WithIsGranted
{
    #[\Sensio\Bundle\FrameworkExtraBundle\Configuration\IsGranted('SOME_USER')]
    public function index()
    {
    }
}"#,
        );
    }

    #[test]
    fn skips_several_conditions() {
        let source = r#"<?php

use Sensio\Bundle\FrameworkExtraBundle\Configuration\Security;

final class SkipMultiples
{
    #[Security("has_role('SOME_USER') or has_role('SOME_USER2')")]
    public function index()
    {
    }
}"#;
        assert_rule(&SingleConditionSecurityAttributeToIsGranted, source, source);
    }

    #[test]
    fn skips_another_security_attribute() {
        let source = r#"<?php

use App\Security;

final class SkipOtherSecurity
{
    #[Security("has_role('SOME_USER')")]
    public function index()
    {
    }
}"#;
        assert_rule(&SingleConditionSecurityAttributeToIsGranted, source, source);
    }
}
