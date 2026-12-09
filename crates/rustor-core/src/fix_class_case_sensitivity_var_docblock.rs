//! Fixes the casing of a class name in the `@var` docblock of a property or an
//! expression statement, `@var AutomailingService` becoming
//! `@var AutoMailingService`. The real casing must be proven: a class-like
//! declared in the same file, or a `use` import whose exact spelling the
//! scanned files declare.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Node, is_reserved_type};
use php_parser::visitor::leading::leading_token_mut;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{self, doc_comment, parse_tag_line};
use rustor_base::rule::internal::docclass::{self, Imports, is_class_name};
use rustor_base::rule::internal::nodewalk::{self, leading_token};

/// Rewrites a miscased class name in a `@var` tag to its declared casing.
#[derive(Default)]
pub struct FixClassCaseSensitivityVarDocblock {
    class_registry: Option<Arc<Registry>>,
}

impl FixClassCaseSensitivityVarDocblock {
    pub fn new() -> Self {
        FixClassCaseSensitivityVarDocblock::default()
    }

    /// Trusts, besides the file's own declarations, the spelling of an import
    /// the scanned files declare.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        FixClassCaseSensitivityVarDocblock {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for FixClassCaseSensitivityVarDocblock {
    fn name(&self) -> &'static str {
        "fix-class-case-sensitivity-var-docblock"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut declared = HashMap::new();
        nodewalk::inspect(root, &mut |node| {
            if matches!(
                node,
                Node::StmtClass(_) | Node::StmtInterface(_) | Node::StmtTrait(_) | Node::StmtEnum(_)
            ) && let Some(name) = resolved_name(node)
            {
                let name = name.trim_start_matches('\\');
                declared.insert(name.to_lowercase(), name.to_string());
            }
            true
        });
        let imports = docclass::collect(root);

        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            if !matches!(node, Node::StmtPropertyList(_) | Node::StmtExpression(_)) {
                return true;
            }
            let Some((doc_index, comment)) = doc_comment(leading_token(node)) else {
                return true;
            };
            if let Some(fixed) = self.fixed_docblock(comment, &imports, &declared)
                && let Some(carrier) = leading_token_mut(node)
            {
                docblock::update(arena, carrier, doc_index, &fixed);
                changed = true;
            }
            true
        });
        changed
    }
}

