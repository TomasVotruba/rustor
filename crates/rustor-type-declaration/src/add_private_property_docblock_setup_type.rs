//! Types an untyped private property of a PHPUnit test case with the class its
//! `@var` tag names, when `setUp()` assigns it any value. Requires PHP 7.4+;
//! see setupvartype for the safety checks. Unlike Rector it leaves scalar and
//! union `@var` types alone, trusting a docblock only for a known class.

use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect;
use rustor_base::rule::internal::setupvartype;

/// Types `setUp()`-assigned test properties from their `@var` class.
#[derive(Default)]
pub struct AddPrivatePropertyDocblockSetupType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl AddPrivatePropertyDocblockSetupType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddPrivatePropertyDocblockSetupType {
            php_version,
            class_registry: None,
        }
    }

    /// Resolves subclasses and `@var` classes against project-wide data.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        AddPrivatePropertyDocblockSetupType {
            php_version,
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for AddPrivatePropertyDocblockSetupType {
    fn name(&self) -> &'static str {
        "add-private-property-docblock-setup-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["setup"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 4)))
            || !declares_set_up(root)
        {
            return false;
        }
        setupvartype::apply(
            context.arena,
            root,
            self.php_version,
            self.class_registry.as_deref(),
            &|_| true,
        )
    }
}

/// Whether a class declares `setUp()`, the only method the setup typing reads.
fn declares_set_up(root: &Node<'_>) -> bool {
    let mut found = false;
    inspect(root, &mut |node| {
        if let Node::StmtClass(class) = node
            && class.stmts.iter().flatten().any(|statement| {
                matches!(statement, Node::StmtClassMethod(method)
                    if identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("setUp")))
            })
        {
            found = true;
        }
        !found
    });
    found
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::{Config, parse};

    use super::AddPrivatePropertyDocblockSetupType;
    use rustor_base::rector::{FileContext, Rule};
    use rustor_base::testing::{assert_rule, print};

    fn test_case(modifier: &str, property: &str, set_up_body: &str) -> String {
        let modifier = if modifier.is_empty() {
            String::new()
        } else {
            format!("{modifier} ")
        };
        format!(
            "<?php
namespace Tests;

use App\\Calculator;
use PHPUnit\\Framework\\TestCase;

{modifier}class CalculatorTest extends TestCase
{{
{property}

    protected function setUp(): void
    {{
        {set_up_body}
    }}
}}"
        )
    }

    fn check(source: &str, expected: &str) {
        assert_rule(&AddPrivatePropertyDocblockSetupType::default(), source, expected);
    }

    #[test]
    fn types_an_imported_var_class_and_drops_the_tag() {
        check(
            &test_case(
                "final",
                "    /**\n     * @var Calculator\n     */\n    private $value;",
                "$this->value = $this->create();",
            ),
            &test_case(
                "final",
                "    private \\App\\Calculator $value;",
                "$this->value = $this->create();",
            ),
        );
    }

    #[test]
    fn keeps_a_generic_tag() {
        check(
            &test_case(
                "final",
                "    /** @var \\Iterator<int> */\n    private $value;",
                "$this->value = $this->create();",
            ),
            &test_case(
                "final",
                "    /** @var \\Iterator<int> */\n    private \\Iterator $value;",
                "$this->value = $this->create();",
            ),
        );
    }

    #[test]
    fn keeps_a_tag_with_a_description() {
        check(
            &test_case(
                "final",
                "    /** @var Calculator the calculator */\n    private $value;",
                "$this->value = $this->create();",
            ),
            &test_case(
                "final",
                "    /** @var Calculator the calculator */\n    private \\App\\Calculator $value;",
                "$this->value = $this->create();",
            ),
        );
    }

    #[test]
    fn types_after_a_static_boot_call() {
        check(
            &test_case(
                "final",
                "    /** @var Calculator */\n    private $value;",
                "self::bootKernel();\n        $this->value = $this->create();",
            ),
            &test_case(
                "final",
                "    private \\App\\Calculator $value;",
                "self::bootKernel();\n        $this->value = $this->create();",
            ),
        );
    }

    #[test]
    fn leaves_a_class_that_is_neither_imported_nor_scanned_untouched() {
        let source = test_case(
            "final",
            "    /** @var Missing */\n    private $value;",
            "$this->value = $this->create();",
        );
        check(&source, &source);
    }

    #[test]
    fn leaves_a_scalar_var_untouched() {
        let source = test_case(
            "final",
            "    /** @var string */\n    private $value;",
            "$this->value = $this->create();",
        );
        check(&source, &source);
    }

    #[test]
    fn leaves_a_nullable_var_untouched() {
        let source = test_case(
            "final",
            "    /** @var Calculator|null */\n    private $value;",
            "$this->value = $this->create();",
        );
        check(&source, &source);
    }

    #[test]
    fn leaves_a_property_tear_down_resets_untouched() {
        let source = test_case(
            "final",
            "    /** @var Calculator */\n    private $value;",
            "$this->value = $this->create();\n    }\n\n    protected function tearDown(): void\n    {\n        $this->value = null;",
        );
        check(&source, &source);
    }

    #[test]
    fn leaves_an_assignment_after_a_this_method_call_untouched() {
        let source = test_case(
            "final",
            "    /** @var Calculator */\n    private $value;",
            "$this->boot();\n        $this->value = $this->create();",
        );
        check(&source, &source);
    }

    #[test]
    fn leaves_an_assignment_nested_in_a_condition_untouched() {
        let source = test_case(
            "final",
            "    /** @var Calculator */\n    private $value;",
            "if (true) {\n            $this->value = $this->create();\n        }",
        );
        check(&source, &source);
    }

    #[test]
    fn leaves_a_protected_property_untouched() {
        let source = test_case(
            "final",
            "    /** @var Calculator */\n    protected $value;",
            "$this->value = $this->create();",
        );
        check(&source, &source);
    }

    #[test]
    fn skips_below_php_74() {
        let source = test_case(
            "final",
            "    /** @var Calculator */\n    private $value;",
            "$this->value = $this->create();",
        );
        let arena = Arena::new();
        let result = parse(
            &arena,
            source.as_bytes(),
            Config {
                version: Some(Version::new(8, 1)),
            },
        )
        .expect("supported version");
        let mut root = result.root.expect("root node");
        let context = FileContext::new(&arena, &mut root);
        let changed = AddPrivatePropertyDocblockSetupType::new(Some(Version::new(7, 3))).apply(&mut root, &context);
        assert!(!changed, "the rule returned true for a PHP 7.3 file it leaves alone");
        assert_eq!(print(&root), source);
    }
}
