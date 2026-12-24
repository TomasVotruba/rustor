//! Drops the `test` prefix from a data provider method, which PHPUnit would
//! otherwise run as a test, and from the `@dataProvider` tags naming it - port
//! of Rector's RemoveDataProviderTestPrefixRector.
//!
//! The method is renamed only when nothing else can reach it by its old name:
//! the class cannot be extended, nothing in it but the `@dataProvider` tags
//! names the method, and the new name is free and no TestCase method.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, Node, StmtClass, StmtClassMethod};
use php_parser::visitor::nsresolver::attributes_resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::localcallee;
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name, text};
use rustor_base::rule::internal::nodewalk::inspect;
use rustor_base::rule::internal::phpunit::TestClasses;
use rustor_base::rule::internal::tokens;

/// TestCase and Assert methods a renamed provider must not override, lowercased.
const TEST_CASE_METHODS: [&str; 29] = [
    "run",
    "count",
    "name",
    "tostring",
    "getname",
    "setname",
    "setup",
    "teardown",
    "setupbeforeclass",
    "teardownafterclass",
    "runtest",
    "runbare",
    "status",
    "result",
    "groups",
    "size",
    "dataname",
    "datasetasstring",
    "sortid",
    "provides",
    "requires",
    "assertpreconditions",
    "assertpostconditions",
    "onnotsuccessfultest",
    "expectoutputstring",
    "expectoutputregex",
    "fail",
    "marktestskipped",
    "marktestincomplete",
];

/// Renames `test`-prefixed data providers of test classes nothing extends.
/// Without a registry only final classes qualify.
#[derive(Default)]
pub struct RemoveDataProviderTestPrefix {
    class_registry: Option<Arc<Registry>>,
}

impl RemoveDataProviderTestPrefix {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads the scanned classes, to tell whether a test class is extended.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        RemoveDataProviderTestPrefix {
            class_registry: Some(class_registry),
        }
    }

    /// Whether no subclass can reach the provider by its old name: the class
    /// is final, or no scanned class extends it.
    fn cannot_be_extended(&self, class: &StmtClass<'_>) -> bool {
        for modifier in class.modifiers.iter().flatten() {
            match identifier_name(Some(modifier)).map(str::to_lowercase).as_deref() {
                Some("final") => return true,
                Some("abstract") => return false,
                _ => {}
            }
        }
        let Some(class_registry) = &self.class_registry else {
            return false;
        };
        let Some(class_fqn) = attributes_resolved_name(&class.attributes) else {
            return false;
        };
        class_registry.is_unique(class_fqn) && !class_registry.is_extended(class_fqn)
    }
}

impl Rule for RemoveDataProviderTestPrefix {
    fn name(&self) -> &'static str {
        "remove-data-provider-test-prefix"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let arena = context.arena;
        let mut changed = false;
        test_classes.each_mut(root, &mut |node| {
            let renames = match &*node {
                Node::StmtClass(class) if self.cannot_be_extended(class) => renames(node, class),
                _ => return,
            };
            if renames.is_empty() {
                return;
            }
            let Node::StmtClass(class) = node else {
                return;
            };
            changed = true;
            for statement in class.stmts.iter_mut().flatten() {
                let Node::StmtClassMethod(method) = statement else {
                    continue;
                };
                rewrite_tags(arena, method, &renames);
                let Some(Node::Identifier(identifier)) = &mut method.name else {
                    continue;
                };
                let own = text(identifier.value);
                let Some(new_name) = renames
                    .iter()
                    .find_map(|(old, new)| old.eq_ignore_ascii_case(own).then_some(new))
                else {
                    continue;
                };
                let value: &'a str = arena.alloc_str(new_name);
                identifier.value = Some(value.as_bytes());
                if let Some(token) = identifier.identifier_tkn {
                    identifier.identifier_tkn = Some(tokens::with_value(arena, token, new_name));
                }
            }
        });
        changed
    }
}

