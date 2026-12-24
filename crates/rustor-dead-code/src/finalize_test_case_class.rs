//! Marks a PHPUnit test class `final`: a class named `*Test` that extends
//! `PHPUnit\Framework\TestCase`, directly or through collected classes. A
//! `*TestCase` or abstract class stays open, as does any class another
//! collected class extends.

use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::attributes_resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope::prepend_final;
use rustor_base::rule::internal::nodeutil::has_modifier_in;
use rustor_base::rule::internal::nodewalk::inspect_mut;

const TEST_CASE_CLASS: &str = "PHPUnit\\Framework\\TestCase";

/// Marks PHPUnit test classes final.
#[derive(Default)]
pub struct FinalizeTestCaseClass {
    class_registry: Option<Arc<Registry>>,
    signatures: Option<Arc<Collector>>,
}

impl FinalizeTestCaseClass {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves the extended classes against project-wide data, the test case
    /// ancestry also through vendor classes.
    pub fn with_registry(class_registry: Arc<Registry>, signatures: Arc<Collector>) -> Self {
        FinalizeTestCaseClass {
            class_registry: Some(class_registry),
            signatures: Some(signatures),
        }
    }
}

impl Rule for FinalizeTestCaseClass {
    fn name(&self) -> &'static str {
        "finalize-test-case-class"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let local;
        let class_registry = match &self.class_registry {
            Some(class_registry) => class_registry.as_ref(),
            None => {
                let mut registry = Registry::new();
                registry.collect(root);
                local = registry;
                &local
            }
        };
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if class.name.is_none()
                || has_modifier_in(class.modifiers.as_deref(), "abstract")
                || has_modifier_in(class.modifiers.as_deref(), "final")
            {
                return true;
            }
            let Some(class_fqn) = attributes_resolved_name(&class.attributes) else {
                return true;
            };
            if class_fqn.ends_with("TestCase") || !class_fqn.ends_with("Test") {
                return true;
            }
            if !class_registry.is_unique(class_fqn)
                || class_registry.is_extended(class_fqn)
                || !(class_registry.is_subtype_of(class_fqn, TEST_CASE_CLASS)
                    || self
                        .signatures
                        .as_ref()
                        .is_some_and(|signatures| signatures.is_subtype_of(class_fqn, TEST_CASE_CLASS)))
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::FinalizeTestCaseClass;
    use rustor_base::classresolver::Registry;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::{assert_rule, with_root};

    #[test]
    fn applies() {
        let cases = [
            // finalizes a test extending TestCase
            (
                "<?php\nuse PHPUnit\\Framework\\TestCase;\nclass SomeTest extends TestCase {}",
                "<?php\nuse PHPUnit\\Framework\\TestCase;\nfinal class SomeTest extends TestCase {}",
            ),
            // finalizes a test extending an abstract test case
            (
                "<?php\nfinal class SomeTest extends BaseTestCase {}\nabstract class BaseTestCase extends \\PHPUnit\\Framework\\TestCase {}\nclass OtherTest extends BaseTestCase {}",
                "<?php\nfinal class SomeTest extends BaseTestCase {}\nabstract class BaseTestCase extends \\PHPUnit\\Framework\\TestCase {}\nfinal class OtherTest extends BaseTestCase {}",
            ),
            // keeps a TestCase suffix
            (
                "<?php\nclass IntegrationTestCase extends \\PHPUnit\\Framework\\TestCase {}",
                "<?php\nclass IntegrationTestCase extends \\PHPUnit\\Framework\\TestCase {}",
            ),
            // keeps a class without the Test suffix
            (
                "<?php\nclass Helper extends \\PHPUnit\\Framework\\TestCase {}",
                "<?php\nclass Helper extends \\PHPUnit\\Framework\\TestCase {}",
            ),
            // keeps an abstract test
            (
                "<?php\nabstract class SomeTest extends \\PHPUnit\\Framework\\TestCase {}",
                "<?php\nabstract class SomeTest extends \\PHPUnit\\Framework\\TestCase {}",
            ),
            // keeps a test of an unknown parent
            (
                "<?php\nclass SomeTest extends KernelTestCase {}",
                "<?php\nclass SomeTest extends KernelTestCase {}",
            ),
            // keeps a test another class extends
            (
                "<?php\nclass SomeTest extends \\PHPUnit\\Framework\\TestCase {}\nclass MoreTest extends SomeTest {}",
                "<?php\nclass SomeTest extends \\PHPUnit\\Framework\\TestCase {}\nfinal class MoreTest extends SomeTest {}",
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&FinalizeTestCaseClass::new(), source, expected);
        }
    }

    #[test]
    fn finalizes_a_test_whose_vendor_parent_extends_test_case() {
        let vendor = "<?php namespace CodeIgniter\\Test; abstract class CIUnitTestCase extends \\PHPUnit\\Framework\\TestCase {}";
        let source = "<?php\nuse CodeIgniter\\Test\\CIUnitTestCase;\nclass LoginTest extends CIUnitTestCase {}";
        let mut registry = Registry::new();
        let mut signatures = Collector::new();
        with_root(vendor, |_, root| signatures.collect(root));
        with_root(source, |_, root| {
            registry.collect(root);
            signatures.collect(root);
        });
        assert_rule(
            &FinalizeTestCaseClass::with_registry(Arc::new(registry), Arc::new(signatures)),
            source,
            "<?php\nuse CodeIgniter\\Test\\CIUnitTestCase;\nfinal class LoginTest extends CIUnitTestCase {}",
        );
    }
}
