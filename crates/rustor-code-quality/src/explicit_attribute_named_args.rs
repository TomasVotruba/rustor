//! Names the positional arguments of an attribute after its constructor parameters:
//! `#[Middleware(Token::class, null)]` becomes `#[Middleware(middleware: Token::class, only: null)]`. The attribute
//! class must be declared in the scanned files. With a variadic constructor only the arguments before the variadic
//! are named, and none when one reaches it. A constructor or class tagged `@no-named-arguments`, e.g. a PHPUnit
//! attribute, is left as it is. So is an attribute with a single argument, clear enough without a name.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, Attribute, Identifier, IntoNode, Node, Vec as ArenaVec};
use php_parser::token::TokenId;
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::attributeconstructor;
use rustor_base::rule::internal::nodeutil::node_id;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token, set_leading_trivia, token_comments};
use rustor_base::rule::internal::tokens;

/// Names positional attribute arguments.
#[derive(Default)]
pub struct ExplicitAttributeNamedArgs {
    pub php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
    signatures: Option<Arc<Collector>>,
}

impl ExplicitAttributeNamedArgs {
    /// Also reads the project-wide signatures, which keep a variadic constructor the registry leaves out.
    pub fn with_signatures(
        php_version: Option<Version>,
        class_registry: Option<Arc<Registry>>,
        signatures: Option<Arc<Collector>>,
    ) -> Self {
        ExplicitAttributeNamedArgs {
            php_version,
            class_registry,
            signatures,
        }
    }

    /// The names of the constructor parameters before its variadic one, which positional arguments may be named
    /// after.
    fn parameters_before_variadic(&self, attribute: &Attribute<'_>) -> Option<Vec<String>> {
        let signatures = self.signatures.as_deref()?;
        let class_fqn = attribute.name.as_ref().and_then(resolved_name)?;
        let constructor =
            signatures.declared_method(class_fqn.strip_prefix('\\').unwrap_or(class_fqn), "__construct")?;
        if constructor.reads_arguments {
            return None;
        }
        let mut names = Vec::new();
        for parameter in &constructor.params {
            if parameter.variadic {
                return Some(names);
            }
            names.push(parameter.name.clone());
        }
        None
    }

    /// Whether the attribute constructor, or its class, is tagged `@no-named-arguments`.
    fn rejects_named_arguments(&self, attribute: &Attribute<'_>) -> bool {
        let Some(signatures) = self.signatures.as_deref() else {
            return false;
        };
        let Some(class_fqn) = attribute.name.as_ref().and_then(resolved_name) else {
            return false;
        };
        signatures
            .method(class_fqn.strip_prefix('\\').unwrap_or(class_fqn), "__construct")
            .is_some_and(|constructor| constructor.no_named_arguments)
    }

    /// The parameter names to name each attribute's arguments after, by attribute address.
    fn plan(&self, root: &Node<'_>) -> HashMap<usize, Vec<String>> {
        let mut resolver = None;
        let mut plans = HashMap::new();
        inspect(root, &mut |node| {
            let Node::Attribute(attribute) = node else {
                return true;
            };
            let arguments = attribute.args.as_deref().unwrap_or_default();
            if arguments.len() <= 1 || !has_positional_argument(arguments) || self.rejects_named_arguments(attribute) {
                return true;
            }
            let resolver = resolver
                .get_or_insert_with(|| attributeconstructor::Resolver::new(root, self.class_registry.as_deref()));
            if let Some(names) = resolver
                .parameter_names(attribute)
                .or_else(|| self.parameters_before_variadic(attribute))
            {
                plans.insert(node_id(node), names);
            }
            true
        });
        plans
    }
}

impl Rule for ExplicitAttributeNamedArgs {
    fn name(&self) -> &'static str {
        "explicit-attribute-named-args"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return false;
        }
        let plans = self.plan(root);
        if plans.is_empty() {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Some(names) = plans.get(&node_id(node)) else {
                return true;
            };
            if let Node::Attribute(attribute) = node
                && let Some(arguments) = attribute.args.as_mut()
            {
                changed |= name_arguments(context.arena, arguments, names);
            }
            true
        });
        changed
    }
}

