//! Moves ImportMapConfigReader::splitPackageNameAndFilePath(), deprecated in Symfony 7.1, to ImportMapEntry.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::fully_qualified_name;
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token};
use rustor_base::rule::internal::symfony::{is_class_name, is_identifier};

const CONFIG_READER_CLASS: &str = "Symfony\\Component\\AssetMapper\\ImportMap\\ImportMapConfigReader";
const ENTRY_CLASS: &str = "Symfony\\Component\\AssetMapper\\ImportMap\\ImportMapEntry";

/// Turns `ImportMapConfigReader::splitPackageNameAndFilePath($name)` into
/// `\...\ImportMapEntry::splitPackageNameAndFilePath($name)`.
pub struct ImportMapConfigReaderSplitToImportMapEntry;

impl Rule for ImportMapConfigReaderSplitToImportMapEntry {
    fn name(&self) -> &'static str {
        "import-map-config-reader-split-to-import-map-entry"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::ExprStaticCall(call) = node else {
                return true;
            };
            let Some(class) = call.class.as_ref() else {
                return true;
            };
            if !is_class_name(class, CONFIG_READER_CLASS)
                || !is_identifier(call.call.as_ref(), "splitPackageNameAndFilePath")
            {
                return true;
            }
            let trivia = leading_token(class).and_then(|token| token.free_floating);
            call.class = Some(fully_qualified_name(arena, ENTRY_CLASS, trivia));
            changed = true;
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::ImportMapConfigReaderSplitToImportMapEntry;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&ImportMapConfigReaderSplitToImportMapEntry, source, expected);
    }

    #[test]
    fn moves_the_call_to_import_map_entry() {
        check(
            r#"<?php
use Symfony\Component\AssetMapper\ImportMap\ImportMapConfigReader;
[$packageName, $filePath] = ImportMapConfigReader::splitPackageNameAndFilePath('foo/bar.js');"#,
            r#"<?php
use Symfony\Component\AssetMapper\ImportMap\ImportMapConfigReader;
[$packageName, $filePath] = \Symfony\Component\AssetMapper\ImportMap\ImportMapEntry::splitPackageNameAndFilePath('foo/bar.js');"#,
        );
    }

    #[test]
    fn leaves_another_class_untouched() {
        check(
            r#"<?php
final class SkipOtherStaticCall
{
    public function run(string $packageName): array
    {
        return self::splitPackageNameAndFilePath($packageName);
    }
}"#,
            r#"<?php
final class SkipOtherStaticCall
{
    public function run(string $packageName): array
    {
        return self::splitPackageNameAndFilePath($packageName);
    }
}"#,
        );
    }

    #[test]
    fn leaves_another_method_untouched() {
        check(
            r#"<?php
use Symfony\Component\AssetMapper\ImportMap\ImportMapConfigReader;
ImportMapConfigReader::other('foo/bar.js');"#,
            r#"<?php
use Symfony\Component\AssetMapper\ImportMap\ImportMapConfigReader;
ImportMapConfigReader::other('foo/bar.js');"#,
        );
    }
}
