//! Turns a first-class callable, which PHP 8.1 added, into `\Closure::fromCallable()` - port of Rector's
//! DowngradeFirstClassCallableSyntaxRector.

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::is_first_class_callable;
use rustor_base::rule::internal::nodeutil::{name_text, text};
use rustor_base::rule::internal::nodewalk::replace;
use rustor_base::rule::internal::snippet::{parse_expression, print, replacement};

/// Downgrades `foo(...)` to `\Closure::fromCallable('foo')`.
#[derive(Default)]
pub struct DowngradeFirstClassCallableSyntax;

impl Rule for DowngradeFirstClassCallableSyntax {
    fn name(&self) -> &'static str {
        "downgrade-first-class-callable-syntax"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["..."]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        replace(root, &mut |node| {
            let callback = callback_of(node)?;
            let parsed = parse_expression(arena, &format!("\\Closure::fromCallable({callback})"))?;
            changed = true;
            Some(replacement(arena, parsed, node))
        });
        changed
    }
}

/// Spells the callable a first-class callable call stands for.
fn callback_of(node: &Node<'_>) -> Option<String> {
    match node {
        Node::ExprFunctionCall(call) => {
            if !is_first_class_callable(call.args.as_deref().unwrap_or_default()) {
                return None;
            }
            function_callback(call.function.as_ref()?)
        }
        Node::ExprMethodCall(call) => {
            if !is_first_class_callable(call.args.as_deref().unwrap_or_default()) {
                return None;
            }
            Some(format!(
                "[{}, {}]",
                print_optional(call.var.as_ref()),
                member_callback(call.method.as_ref())
            ))
        }
        Node::ExprStaticCall(call) => {
            if !is_first_class_callable(call.args.as_deref().unwrap_or_default()) {
                return None;
            }
            let mut class = print_optional(call.class.as_ref());
            if matches!(
                call.class,
                Some(Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_))
            ) {
                class.push_str("::class");
            }
            Some(format!("[{class}, {}]", member_callback(call.call.as_ref())))
        }
        _ => None,
    }
}

/// Spells a function name as a string, an unqualified one as written, as Rector does; any other callee expression
/// stays as it is.
fn function_callback(function: &Node<'_>) -> Option<String> {
    match function {
        Node::Name(name) => {
            if name.parts.as_ref().is_some_and(|parts| parts.len() == 1) {
                return Some(quote(&name_text(function)));
            }
            let resolved = resolved_name(function).unwrap_or_default();
            let resolved = resolved.strip_prefix('\\').unwrap_or(resolved);
            if resolved.is_empty() {
                return None;
            }
            Some(quote(resolved))
        }
        Node::NameFullyQualified(_) => Some(quote(&name_text(function))),
        Node::NameRelative(_) => None,
        _ => Some(print(function)),
    }
}

fn member_callback(member: Option<&Node<'_>>) -> String {
    if let Some(Node::Identifier(identifier)) = member {
        return quote(text(identifier.value));
    }
    print_optional(member)
}

fn print_optional(node: Option<&Node<'_>>) -> String {
    node.map(print).unwrap_or_default()
}

fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\\', "\\\\").replace('\'', "\\'"))
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeFirstClassCallableSyntax;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeFirstClassCallableSyntax, Version::new(8, 4), source, expected);
    }

    #[test]
    fn function_and_variable_callee() {
        check(
            "<?php

namespace App;

$cb = strlen(...);
$other = \\Foo\\bar(...);
$fn = 'strlen';
$variable = $fn(...);",
            "<?php

namespace App;

$cb = \\Closure::fromCallable('strlen');
$other = \\Closure::fromCallable('Foo\\\\bar');
$fn = 'strlen';
$variable = \\Closure::fromCallable($fn);",
        );
    }

    #[test]
    fn method_and_static_calls() {
        check(
            "<?php

class SomeClass
{
    public function run()
    {
        $this->getEnv ??= $this->getEnv(...);
        $dom = load($file, $this->validateSchema(...));
        return [self::dump(...), SomeClass::dump(...)];
    }
}",
            "<?php

class SomeClass
{
    public function run()
    {
        $this->getEnv ??= \\Closure::fromCallable([$this, 'getEnv']);
        $dom = load($file, \\Closure::fromCallable([$this, 'validateSchema']));
        return [\\Closure::fromCallable([self::class, 'dump']), \\Closure::fromCallable([SomeClass::class, 'dump'])];
    }
}",
        );
    }

    #[test]
    fn skip_regular_calls() {
        let source = "<?php

strlen('value');
$this->dump(...$args);";
        check(source, source);
    }
}
