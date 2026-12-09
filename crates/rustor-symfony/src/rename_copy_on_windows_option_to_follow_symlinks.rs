//! Renames the `copy_on_windows` option of Filesystem::mirror() to `follow_symlinks`, as Symfony 8.1 does.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{ExprArray, Node};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::phpstring;
use rustor_base::rule::internal::symfony::rename_key;

const FILESYSTEM_CLASS: &str = "Symfony\\Component\\Filesystem\\Filesystem";

/// Renames the `'copy_on_windows'` key of the literal options array passed to `$filesystem->mirror()`, as the
/// fourth or the named `options` argument.
#[derive(Default)]
pub struct RenameCopyOnWindowsOptionToFollowSymlinks {
    class_registry: Option<Arc<Registry>>,
}

impl RenameCopyOnWindowsOptionToFollowSymlinks {
    /// Also matches Filesystem subclasses declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        RenameCopyOnWindowsOptionToFollowSymlinks {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for RenameCopyOnWindowsOptionToFollowSymlinks {
    fn name(&self) -> &'static str {
        "rename-copy-on-windows-option-to-follow-symlinks"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut calls: HashSet<usize> = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                if !identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("mirror")) {
                    return;
                }
                let is_filesystem = call.var.as_ref().is_some_and(|var| {
                    resolver
                        .object_types(var, scope)
                        .is_some_and(|types| resolver.all_subtypes(&types, FILESYSTEM_CLASS))
                });
                if is_filesystem {
                    calls.insert(node_address(node));
                }
            });
        }
        if calls.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if !calls.contains(&node_address(node)) {
                return true;
            }
            let Node::ExprMethodCall(call) = node else {
                return true;
            };
            let Some(options) = call.args.as_mut().and_then(|arguments| options_array(arguments)) else {
                return true;
            };
            for item in options.items.iter_mut().flat_map(|items| items.iter_mut()) {
                let Node::ExprArrayItem(item) = item else {
                    continue;
                };
                let Some(Node::ScalarString(key)) = item.key.as_ref() else {
                    continue;
                };
                let is_copy_on_windows = key
                    .value
                    .and_then(phpstring::decode)
                    .is_some_and(|(value, _)| value == b"copy_on_windows");
                if is_copy_on_windows {
                    changed = true;
                    rename_key(arena, item, "follow_symlinks");
                }
            }
            true
        });
        changed
    }
}

/// The literal array passed as the options argument, also through an inline assignment.
fn options_array<'t, 'a>(arguments: &'t mut [Node<'a>]) -> Option<&'t mut ExprArray<'a>> {
    for (index, argument) in arguments.iter_mut().enumerate() {
        let Node::Argument(argument) = argument else {
            continue;
        };
        let named_options = identifier_name(argument.name.as_ref()) == Some("options");
        if named_options || (argument.name.is_none() && index == 3) {
            let mut value = argument.expr.as_mut()?;
            if let Node::ExprAssign(assign) = value {
                value = assign.expr.as_mut()?;
            }
            return match value {
                Node::ExprArray(array) => Some(array),
                _ => None,
            };
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::RenameCopyOnWindowsOptionToFollowSymlinks;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RenameCopyOnWindowsOptionToFollowSymlinks::default(), source, expected);
    }

    #[test]
    fn renames_the_fourth_options_argument_key() {
        check(
            r#"<?php
use Symfony\Component\Filesystem\Filesystem;
final class Foo
{
    public function __construct(private Filesystem $filesystem) {}
    public function bar($originDir, $targetDir): void
    {
        $this->filesystem->mirror($originDir, $targetDir, null, $options = ['copy_on_windows' => true]);
    }
}"#,
            r#"<?php
use Symfony\Component\Filesystem\Filesystem;
final class Foo
{
    public function __construct(private Filesystem $filesystem) {}
    public function bar($originDir, $targetDir): void
    {
        $this->filesystem->mirror($originDir, $targetDir, null, $options = ['follow_symlinks' => true]);
    }
}"#,
        );
    }

    #[test]
    fn renames_the_named_options_argument_key() {
        check(
            r#"<?php
use Symfony\Component\Filesystem\Filesystem;
function bar(Filesystem $filesystem, $originDir, $targetDir): void
{
    $filesystem->mirror(targetDir: $originDir, originDir: $targetDir, options: ["copy_on_windows" => true, 'override' => true]);
}"#,
            r#"<?php
use Symfony\Component\Filesystem\Filesystem;
function bar(Filesystem $filesystem, $originDir, $targetDir): void
{
    $filesystem->mirror(targetDir: $originDir, originDir: $targetDir, options: ['follow_symlinks' => true, 'override' => true]);
}"#,
        );
    }

    #[test]
    fn leaves_an_array_in_another_position_untouched() {
        check(
            r#"<?php
use Symfony\Component\Filesystem\Filesystem;
function bar(Filesystem $filesystem, $originDir, $targetDir): void
{
    $filesystem->mirror($targetDir, $originDir, ['copy_on_windows' => true]);
}"#,
            r#"<?php
use Symfony\Component\Filesystem\Filesystem;
function bar(Filesystem $filesystem, $originDir, $targetDir): void
{
    $filesystem->mirror($targetDir, $originDir, ['copy_on_windows' => true]);
}"#,
        );
    }

    #[test]
    fn leaves_mirror_of_an_unknown_object_untouched() {
        check(
            r#"<?php
function bar($filesystem, $originDir, $targetDir): void
{
    $filesystem->mirror($originDir, $targetDir, null, ['copy_on_windows' => true]);
}"#,
            r#"<?php
function bar($filesystem, $originDir, $targetDir): void
{
    $filesystem->mirror($originDir, $targetDir, null, ['copy_on_windows' => true]);
}"#,
        );
    }
}
