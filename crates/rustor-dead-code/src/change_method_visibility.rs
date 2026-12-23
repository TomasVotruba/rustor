//! Changes the visibility of configured methods in the direct children of a class, a port of Rector's
//! ChangeMethodVisibilityRector.

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;
use serde_json::Value;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classmember::rewrite_modifiers;
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::visibility;

const CHANGE_METHOD_VISIBILITY_CLASS: &str = "Rector\\Visibility\\ValueObject\\ChangeMethodVisibility";

struct MethodVisibility {
    class: String,
    method: String,
    keyword: &'static str,
}

/// Changes the visibility of the configured methods.
#[derive(Default)]
pub struct ChangeMethodVisibility {
    visibilities: Vec<MethodVisibility>,
}

impl ChangeMethodVisibility {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads ChangeMethodVisibility objects.
    pub fn configure(&mut self, configuration: &str) -> Result<(), String> {
        let items: Vec<Value> = serde_json::from_str(configuration).map_err(|error| error.to_string())?;
        self.visibilities.clear();
        for item in &items {
            let field = |name: &str| item.get(name).and_then(Value::as_str).unwrap_or_default();
            if field("@class") != CHANGE_METHOD_VISIBILITY_CLASS {
                return Err(format!("unsupported configuration {:?}", field("@class")));
            }
            let visibility = item.get("visibility").and_then(Value::as_i64).unwrap_or_default();
            let keyword = match visibility {
                1 => "public",
                2 => "protected",
                4 => "private",
                8 => "static",
                32 => "final",
                // Rector would leave the body on the abstract method, which PHP refuses
                16 => return Err("making a method abstract is not supported".to_string()),
                _ => return Err(format!("unsupported visibility {visibility}")),
            };
            let class = field("class");
            let change = MethodVisibility {
                class: class.strip_prefix('\\').unwrap_or(class).to_string(),
                method: field("method").to_string(),
                keyword,
            };
            if change.class.is_empty() || change.method.is_empty() {
                return Err(format!("incomplete method visibility {item}"));
            }
            self.visibilities.push(change);
        }
        Ok(())
    }
}