fn has_positional_argument(arguments: &[Node<'_>]) -> bool {
    arguments
        .iter()
        .any(|argument| matches!(argument, Node::Argument(argument) if argument.name.is_none()))
}

/// Names every positional argument after the parameter at its position, leaving the attribute alone when one has no
/// such parameter or carries a comment the name would split off.
fn name_arguments<'a>(arena: &'a Arena, arguments: &mut ArenaVec<'a, Node<'a>>, parameter_names: &[String]) -> bool {
    for (index, each) in arguments.iter().enumerate() {
        let Node::Argument(argument) = each else {
            return false;
        };
        let Some(expr) = argument.expr.as_ref() else {
            return false;
        };
        if argument.variadic_tkn.is_some() {
            return false;
        }
        if argument.name.is_some() {
            continue;
        }
        let leading = leading_token(expr);
        if index >= parameter_names.len() || leading.is_none() || !token_comments(leading).is_empty() {
            return false;
        }
    }

    let mut changed = false;
    for (index, each) in arguments.iter_mut().enumerate() {
        let Node::Argument(argument) = each else {
            continue;
        };
        if argument.name.is_some() {
            continue;
        }
        let Some(expr) = argument.expr.as_mut() else {
            continue;
        };
        let trivia = leading_token(expr).and_then(|token| token.free_floating);
        let name = tokens::with_trivia(
            arena,
            tokens::token(arena, TokenId::T_STRING, &parameter_names[index]),
            trivia,
        );
        argument.name = Some(
            Identifier {
                identifier_tkn: Some(name),
                value: name.value,
                ..Default::default()
            }
            .node(arena),
        );
        argument.colon_tkn = Some(tokens::char_token(arena, b':'));
        set_leading_trivia(arena, expr, tokens::whitespace(arena, " "));
        changed = true;
    }
    changed
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use rustor_base::testing::{assert_rule, collector};

    fn check(source: &str, expected: &str) {
        let rule = ExplicitAttributeNamedArgs::with_signatures(None, None, Some(Arc::new(collector(&[source]))));
        assert_rule(&rule, source, expected);
    }

    #[test]
    fn names_every_positional_argument() {
        check(
            "<?php\nnamespace App;\n#[\\Attribute]\nclass Middleware {\n    public function __construct($middleware = null, $only = null, $except = null) {}\n}\n#[Middleware(Token::class, null, ['home'])]\nclass Controller {}",
            "<?php\nnamespace App;\n#[\\Attribute]\nclass Middleware {\n    public function __construct($middleware = null, $only = null, $except = null) {}\n}\n#[Middleware(middleware: Token::class, only: null, except: ['home'])]\nclass Controller {}",
        );
    }

    #[test]
    fn leaves_a_single_argument() {
        let source = "<?php\n#[\\Attribute]\nclass EventListener {\n    public function __construct($event, $method = null) {}\n}\n#[EventListener('Order.afterPlace')]\nclass Listener {}";
        check(source, source);
    }

    #[test]
    fn leaves_a_constructor_tagged_no_named_arguments() {
        let source = "<?php\n#[\\Attribute]\nclass Provider {\n    /** @no-named-arguments */\n    public function __construct($methodName, $other = null) {}\n}\n#[Provider('provideData', 'other')]\nclass Controller {}";
        check(source, source);
    }

    #[test]
    fn leaves_a_class_tagged_no_named_arguments() {
        let source = "<?php\n/**\n * @no-named-arguments\n */\n#[\\Attribute]\nclass Provider {\n    public function __construct($methodName, $other = null) {}\n}\n#[Provider('provideData', 'other')]\nclass Controller {}";
        check(source, source);
    }

    #[test]
    fn names_a_positional_argument_before_a_named_one() {
        check(
            "<?php\n#[\\Attribute]\nclass Middleware {\n    public function __construct($middleware = null, $only = null, $except = null) {}\n}\n#[Middleware(Token::class, except: ['home'])]\nclass Controller {}",
            "<?php\n#[\\Attribute]\nclass Middleware {\n    public function __construct($middleware = null, $only = null, $except = null) {}\n}\n#[Middleware(middleware: Token::class, except: ['home'])]\nclass Controller {}",
        );
    }

    #[test]
    fn keeps_multi_line_argument_layout() {
        check(
            "<?php\n#[\\Attribute]\nclass Middleware {\n    public function __construct($middleware = null, $only = null, $except = null) {}\n}\n#[Middleware(\n    Token::class,\n    ['export'],\n)]\nclass Controller {}",
            "<?php\n#[\\Attribute]\nclass Middleware {\n    public function __construct($middleware = null, $only = null, $except = null) {}\n}\n#[Middleware(\n    middleware: Token::class,\n    only: ['export'],\n)]\nclass Controller {}",
        );
    }

    #[test]
    fn keeps_an_attribute_of_an_unknown_class() {
        let source = "<?php\n#[Unknown('a', 'b')]\nclass Controller {}";
        check(source, source);
    }

    #[test]
    fn names_the_arguments_before_a_variadic() {
        check(
            "<?php\n#[\\Attribute]\nclass Groups {\n    public function __construct($middleware = null, $only = null, ...$groups) {}\n}\n#[Groups(Token::class, ['home'])]\nclass Controller {}",
            "<?php\n#[\\Attribute]\nclass Groups {\n    public function __construct($middleware = null, $only = null, ...$groups) {}\n}\n#[Groups(middleware: Token::class, only: ['home'])]\nclass Controller {}",
        );
    }

    #[test]
    fn keeps_an_attribute_with_an_argument_reaching_the_variadic() {
        let source = "<?php\n#[\\Attribute]\nclass Groups {\n    public function __construct($middleware = null, ...$groups) {}\n}\n#[Groups(Token::class, 'a', 'b')]\nclass Controller {}";
        check(source, source);
    }

    #[test]
    fn keeps_more_arguments_than_parameters() {
        let source = "<?php\n#[\\Attribute]\nclass Middleware {\n    public function __construct($middleware = null, $only = null, $except = null) {}\n}\n#[Middleware(1, 2, 3, 4)]\nclass Controller {}";
        check(source, source);
    }
}
