//! Renames fetches of configured constants, a port of Rector's
//! RenameConstantRector.

use std::collections::HashMap;

use php_parser::ast::{Arena, IntoNode, Name, Node, Vec};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{name_part, text};
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token};
use rustor_base::rule::internal::tokens::Trivia;

/// Renames each fetch of an old constant to its configured new name.
#[derive(Default)]
pub struct RenameConstant {
    /// Keyed by the lowercased old name, as Rector matches a fetch
    /// case-insensitively.
    old_to_new_constant: HashMap<String, String>,
}

impl RenameConstant {
    pub fn new() -> Self {
        RenameConstant::default()
    }

    /// Reads the old to new constant name map.
    pub fn configure(&mut self, configuration: &str) -> Result<(), String> {
        let trimmed = configuration.trim();
        let mut old_to_new_constant: HashMap<String, String> = HashMap::new();
        if !trimmed.is_empty() && trimmed != "[]" && trimmed != "null" {
            old_to_new_constant = serde_json::from_str(trimmed).map_err(|error| error.to_string())?;
        }
        self.old_to_new_constant = old_to_new_constant
            .into_iter()
            .map(|(old, new)| (old.to_lowercase(), new))
            .collect();
        Ok(())
    }
}

impl Rule for RenameConstant {
    fn name(&self) -> &'static str {
        "rename-constant"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self.old_to_new_constant.is_empty() {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::ExprConstFetch(fetch) = node else {
                return true;
            };
            let Some(constant) = fetch.r#const.as_ref() else {
                return true;
            };
            let Some(name) = written_name(constant) else {
                return true;
            };
            let Some(new_constant) = self.old_to_new_constant.get(&name.to_lowercase()) else {
                return true;
            };
            let leading = leading_token(constant).and_then(|token| token.free_floating);
            fetch.r#const = Some(new_name(context.arena, new_constant, leading));
            changed = true;
            true
        });
        changed
    }
}

/// The parts of a name joined as written, without a leading backslash or
/// namespace keyword, as Rector reads the name of a fetch.
fn written_name(node: &Node<'_>) -> Option<String> {
    let parts = match node {
        Node::Name(name) => name.parts.as_deref(),
        Node::NameFullyQualified(name) => name.parts.as_deref(),
        Node::NameRelative(name) => name.parts.as_deref(),
        _ => return None,
    };
    let mut values = std::vec::Vec::new();
    for part in parts.unwrap_or_default() {
        let Node::NamePart(part) = part else {
            return None;
        };
        values.push(text(part.value));
    }
    (!values.is_empty()).then(|| values.join("\\"))
}

/// Builds a plain, unqualified-form name, as Rector does.
fn new_name<'a>(arena: &'a Arena, constant: &str, leading: Trivia<'a>) -> Node<'a> {
    let mut parts = Vec::new_in(arena);
    for (index, segment) in constant.split('\\').enumerate() {
        parts.push(name_part(arena, segment, if index == 0 { leading } else { None }));
    }
    Name {
        parts: Some(parts),
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    const CONFIGURATION: &str = r#"{"MYSQL_ASSOC": "MYSQLI_ASSOC", "OLD_CONSTANT": "NEW_CONSTANT"}"#;

    fn configured() -> RenameConstant {
        let mut rule = RenameConstant::new();
        rule.configure(CONFIGURATION).expect("configuration");
        rule
    }

    #[test]
    fn renames_a_constant_fetch_in_a_namespace() {
        assert_rule(
            &configured(),
            "<?php\nnamespace App;\n\nfinal class Fixture\n{\n    public function run()\n    {\n        return MYSQL_ASSOC;\n    }\n}",
            "<?php\nnamespace App;\n\nfinal class Fixture\n{\n    public function run()\n    {\n        return MYSQLI_ASSOC;\n    }\n}",
        );
    }

    #[test]
    fn renames_every_configured_constant() {
        assert_rule(
            &configured(),
            "<?php $a = [OLD_CONSTANT, MYSQL_ASSOC];",
            "<?php $a = [NEW_CONSTANT, MYSQLI_ASSOC];",
        );
    }

    #[test]
    fn matches_the_old_name_case_insensitively() {
        assert_rule(
            &configured(),
            "<?php $a = [mysql_assoc, Old_Constant];",
            "<?php $a = [MYSQLI_ASSOC, NEW_CONSTANT];",
        );
    }

    #[test]
    fn leaves_a_class_constant_alone() {
        assert_rule(
            &configured(),
            "<?php $a = Foo::MYSQL_ASSOC;",
            "<?php $a = Foo::MYSQL_ASSOC;",
        );
    }

    #[test]
    fn without_configuration_changes_nothing() {
        let source = "<?php return MYSQL_ASSOC;";
        assert_rule(&RenameConstant::new(), source, source);
    }
}
