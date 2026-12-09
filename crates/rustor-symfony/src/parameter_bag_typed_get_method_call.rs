//! Turns a boolean read of a ParameterBag into getBoolean() - port of Rector's ParameterBagTypedGetMethodCallRector.
//! `(bool) $request->query->get('debug', false)` and
//! `filter_var($request->query->get('debug', false), FILTER_VALIDATE_BOOLEAN)` become
//! `$request->query->getBoolean('debug')`.
//!
//! Unlike Rector, a filter_var() call passing options is left alone, since they change what the call returns.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{ExprMethodCall, Node};
use php_parser::token::TokenId;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::positional_arguments;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::funccall::{self, adopt_leading_trivia};
use rustor_base::rule::internal::nodeutil::identifier;
use rustor_base::rule::internal::nodewalk::replace;
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::paramremove::remove_items;
use rustor_base::rule::internal::symfony::{is_identifier, is_parameter_bag};

/// Rewrites the boolean reads.
#[derive(Default)]
pub struct ParameterBagTypedGetMethodCall {
    class_registry: Option<Arc<Registry>>,
}

impl ParameterBagTypedGetMethodCall {
    /// Proves the bag classes among every scanned file.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        ParameterBagTypedGetMethodCall {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for ParameterBagTypedGetMethodCall {
    fn name(&self) -> &'static str {
        "parameter-bag-typed-get-method-call"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut replaced = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Some(Node::ExprMethodCall(call)) = boolean_read(node) else {
                    return;
                };
                if is_boolean_get(call)
                    && call
                        .var
                        .as_ref()
                        .is_some_and(|receiver| is_parameter_bag(&resolver, receiver, scope))
                {
                    replaced.insert(node_address(node));
                }
            });
        }
        if replaced.is_empty() {
            return false;
        }
        replace(root, &mut |node| {
            if !replaced.contains(&node_address(node)) {
                return None;
            }
            let mut read = match node {
                Node::ExprCastBool(cast) => cast.expr.take(),
                Node::ExprFunctionCall(call) => {
                    match call.args.as_deref_mut().and_then(|arguments| arguments.first_mut()) {
                        Some(Node::Argument(argument)) => argument.expr.take(),
                        _ => None,
                    }
                }
                _ => None,
            }?;
            if let Node::ExprMethodCall(call) = &mut read {
                remove_items(
                    arena,
                    &mut call.args,
                    &mut call.separator_tkns,
                    &mut call.close_parenthesis_tkn,
                    &[1],
                );
                call.method = Some(identifier(arena, TokenId::T_STRING, "getBoolean"));
            }
            adopt_leading_trivia(arena, &mut read, node);
            Some(read)
        });
        true
    }
}

/// The value a `(bool)` cast or a boolean `filter_var()` call reads.
fn boolean_read<'t, 'a>(node: &'t Node<'a>) -> Option<&'t Node<'a>> {
    match node {
        Node::ExprCastBool(cast) => cast.expr.as_ref(),
        Node::ExprFunctionCall(_) => {
            let call = funccall::named(node, "filter_var", 2)?;
            let arguments = call.args.as_deref()?;
            let (Node::Argument(value), Node::Argument(flag)) = (&arguments[0], &arguments[1]) else {
                return None;
            };
            let flag = flag.expr.as_ref()?;
            if !funccall::is_constant(flag, "FILTER_VALIDATE_BOOLEAN")
                && !funccall::is_constant(flag, "FILTER_VALIDATE_BOOL")
            {
                return None;
            }
            value.expr.as_ref()
        }
        _ => None,
    }
}

/// Matches `->get($key, false)`.
fn is_boolean_get(call: &ExprMethodCall<'_>) -> bool {
    if !is_identifier(call.method.as_ref(), "get") {
        return false;
    }
    positional_arguments(call.args.as_deref().unwrap_or_default()).is_some_and(|arguments| {
        arguments.len() == 2
            && arguments[1]
                .expr
                .as_ref()
                .is_some_and(|expr| funccall::is_constant(expr, "false"))
    })
}

#[cfg(test)]
mod tests {
    use super::ParameterBagTypedGetMethodCall;
    use rustor_base::testing::assert_rule;