/// Picks the providers to rename, old name to new name.
fn renames(class_node: &Node<'_>, class: &StmtClass<'_>) -> HashMap<String, String> {
    let mut references: Vec<String> = Vec::new();
    for method in methods(class) {
        let Some((_, comment)) = docblock::doc_comment(docblock::method_leading_token(method)) else {
            continue;
        };
        for line in comment.split('\n') {
            if let Some(tag) = DataProviderTag::parse(line)
                && !references.iter().any(|seen| seen == tag.name)
            {
                references.push(tag.name.to_string());
            }
        }
    }

    let mut result = HashMap::new();
    for old_name in references {
        if old_name.len() <= 4 || !old_name.is_ascii() {
            continue;
        }
        let new_name = format!("{}{}", old_name[4..5].to_ascii_lowercase(), &old_name[5..]);
        if !is_identifier(&new_name) || TEST_CASE_METHODS.contains(&new_name.to_lowercase().as_str()) {
            continue;
        }
        let Some(provider) = localcallee::method(class, &old_name) else {
            continue;
        };
        if has_modifier(provider, "private") || localcallee::method(class, &new_name).is_some() {
            continue;
        }
        if named_elsewhere(class_node, provider, &old_name) {
            continue;
        }
        result.insert(old_name, new_name);
    }
    result
}

/// Points the `@dataProvider` tags of the method at the renamed providers.
fn rewrite_tags<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>, renames: &HashMap<String, String>) {
    let Some(carrier) = docblock::method_leading_token_mut(method) else {
        return;
    };
    let Some((doc_index, comment)) = docblock::doc_comment(Some(carrier)) else {
        return;
    };
    let mut changed = false;
    let lines: Vec<String> = comment
        .split('\n')
        .map(|line| {
            let Some(tag) = DataProviderTag::parse(line) else {
                return line.to_string();
            };
            let Some(new_name) = renames.get(tag.name) else {
                return line.to_string();
            };
            changed = true;
            format!("{}{}{}{}", tag.prefix, new_name, tag.parentheses, tag.trailing)
        })
        .collect();
    if changed {
        docblock::update(arena, carrier, doc_index, &lines.join("\n"));
    }
}

/// A docblock line `* @dataProvider testName()`, split into its parts.
struct DataProviderTag<'l> {
    prefix: &'l str,
    name: &'l str,
    parentheses: &'l str,
    trailing: &'l str,
}

impl<'l> DataProviderTag<'l> {
    /// Matches `^([ \t]*\*[ \t]*@dataProvider[ \t]+)(test[A-Za-z0-9_]*)(\(\))?([ \t]*)$`.
    fn parse(line: &'l str) -> Option<Self> {
        let blank = |each: char| each == ' ' || each == '\t';
        let rest = line.trim_start_matches(blank).strip_prefix('*')?;
        let rest = rest.trim_start_matches(blank).strip_prefix("@dataProvider")?;
        let name_part = rest.trim_start_matches(blank);
        if name_part.len() == rest.len() || !name_part.starts_with("test") {
            return None;
        }
        let prefix = &line[..line.len() - name_part.len()];
        let name_end = name_part
            .find(|each: char| !(each.is_ascii_alphanumeric() || each == '_'))
            .unwrap_or(name_part.len());
        let (name, rest) = name_part.split_at(name_end);
        let (parentheses, trailing) = match rest.strip_prefix("()") {
            Some(after) => ("()", after),
            None => ("", rest),
        };
        trailing.chars().all(blank).then_some(DataProviderTag {
            prefix,
            name,
            parentheses,
            trailing,
        })
    }
}

fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && chars.all(|each| each.is_ascii_alphanumeric() || each == '_')
}

fn methods<'t, 'a>(class: &'t StmtClass<'a>) -> impl Iterator<Item = &'t StmtClassMethod<'a>> {
    class.stmts.iter().flatten().filter_map(|statement| match statement {
        Node::StmtClassMethod(method) => Some(&**method),
        _ => None,
    })
}

