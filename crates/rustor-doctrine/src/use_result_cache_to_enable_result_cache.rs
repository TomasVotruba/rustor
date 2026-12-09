//! Replaces `useResultCache(true)` and `useResultCache(false)` on a proven AbstractQuery with
//! `enableResultCache()` and `disableResultCache()`, a port of Rector's UseResultCacheToEnableResultCacheRector.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{
    ABSTRACT_QUERY_CLASS, arguments, is_instance, is_method, node_address, rename_method,
};
use rustor_base::rule::internal::funccall::is_constant;
use rustor_base::rule::internal::nodeutil::move_leading_trivia;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{self, Resolver};

/// Replaces useResultCache() on a proven AbstractQuery.
#[derive(Default)]
pub struct UseResultCacheToEnableResultCache {
    registry: Option<Arc<Registry>>,
}

impl UseResultCacheToEnableResultCache {
    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(registry: Arc<Registry>) -> Self {
        UseResultCacheToEnableResultCache {
            registry: Some(registry),
        }
    }
}

impl Rule for UseResultCacheToEnableResultCache {
    fn name(&self) -> &'static str {
        "doctrine-use-result-cache-to-enable-result-cache"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        // call address -> whether the cache is enabled
        let mut changed: HashMap<usize, bool> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                if !is_method(call, &["useResultCache"]) {
                    return;
                }
                let Some(arguments) = arguments(call.args.as_deref()) else {
                    return;
                };
                let Some(first) = arguments.first().and_then(|argument| argument.expr.as_ref()) else {
                    return;
                };
                let enable = is_constant(first, "true");
                if (enable || is_constant(first, "false"))
                    && call
                        .var
                        .as_ref()
                        .is_some_and(|expr| is_instance(&resolver, expr, scope, ABSTRACT_QUERY_CLASS))
                {
                    changed.insert(node_address(node), enable);
                }
            });
        }
        if changed.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            let address = node_address(node);
            let Node::ExprMethodCall(call) = node else {
                return true;
            };
            let Some(&enable) = changed.get(&address) else {
                return true;
            };
            let argument_count = call.args.as_ref().map_or(0, |arguments| arguments.len());
            if !enable || argument_count == 1 {
                rename_method(
                    arena,
                    call,
                    if enable {
                        "enableResultCache"
                    } else {
                        "disableResultCache"
                    },
                );
                call.args = None;
                call.separator_tkns = None;
                return true;
            }
            rename_method(arena, call, "enableResultCache");
            if let Some(arguments) = call.args.as_mut() {
                let first = arguments.remove(0);
                if let Some(next) = arguments.first_mut() {
                    move_leading_trivia(arena, &first, next);
                }
            }
            if let Some(separators) = call.separator_tkns.as_mut()
                && !separators.is_empty()
            {
                separators.remove(0);
            }
            true
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::UseResultCacheToEnableResultCache;
    use rustor_base::classresolver::Registry;
    use rustor_base::testing::{assert_rule, with_root};

    fn assert_applies(source: &str, expected: &str) {
        let mut registry = Registry::new();
        with_root(source, |_, root| registry.collect(root));
        assert_rule(
            &UseResultCacheToEnableResultCache::with_registry(Arc::new(registry)),
            source,
            expected,
        );
    }

    #[test]
    fn replaces_a_literal_flag_with_enable_or_disable() {
        assert_applies(
            r#"<?php
use Doctrine\ORM\Query;
final class Cached
{
    public function run(Query $query)
    {
        $query->useResultCache(true);
        $query->useResultCache(true, 3600, 'some_id');
        $query->useResultCache(false);

        return $query->useResultCache(true, 60)->getResult();
    }
}"#,
            r#"<?php
use Doctrine\ORM\Query;
final class Cached
{
    public function run(Query $query)
    {
        $query->enableResultCache();
        $query->enableResultCache(3600, 'some_id');
        $query->disableResultCache();

        return $query->enableResultCache(60)->getResult();
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_computed_flag_and_an_unknown_receiver() {
        let source = r#"<?php
use Doctrine\ORM\Query;
final class Skip
{
    public function run(Query $query, bool $useCache, $other)
    {
        $query->useResultCache($useCache, 3600);
        $other->useResultCache(true);
    }
}"#;
        assert_applies(source, source);
    }
}