    #[test]
    fn filter_var() {
        assert_rule(
            &ParameterBagTypedGetMethodCall::default(),
            "<?php

namespace Rector\\Symfony\\Tests\\CodeQuality\\Rector\\MethodCall\\ParameterBagTypedGetMethodCallRector\\Fixture;

use Symfony\\Component\\HttpFoundation\\Request;

final class GetOnBoolean
{
    public function run(Request $request)
    {
        $debug = filter_var(
            $request->query->get('debug', false),
            FILTER_VALIDATE_BOOLEAN
        );
    }
}",
            "<?php

namespace Rector\\Symfony\\Tests\\CodeQuality\\Rector\\MethodCall\\ParameterBagTypedGetMethodCallRector\\Fixture;

use Symfony\\Component\\HttpFoundation\\Request;

final class GetOnBoolean
{
    public function run(Request $request)
    {
        $debug = $request->query->getBoolean('debug');
    }
}",
        );
    }

    #[test]
    fn get_on_boolean() {
        assert_rule(
            &ParameterBagTypedGetMethodCall::default(),
            "<?php

namespace Rector\\Symfony\\Tests\\CodeQuality\\Rector\\MethodCall\\ParameterBagTypedGetMethodCallRector\\Fixture;

use Symfony\\Component\\HttpFoundation\\Request;

final class GetOnBoolean
{
    public function run(Request $request)
    {
        $debug = (bool) $request->query->get('debug', false);
    }
}",
            "<?php

namespace Rector\\Symfony\\Tests\\CodeQuality\\Rector\\MethodCall\\ParameterBagTypedGetMethodCallRector\\Fixture;

use Symfony\\Component\\HttpFoundation\\Request;

final class GetOnBoolean
{
    public function run(Request $request)
    {
        $debug = $request->query->getBoolean('debug');
    }
}",
        );
    }

    #[test]
    fn skip_first_class_callable() {
        let source = "<?php

namespace Rector\\Symfony\\Tests\\CodeQuality\\Rector\\MethodCall\\ParameterBagTypedGetMethodCallRector\\Fixture;

use Symfony\\Component\\HttpFoundation\\Request;

final class SkipFirstClassCallable
{
    public function run(Request $request)
    {
        $debug = (bool) $request->query->get(...);
    }
}";
        assert_rule(&ParameterBagTypedGetMethodCall::default(), source, source);
    }

    #[test]
    fn skip_no_inner_type() {
        let source = "<?php

namespace Rector\\Symfony\\Tests\\CodeQuality\\Rector\\MethodCall\\ParameterBagTypedGetMethodCallRector\\Fixture;

use Symfony\\Component\\HttpFoundation\\Request;

final class SkipNoInnerType
{
    public function run(Request $request)
    {
        $debug = filter_var(
            $request->query->get('debug', true),
            FILTER_VALIDATE_BOOLEAN
        );
    }
}";
        assert_rule(&ParameterBagTypedGetMethodCall::default(), source, source);
    }

    #[test]
    fn skip_non_casted() {
        let source = "<?php

namespace Rector\\Symfony\\Tests\\CodeQuality\\Rector\\MethodCall\\ParameterBagTypedGetMethodCallRector\\Fixture;

use Symfony\\Component\\HttpFoundation\\Request;

final class SkipNonCasted
{
    public function run(Request $request)
    {
        $debug = $request->query->get('debug', false);
    }
}";
        assert_rule(&ParameterBagTypedGetMethodCall::default(), source, source);
    }

    #[test]
    fn skip_sole_expr_filter_var() {
        let source = "<?php

namespace Rector\\Symfony\\Tests\\CodeQuality\\Rector\\MethodCall\\ParameterBagTypedGetMethodCallRector\\Fixture;

use Symfony\\Component\\HttpFoundation\\Request;

final class SkipSoleExprFilterVar
{
    public function run(Request $request)
    {
        $debug = filter_var(
            $request->query->get('debug', false),
        );
    }
}";
        assert_rule(&ParameterBagTypedGetMethodCall::default(), source, source);
    }

    #[test]
    fn skip_filter_options() {
        let source = "<?php

use Symfony\\Component\\HttpFoundation\\Request;

final class SkipFilterOptions
{
    public function run(Request $request)
    {
        $debug = filter_var($request->query->get('debug', false), FILTER_VALIDATE_BOOLEAN, FILTER_NULL_ON_FAILURE);
        $headers = (bool) $request->headers->get('debug', false);
    }
}";
        assert_rule(&ParameterBagTypedGetMethodCall::default(), source, source);
    }
}