/// Whether anything in the class besides the provider's declaration names it:
/// a call, a callable, an attribute argument.
fn named_elsewhere(class: &Node<'_>, provider: &StmtClassMethod<'_>, name: &str) -> bool {
    let declaration = match &provider.name {
        Some(Node::Identifier(identifier)) => Some(&**identifier as *const _ as usize),
        _ => None,
    };
    let lowered = name.to_lowercase();
    let mut found = false;
    inspect(class, &mut |node| {
        match node {
            Node::Identifier(identifier)
                if Some(&**identifier as *const _ as usize) != declaration
                    && text(identifier.value).eq_ignore_ascii_case(name) =>
            {
                found = true
            }
            Node::ScalarString(string) if text(string.value).to_lowercase().contains(&lowered) => found = true,
            Node::ScalarEncapsedStringPart(part) if text(part.value).to_lowercase().contains(&lowered) => found = true,
            _ => {}
        }
        !found
    });
    found
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::RemoveDataProviderTestPrefix;
    use rustor_base::classresolver::Registry;
    use rustor_base::testing::{assert_rule, with_root};

    fn registry(sources: &[&str]) -> Arc<Registry> {
        let mut registry = Registry::new();
        for source in sources {
            with_root(source, |_, root| registry.collect(root));
        }
        Arc::new(registry)
    }

    const NOT_FINAL: &str = r#"<?php

class SomeTest extends \PHPUnit\Framework\TestCase
{
    /**
     * @dataProvider testProvideData
     */
    public function test()
    {
    }

    public function testProvideData()
    {
        return ['123'];
    }
}"#;

    #[test]
    fn fixture() {
        let source = r#"<?php

final class SomeClass extends \PHPUnit\Framework\TestCase
{
    /**
     * @dataProvider testProvideData()
     */
    public function test()
    {
        $nothing = 5;
    }

    public function testProvideData()
    {
        return ['123'];
    }
}"#;
        assert_rule(
            &RemoveDataProviderTestPrefix::new(),
            source,
            r#"<?php

final class SomeClass extends \PHPUnit\Framework\TestCase
{
    /**
     * @dataProvider provideData()
     */
    public function test()
    {
        $nothing = 5;
    }

    public function provideData()
    {
        return ['123'];
    }
}"#,
        );
    }

    #[test]
    fn multiple_data_providers() {
        let source = r#"<?php

final class MultipleDataProviders extends \PHPUnit\Framework\TestCase
{
    /**
     * @dataProvider testProvideData()
     * @dataProvider testNextProvideData2()
     * @dataProvider testNextProvideData()
     */
    public function test()
    {
        $nothing = 5;
    }

    public function testProvideData()
    {
        return ['123'];
    }

    public function testNextProvideData2()
    {
        return ['123'];
    }

    public function testNextProvideData()
    {
        return ['123'];
    }
}"#;
        assert_rule(
            &RemoveDataProviderTestPrefix::new(),
            source,
            r#"<?php

final class MultipleDataProviders extends \PHPUnit\Framework\TestCase
{
    /**
     * @dataProvider provideData()
     * @dataProvider nextProvideData2()
     * @dataProvider nextProvideData()
     */
    public function test()
    {
        $nothing = 5;
    }

    public function provideData()
    {
        return ['123'];
    }

    public function nextProvideData2()
    {
        return ['123'];
    }

    public function nextProvideData()
    {
        return ['123'];
    }
}"#,
        );
    }

    #[test]
    fn with_test_annotation() {
        let source = r#"<?php

final class WithTestAnnotation extends \PHPUnit\Framework\TestCase
{
    /**
     * @test
     * @dataProvider testProvideDataForWithATestAnnotation()
     */
    public function test()
    {
        $nothing = 5;
    }

    public function testProvideDataForWithATestAnnotation()
    {
        return ['123'];
    }
}"#;
        assert_rule(
            &RemoveDataProviderTestPrefix::new(),
            source,
            r#"<?php

final class WithTestAnnotation extends \PHPUnit\Framework\TestCase
{
    /**
     * @test
     * @dataProvider provideDataForWithATestAnnotation()
     */
    public function test()
    {
        $nothing = 5;
    }

    public function provideDataForWithATestAnnotation()
    {
        return ['123'];
    }
}"#,
        );
    }

    #[test]
    fn skips_a_provider_called_elsewhere() {
        let source = r#"<?php

final class SomeTest extends \PHPUnit\Framework\TestCase
{
    /**
     * @dataProvider testProvideData()
     */
    public function test()
    {
        $data = $this->testProvideData();
    }

    public function testProvideData()
    {
        return ['123'];
    }
}"#;
        assert_rule(
            &RemoveDataProviderTestPrefix::new(),
            source,
            r#"<?php

final class SomeTest extends \PHPUnit\Framework\TestCase
{
    /**
     * @dataProvider testProvideData()
     */
    public function test()
    {
        $data = $this->testProvideData();
    }

    public function testProvideData()
    {
        return ['123'];
    }
}"#,
        );
    }

    #[test]
    fn skips_a_provider_whose_new_name_is_taken() {
        let source = r#"<?php

final class SomeTest extends \PHPUnit\Framework\TestCase
{
    /**
     * @dataProvider testProvideData
     */
    public function test()
    {
    }

    public function testProvideData()
    {
        return ['123'];
    }

    public function provideData()
    {
        return ['123'];
    }
}"#;
        assert_rule(
            &RemoveDataProviderTestPrefix::new(),
            source,
            r#"<?php

final class SomeTest extends \PHPUnit\Framework\TestCase
{
    /**
     * @dataProvider testProvideData
     */
    public function test()
    {
    }

    public function testProvideData()
    {
        return ['123'];
    }

    public function provideData()
    {
        return ['123'];
    }
}"#,
        );
    }

    #[test]
    fn skips_a_class_that_is_not_final_without_a_registry() {
        let source = r#"<?php

class SomeTest extends \PHPUnit\Framework\TestCase
{
    /**
     * @dataProvider testProvideData
     */
    public function test()
    {
    }

    public function testProvideData()
    {
        return ['123'];
    }
}"#;
        assert_rule(
            &RemoveDataProviderTestPrefix::new(),
            source,
            r#"<?php

class SomeTest extends \PHPUnit\Framework\TestCase
{
    /**
     * @dataProvider testProvideData
     */
    public function test()
    {
    }

    public function testProvideData()
    {
        return ['123'];
    }
}"#,
        );
    }

    #[test]
    fn renames_in_a_class_no_scanned_class_extends() {
        let rule = RemoveDataProviderTestPrefix::with_registry(registry(&[NOT_FINAL]));
        assert_rule(
            &rule,
            NOT_FINAL,
            r#"<?php

class SomeTest extends \PHPUnit\Framework\TestCase
{
    /**
     * @dataProvider provideData
     */
    public function test()
    {
    }

    public function provideData()
    {
        return ['123'];
    }
}"#,
        );
    }

    #[test]
    fn skips_a_class_another_file_extends() {
        let child = "<?php\n\nclass ChildTest extends SomeTest {}";
        let rule = RemoveDataProviderTestPrefix::with_registry(registry(&[NOT_FINAL, child]));
        assert_rule(&rule, NOT_FINAL, NOT_FINAL);
    }

    #[test]
    fn skips_a_class_declared_twice() {
        let rule = RemoveDataProviderTestPrefix::with_registry(registry(&[NOT_FINAL, NOT_FINAL]));
        assert_rule(&rule, NOT_FINAL, NOT_FINAL);
    }

    #[test]
    fn skips_an_abstract_class_with_a_registry() {
        let source = NOT_FINAL.replace("class SomeTest", "abstract class SomeTest");
        let rule = RemoveDataProviderTestPrefix::with_registry(registry(&[&source]));
        assert_rule(&rule, &source, &source);
    }
}