impl Rule for ChangeMethodVisibility {
    fn name(&self) -> &'static str {
        "change-method-visibility"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self.visibilities.is_empty() {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            let Some(parent_name) = class.extends.as_ref().and_then(resolved_name) else {
                return true;
            };
            let parent_name = parent_name.strip_prefix('\\').unwrap_or(parent_name);
            for statement in class.stmts.iter_mut().flatten() {
                let Node::StmtClassMethod(method) = statement else {
                    continue;
                };
                let Some(name) = identifier_name(method.name.as_ref()).map(str::to_string) else {
                    continue;
                };
                for change in &self.visibilities {
                    if !change.class.eq_ignore_ascii_case(parent_name) || !change.method.eq_ignore_ascii_case(&name) {
                        continue;
                    }
                    if matches!(change.keyword, "static" | "final") {
                        // an abstract method cannot be final
                        if has_modifier(method, change.keyword)
                            || (change.keyword == "final" && has_modifier(method, "abstract"))
                        {
                            continue;
                        }
                        rewrite_modifiers(context.arena, method, |modifiers| {
                            modifiers.insert(change.keyword.to_string());
                        });
                    } else {
                        visibility::set(
                            context.arena,
                            &mut method.modifiers,
                            Some(&mut method.function_tkn),
                            change.keyword,
                        );
                    }
                    changed = true;
                }
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    const CONFIGURATION: &str = r#"[
	{"@class": "Rector\\Visibility\\ValueObject\\ChangeMethodVisibility", "class": "Source\\ParentObject", "method": "toBePublicMethod", "visibility": 1},
	{"@class": "Rector\\Visibility\\ValueObject\\ChangeMethodVisibility", "class": "Source\\ParentObject", "method": "toBeProtectedMethod", "visibility": 2},
	{"@class": "Rector\\Visibility\\ValueObject\\ChangeMethodVisibility", "class": "Source\\ParentObject", "method": "toBePrivateMethod", "visibility": 4},
	{"@class": "Rector\\Visibility\\ValueObject\\ChangeMethodVisibility", "class": "Source\\ParentObject", "method": "toBePublicStaticMethod", "visibility": 1}
]"#;

    fn check(source: &str, expected: &str) {
        let mut rule = ChangeMethodVisibility::new();
        rule.configure(CONFIGURATION).expect("configuration");
        assert_rule(&rule, source, expected);
    }

    #[test]
    fn changes_each_configured_visibility() {
        check(
            "<?php namespace Fixture; use Source\\ParentObject; class ClassThatInherits extends ParentObject {\n    private function toBePublicMethod() {}\n    public function toBeProtectedMethod() {}\n    protected function toBePrivateMethod() {}\n}",
            "<?php namespace Fixture; use Source\\ParentObject; class ClassThatInherits extends ParentObject {\n    public function toBePublicMethod() {}\n    protected function toBeProtectedMethod() {}\n    private function toBePrivateMethod() {}\n}",
        );
    }

    #[test]
    fn adds_static_and_final() {
        let mut rule = ChangeMethodVisibility::new();
        rule.configure(
            r#"[
	{"@class": "Rector\\Visibility\\ValueObject\\ChangeMethodVisibility", "class": "Base", "method": "one", "visibility": 8},
	{"@class": "Rector\\Visibility\\ValueObject\\ChangeMethodVisibility", "class": "Base", "method": "two", "visibility": 32},
	{"@class": "Rector\\Visibility\\ValueObject\\ChangeMethodVisibility", "class": "Base", "method": "three", "visibility": 32}
]"#,
        )
        .expect("configuration");
        assert_rule(
            &rule,
            "<?php abstract class A extends Base {\n    public function one() {}\n    // note\n    function two() {}\n    abstract function three();\n}",
            "<?php abstract class A extends Base {\n    public static function one() {}\n    // note\n    final function two() {}\n    abstract function three();\n}",
        );
    }

    #[test]
    fn adds_a_visibility_to_a_static_method_without_one() {
        check(
            "<?php namespace Fixture; use Source\\ParentObject; class ClassThatInherits2 extends ParentObject {\n    static function toBePublicStaticMethod() {}\n}",
            "<?php namespace Fixture; use Source\\ParentObject; class ClassThatInherits2 extends ParentObject {\n    public static function toBePublicStaticMethod() {}\n}",
        );
    }

    #[test]
    fn changes_an_anonymous_child() {
        check(
            r"<?php $object = new class extends \Source\ParentObject { protected function toBePublicMethod() {} };",
            r"<?php $object = new class extends \Source\ParentObject { public function toBePublicMethod() {} };",
        );
    }

    #[test]
    fn skips_a_grandchild() {
        let source = r"<?php namespace Fixture; class Grandchild extends ClassThatInherits { private function toBePublicMethod() {} }";
        check(source, source);
    }

    #[test]
    fn skips_the_configured_class_itself() {
        let source = r"<?php namespace Source; class ParentObject { private function toBePublicMethod() {} }";
        check(source, source);
    }

    #[test]
    fn skips_another_method() {
        let source =
            r"<?php namespace Fixture; class Child extends \Source\ParentObject { private function other() {} }";
        check(source, source);
    }

    #[test]
    fn without_configuration() {
        let source = r"<?php class Child extends \Source\ParentObject { private function toBePublicMethod() {} }";
        assert_rule(&ChangeMethodVisibility::new(), source, source);
    }

    #[test]
    fn unsupported_visibility() {
        let mut rule = ChangeMethodVisibility::new();
        let configuration = r#"[{"@class": "Rector\\Visibility\\ValueObject\\ChangeMethodVisibility", "class": "A", "method": "a", "visibility": 16}]"#;
        assert!(rule.configure(configuration).is_err());
    }
}