impl FixClassCaseSensitivityVarDocblock {
    /// The docblock with every miscased `@var` class respelled, or none when
    /// nothing changes.
    fn fixed_docblock(&self, comment: &str, imports: &Imports, declared: &HashMap<String, String>) -> Option<String> {
        let mut lines: Vec<String> = comment.split('\n').map(str::to_string).collect();
        let mut changed = false;
        for line in &mut lines {
            let Some(tag) = parse_tag_line(line) else {
                continue;
            };
            if tag.name != "@var" || !is_class_name(&tag.r#type) {
                continue;
            }
            let Some(corrected) = self.corrected_name(&tag.r#type, imports, declared) else {
                continue;
            };
            let Some(tag_start) = line.find("@var") else {
                continue;
            };
            let after_tag = tag_start + "@var".len();
            let type_start = line.len() - line[after_tag..].trim_start_matches([' ', '\t']).len();
            if !line[type_start..].starts_with(&tag.r#type) {
                continue;
            }
            *line = format!(
                "{}{}{}",
                &line[..type_start],
                corrected,
                &line[type_start + tag.r#type.len()..]
            );
            changed = true;
        }
        changed.then(|| lines.join("\n"))
    }

    /// The written name respelled with the proven casing of the class it
    /// refers to, none when the casing is unproven, already right, or the
    /// difference is more than casing.
    fn corrected_name(&self, written: &str, imports: &Imports, declared: &HashMap<String, String>) -> Option<String> {
        if is_reserved_type(written.trim_start_matches('\\')) {
            return None;
        }
        let candidate = imports.resolve(written)?;
        let real_name = match declared.get(&candidate.to_lowercase()) {
            Some(real_name) => real_name.clone(),
            None => {
                if !self
                    .class_registry
                    .as_deref()
                    .is_some_and(|registry| registry.is_unique(&candidate))
                {
                    return None;
                }
                candidate
            }
        };

        let bare = written.strip_prefix('\\').unwrap_or(written);
        let written_count = bare.split('\\').count();
        let real_parts: Vec<&str> = real_name.split('\\').collect();
        if real_parts.len() < written_count {
            return None;
        }
        let real_tail = real_parts[real_parts.len() - written_count..].join("\\");
        // an alias or a partial name is not a casing difference
        if !real_tail.eq_ignore_ascii_case(bare) {
            return None;
        }
        let corrected = format!("{}{real_tail}", &written[..written.len() - bare.len()]);
        (corrected != written).then_some(corrected)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::ast::Arena;
    use php_parser::parser::{Config, parse};
    use php_parser::version::Version;

    use super::FixClassCaseSensitivityVarDocblock;
    use rustor_base::classresolver::Registry;
    use rustor_base::rector::{FileContext, Rule};
    use rustor_base::testing::print;

    /// Stands in for the Source directory of Rector's fixtures, declared in
    /// another file and known through the registry.
    const SOURCES: &str = "<?php
namespace Source;
final class AutoMailingService {}
";

    fn check(source: &str, expected: &str) {
        let arena = Arena::new();
        let config = || Config {
            version: Some(Version::new(8, 4)),
        };
        let mut sources_root = parse(&arena, SOURCES.as_bytes(), config())
            .expect("supported version")
            .root
            .expect("root node");
        let mut root = parse(&arena, source.as_bytes(), config())
            .expect("supported version")
            .root
            .expect("root node");
        FileContext::new(&arena, &mut sources_root);
        let context = FileContext::new(&arena, &mut root);
        let mut registry = Registry::new();
        registry.collect(&sources_root);
        registry.collect(&root);
        let before = print(&root);
        let changed = FixClassCaseSensitivityVarDocblock::with_registry(Arc::new(registry)).apply(&mut root, &context);
        let actual = print(&root);
        assert!(
            changed || before == actual,
            "the rule changed the tree but reported no change"
        );
        assert_eq!(actual, expected, "\nexpected:\n{expected}\n\ngot:\n{actual}");
    }

    #[test]
    fn fixes_an_inline_var_through_an_import_the_project_declares() {
        check(
            r"<?php namespace Fixture; use Source\AutoMailingService; final class InlineVar { public function run() {
        /** @var AutomailingService $service */
        $service = $this->getService();
        return $service; } }",
            r"<?php namespace Fixture; use Source\AutoMailingService; final class InlineVar { public function run() {
        /** @var AutoMailingService $service */
        $service = $this->getService();
        return $service; } }",
        );
    }

    #[test]
    fn fixes_a_property_var() {
        check(
            r"<?php namespace Fixture; use Source\AutoMailingService; final class PropertyVar {
    /**
     * @var AUTOMAILINGSERVICE
     */
    private $service; }",
            r"<?php namespace Fixture; use Source\AutoMailingService; final class PropertyVar {
    /**
     * @var AutoMailingService
     */
    private $service; }",
        );
    }

    #[test]
    fn fixes_a_class_declared_in_the_same_file_fully_qualified_too() {
        check(
            r"<?php namespace Fixture; final class LocalService {} final class A { /** @var localservice */ private $first; /** @var \fixture\LOCALSERVICE */ private $second; }",
            r"<?php namespace Fixture; final class LocalService {} final class A { /** @var LocalService */ private $first; /** @var \Fixture\LocalService */ private $second; }",
        );
    }

    #[test]
    fn skips_correct_names_scalars_and_self() {
        let source = r"<?php namespace Fixture; use Source\AutoMailingService; final class SkipCorrectAndScalar { /** @var AutoMailingService */ private $service; /** @var string */ private $name; public function run() { /** @var self $self */ $self = $this; return $self; } }";
        check(source, source);
    }

    #[test]
    fn skips_an_unknown_class_and_an_import_the_project_does_not_declare() {
        let source = r"<?php namespace Fixture; use Vendor\SomeService; final class SkipUnknownClass { /** @var SomeNonExistingService */ private $service; /** @var someservice */ private $other; }";
        check(source, source);
    }

    #[test]
    fn skips_an_aliased_import() {
        let source = r"<?php namespace Fixture; use Source\AutoMailingService as Mailer; final class A { /** @var mailer */ private $service; }";
        check(source, source);
    }
}
