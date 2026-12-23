//! Collapses a ternary that guards a member access with a `null` check into the nullsafe operator `?->` PHP
//! 8.0 added, with a `??` for a fallback other than null.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{
    Arena, ExprBinaryCoalesce, ExprNullsafeMethodCall, ExprNullsafePropertyFetch, ExprTernary, IntoNode, Node,
};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{
    comment_text, inspect, leading_token, replace, set_leading_trivia, token_comments, token_text,
};
use rustor_base::rule::internal::scope::{self, Scope};
use rustor_base::rule::internal::types::Types;
use rustor_base::rule::internal::{funccall, precedence, tokens};

/// Replaces `$a !== null ? $a->b() : null` with `$a?->b()`, and a ternary with another fallback with
/// `$a?->b() ?? $fallback` - a plain `$a->b ?? $fallback` for a property-only chain - when the access is
/// declared never to return null, as Rector does: `??` also kicks in on a null the access itself returns.
#[derive(Default)]
pub struct TernaryToNullsafe {
    php_version: Option<Version>,
    collector: Option<Arc<Collector>>,
}

impl TernaryToNullsafe {
    pub fn new(php_version: Option<Version>) -> Self {
        TernaryToNullsafe {
            php_version,
            collector: None,
        }
    }

    /// Also reads the return and property types other files declare.
    pub fn with_collector(php_version: Option<Version>, collector: Arc<Collector>) -> Self {
        TernaryToNullsafe {
            php_version,
            collector: Some(collector),
        }
    }
}

impl Rule for TernaryToNullsafe {
    fn name(&self) -> &'static str {
        "ternary-to-nullsafe"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["null"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return false;
        }

        let mut convertible: HashSet<usize> = HashSet::new();
        {
            let tree = &*root;
            let referenced = reference_context_ternaries(tree);
            let resolver = context.file_object_types(tree);
            let types = AccessTypes {
                resolver: &resolver,
                collector: self.collector.as_deref(),
            };
            scope::walk(tree, &mut |node, scope| {
                if let Node::ExprTernary(ternary) = node
                    && !referenced.contains(&address(ternary))
                    && can_convert(node, ternary, &|access| types.never_null(access, scope))
                {
                    convertible.insert(address(ternary));
                }
            });
        }
        if convertible.is_empty() {
            return false;
        }

        let arena = context.arena;
        replace(root, &mut |node| {
            let trivia = leading_token(node).and_then(|leading| leading.free_floating);
            match node {
                Node::ExprTernary(ternary) if convertible.contains(&address(ternary)) => {
                    as_nullsafe(arena, ternary, trivia)
                }
                _ => None,
            }
        });
        true
    }
}

fn address(ternary: &ExprTernary<'_>) -> usize {
    std::ptr::from_ref(ternary) as usize
}

/// Collects the ternaries a nullsafe chain could not replace: a function argument, which may be passed by
/// reference, and anything inside a by-reference function, whose return or yield takes a reference. Both
/// reject a nullsafe chain at compile time.
fn reference_context_ternaries(root: &Node<'_>) -> HashSet<usize> {
    let mut referenced = HashSet::new();
    inspect(root, &mut |node| {
        let ampersand = match node {
            Node::Argument(argument) => {
                let mut expr = argument.expr.as_ref();
                while let Some(Node::ExprBrackets(brackets)) = expr {
                    expr = brackets.expr.as_ref();
                }
                if let Some(Node::ExprTernary(ternary)) = expr {
                    referenced.insert(address(ternary));
                }
                return true;
            }
            Node::StmtFunction(function) => function.ampersand_tkn,
            Node::StmtClassMethod(function) => function.ampersand_tkn,
            Node::ExprClosure(function) => function.ampersand_tkn,
            Node::ExprArrowFunction(function) => function.ampersand_tkn,
            _ => None,
        };
        if ampersand.is_some() {
            inspect(node, &mut |inner| {
                if let Node::ExprTernary(ternary) = inner {
                    referenced.insert(address(ternary));
                }
                true
            });
        }
        true
    });
    referenced
}

/// The access and the fallback of a ternary guarding the access with a null check, and the checked
/// expression.
fn split<'t, 'a>(ternary: &'t ExprTernary<'a>) -> Option<(&'t Node<'a>, &'t Node<'a>, &'t Node<'a>)> {
    // the short ternary `$a ?: $b` has no branch to make nullsafe
    let if_true = ternary.if_true.as_ref()?;
    let if_false = ternary.if_false.as_ref()?;
    let (checked, is_not_identical) = null_compared_expr(ternary.cond.as_ref()?)?;
    if !is_repeatable(checked) {
        return None;
    }
    Some(if is_not_identical {
        (checked, if_true, if_false)
    } else {
        (checked, if_false, if_true)
    })
}

fn can_convert(node: &Node<'_>, ternary: &ExprTernary<'_>, never_null: &dyn Fn(&Node<'_>) -> bool) -> bool {
    let Some((checked, access, fallback)) = split(ternary) else {
        return false;
    };
    if !funccall::is_constant(fallback, "null") && !never_null(access) {
        return false;
    }
    // the check, the operators and the fallback all go away, so a comment on any of them would be lost
    let Some(leading) = leading_token(node) else {
        return false;
    };
    if comment_text(node) != token_comments(Some(leading)) {
        return false;
    }
    reads_from(access, &token_text(checked))
}

fn as_nullsafe<'a>(
    arena: &'a Arena,
    ternary: &mut ExprTernary<'a>,
    leading_trivia: Option<&'a [Token<'a>]>,
) -> Option<Node<'a>> {
    let (checked, is_not_identical) = null_compared_expr(ternary.cond.as_ref()?)?;
    let checked_text = token_text(checked);
    let (access, fallback) = if is_not_identical {
        (ternary.if_true.take()?, ternary.if_false.take()?)
    } else {
        (ternary.if_false.take()?, ternary.if_true.take()?)
    };
    let null_fallback = funccall::is_constant(&fallback, "null");

    // reading a property on null is already suppressed by `??`, so a chain of property fetches keeps its
    // plain `->`
    let mut result = if null_fallback || !is_property_chain(&access, &checked_text) {
        nullsafe_chain(arena, access, &checked_text)
    } else {
        access
    };
    set_leading_trivia(arena, &mut result, leading_trivia);
    if null_fallback {
        return Some(result);
    }

    let mut fallback = if precedence::level(&fallback) < precedence::COALESCE {
        precedence::wrap(arena, fallback)
    } else {
        fallback
    };
    set_leading_trivia(arena, &mut fallback, tokens::whitespace(arena, " "));
    let operator = tokens::with_trivia(
        arena,
        tokens::token(arena, TokenId::T_COALESCE, "??"),
        tokens::whitespace(arena, " "),
    );
    Some(
        ExprBinaryCoalesce {
            left: Some(result),
            op_tkn: Some(operator),
            right: Some(fallback),
            ..Default::default()
        }
        .node(arena),
    )
}

fn var_text(var: Option<&Node<'_>>) -> String {
    var.map(token_text).unwrap_or_default()
}

/// Whether an argument is a `?` or `...` placeholder.
fn has_placeholder(arguments: &[Node<'_>]) -> bool {
    arguments
        .iter()
        .any(|argument| matches!(argument, Node::Argument(argument) if argument.expr.is_none()))
}

/// Whether a link of a method call or property fetch chain reads from the checked expression.
fn reads_from(expr: &Node<'_>, checked_text: &str) -> bool {
    let var = match expr {
        // `?->` takes no partial application or first-class callable
        Node::ExprMethodCall(access) if !has_placeholder(access.args.as_deref().unwrap_or_default()) => {
            access.var.as_ref()
        }
        Node::ExprPropertyFetch(access) => access.var.as_ref(),
        _ => return false,
    };
    var_text(var) == checked_text || var.is_some_and(|var| reads_from(var, checked_text))
}

/// Whether an expression is a chain of plain property fetches rooted in the checked expression, with no
/// method call in between.
fn is_property_chain(expr: &Node<'_>, checked_text: &str) -> bool {
    if token_text(expr) == checked_text {
        return true;
    }
    match expr {
        Node::ExprPropertyFetch(fetch) => fetch
            .var
            .as_ref()
            .is_some_and(|var| is_property_chain(var, checked_text)),
        _ => false,
    }
}

/// The expression compared against `null` with `===` or `!==`, in either operand order, and whether the
/// comparison is `!==`.
fn null_compared_expr<'t, 'a>(cond: &'t Node<'a>) -> Option<(&'t Node<'a>, bool)> {
    let (left, right, is_not_identical) = match cond {
        Node::ExprBinaryNotIdentical(comparison) => (comparison.left.as_ref()?, comparison.right.as_ref()?, true),
        Node::ExprBinaryIdentical(comparison) => (comparison.left.as_ref()?, comparison.right.as_ref()?, false),
        _ => return None,
    };
    if funccall::is_constant(left, "null") {
        return Some((right, is_not_identical));
    }
    if funccall::is_constant(right, "null") {
        return Some((left, is_not_identical));
    }
    None
}

/// Whether the checked expression reads a value without side effects - a plain variable, a named property
/// fetch chain on one, or a static property - so reading it once instead of twice changes nothing.
fn is_repeatable(expr: &Node<'_>) -> bool {
    match expr {
        Node::ExprVariable(variable) => matches!(variable.name, Some(Node::Identifier(_))),
        Node::ExprPropertyFetch(fetch) => {
            matches!(fetch.prop, Some(Node::Identifier(_))) && fetch.var.as_ref().is_some_and(is_repeatable)
        }
        Node::ExprStaticPropertyFetch(fetch) => {
            matches!(fetch.class, Some(Node::Name(_)))
                && matches!(&fetch.prop, Some(Node::ExprVariable(variable))
                    if matches!(variable.name, Some(Node::Identifier(_))))
        }
        _ => false,
    }
}

/// Turns the link of a method call or property fetch chain whose object is the checked expression into its
/// nullsafe form; the links after it short-circuit along with it.
fn nullsafe_chain<'a>(arena: &'a Arena, mut expr: Node<'a>, checked_text: &str) -> Node<'a> {
    match &mut expr {
        Node::ExprMethodCall(access) => {
            if var_text(access.var.as_ref()) == checked_text {
                return ExprNullsafeMethodCall {
                    var: access.var.take(),
                    object_operator_tkn: Some(nullsafe_operator(arena, access.object_operator_tkn)),
                    open_curly_bracket_tkn: access.open_curly_bracket_tkn,
                    method: access.method.take(),
                    close_curly_bracket_tkn: access.close_curly_bracket_tkn,
                    open_parenthesis_tkn: access.open_parenthesis_tkn,
                    args: access.args.take(),
                    separator_tkns: access.separator_tkns.take(),
                    close_parenthesis_tkn: access.close_parenthesis_tkn,
                    ..Default::default()
                }
                .node(arena);
            }
            if let Some(var) = access.var.take() {
                access.var = Some(nullsafe_chain(arena, var, checked_text));
            }
            expr
        }
        Node::ExprPropertyFetch(access) => {
            if var_text(access.var.as_ref()) == checked_text {
                return ExprNullsafePropertyFetch {
                    var: access.var.take(),
                    object_operator_tkn: Some(nullsafe_operator(arena, access.object_operator_tkn)),
                    open_curly_bracket_tkn: access.open_curly_bracket_tkn,
                    prop: access.prop.take(),
                    close_curly_bracket_tkn: access.close_curly_bracket_tkn,
                    ..Default::default()
                }
                .node(arena);
            }
            if let Some(var) = access.var.take() {
                access.var = Some(nullsafe_chain(arena, var, checked_text));
            }
            expr
        }
        _ => expr,
    }
}

fn nullsafe_operator<'a>(arena: &'a Arena, operator: Option<&'a Token<'a>>) -> &'a Token<'a> {
    let nullsafe = tokens::token(arena, TokenId::T_NULLSAFE_OBJECT_OPERATOR, "?->");
    match operator {
        Some(operator) => tokens::with_trivia(arena, nullsafe, operator.free_floating),
        None => nullsafe,
    }
}

/// The return types of PHP's own methods the rule reads, keyed by lowercased class and method.
fn builtin_return_type(key: &str) -> Option<&'static str> {
    match key {
        "datetimeinterface::format" | "datetime::format" | "datetimeimmutable::format" => Some("string"),
        _ => None,
    }
}

/// Resolves the declared type of a method call or property fetch.
struct AccessTypes<'p, 'r> {
    resolver: &'p Types<'r>,
    collector: Option<&'p Collector>,
}

impl<'t, 'a> AccessTypes<'_, '_> {
    /// Whether a method call or property fetch is declared with a native type that excludes null: no type,
    /// `mixed`, `void` and nullable types fail.
    fn never_null(&self, access: &Node<'_>, scope: &Scope<'t, 'a>) -> bool {
        self.declared_type(access, scope)
            .is_some_and(|declared| excludes_null(&declared))
    }

    /// The lowercased native type an access declares.
    fn declared_type(&self, access: &Node<'_>, scope: &Scope<'t, 'a>) -> Option<String> {
        let (object, member, is_method) = match access {
            Node::ExprMethodCall(typed) => (typed.var.as_ref()?, typed.method.as_ref(), true),
            Node::ExprPropertyFetch(typed) => (typed.var.as_ref()?, typed.prop.as_ref(), false),
            _ => return None,
        };
        let name = identifier_name(member)?;
        let class_name = self.class_name(object, scope)?;

        if is_method {
            if let Some(declared) = builtin_return_type(&format!("{class_name}::{name}").to_lowercase()) {
                return Some(declared.to_string());
            }
            let method = self.collector?.method(&class_name, name)?;
            return Some(method.return_type.text.to_lowercase());
        }
        let declared = self.collector?.property_type(&class_name, name, false)?;
        Some(declared.text.to_lowercase())
    }

    /// The single class an object expression is an instance of, null aside: a variable or `$this` property
    /// through [`Types`], or a link whose declared type is one class.
    fn class_name(&self, object: &Node<'_>, scope: &Scope<'t, 'a>) -> Option<String> {
        if let Some((name, _)) = self.resolver.nullable_object_type(object, scope) {
            return Some(name.strip_prefix('\\').unwrap_or(&name).to_string());
        }
        let declared = self.declared_type(object, scope)?;
        let declared = declared.strip_prefix('?').unwrap_or(&declared);
        if declared.is_empty() || declared.contains(['|', '&']) || is_scalar_type(declared) {
            return None;
        }
        Some(declared.strip_prefix('\\').unwrap_or(declared).to_string())
    }
}

/// Whether a declared type cannot hold null: a `void` call yields null, so `??` would run the fallback too.
fn excludes_null(declared: &str) -> bool {
    if declared.is_empty() || matches!(declared, "mixed" | "null" | "void") || declared.starts_with('?') {
        return false;
    }
    !declared.split(['|', '(', ')']).any(|part| part == "null")
}

fn is_scalar_type(declared: &str) -> bool {
    matches!(
        declared,
        "string"
            | "int"
            | "float"
            | "bool"
            | "true"
            | "false"
            | "array"
            | "iterable"
            | "callable"
            | "object"
            | "mixed"
            | "void"
            | "never"
            | "self"
            | "static"
            | "parent"
            | "null"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{apply_and_print, assert_rule, with_root};

    const CLASSES: &str = "final class Item { public string $name = ''; public $untyped; public function getName(): string { return ''; } public function findName(): ?string { return null; } }";

    fn check(source: &str, expected: &str) {
        assert_rule(&TernaryToNullsafe::default(), source, expected);
    }

    fn with_classes(rest: &str) -> String {
        format!("<?php {CLASSES}{rest}")
    }

    fn check_with_collector(source: &str, expected: &str) {
        let mut collector = Collector::new();
        with_root(source, |_, root| collector.collect(root));
        let rule = TernaryToNullsafe::with_collector(Some(Version::new(8, 0)), Arc::new(collector));
        assert_eq!(apply_and_print(&rule, source), expected);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php $name = $object !== null ? $object->name : null;";
        assert_rule(&TernaryToNullsafe::new(Some(Version::new(7, 4))), source, source);
    }

    #[test]
    fn collapses_a_not_identical_method_call() {
        check(
            r"<?php $name = null !== $object ? $object->getName() : null;",
            r"<?php $name = $object?->getName();",
        );
    }

    #[test]
    fn collapses_a_not_identical_property_fetch() {
        check(
            r"<?php $name = $object !== null ? $object->name : null;",
            r"<?php $name = $object?->name;",
        );
    }

    #[test]
    fn collapses_an_identical_check_with_the_branches_swapped() {
        check(
            r"<?php $name = null === $object ? null : $object->getName();",
            r"<?php $name = $object?->getName();",
        );
    }

    #[test]
    fn makes_only_the_link_on_the_checked_expression_nullsafe() {
        check(
            r"<?php return $object !== null ? $object->getUser()->name : null;",
            r"<?php return $object?->getUser()->name;",
        );
    }

    #[test]
    fn checks_a_property_fetch() {
        check(
            r"<?php return $this->user !== null ? $this->user->getName() : null;",
            r"<?php return $this->user?->getName();",
        );
    }

    #[test]
    fn leaves_a_non_null_fallback_untouched() {
        check(
            r"<?php return null !== $object ? $object->format('Y') : '';",
            r"<?php return null !== $object ? $object->format('Y') : '';",
        );
    }

    #[test]
    fn leaves_a_truthiness_check_untouched() {
        check(
            r"<?php return $object ? $object->getName() : null;",
            r"<?php return $object ? $object->getName() : null;",
        );
    }

    #[test]
    fn leaves_a_loose_null_comparison_untouched() {
        check(
            r"<?php return $object != null ? $object->getName() : null;",
            r"<?php return $object != null ? $object->getName() : null;",
        );
    }

    #[test]
    fn leaves_a_checked_call_untouched() {
        check(
            r"<?php return null !== $this->resolve() ? $this->resolve()->getName() : null;",
            r"<?php return null !== $this->resolve() ? $this->resolve()->getName() : null;",
        );
    }

    #[test]
    fn leaves_a_wrapped_access_untouched() {
        check(
            r"<?php return null !== $object ? strtoupper($object->getName()) : null;",
            r"<?php return null !== $object ? strtoupper($object->getName()) : null;",
        );
    }

    #[test]
    fn leaves_an_access_on_another_variable_untouched() {
        check(
            r"<?php return null !== $object ? $other->getName() : null;",
            r"<?php return null !== $object ? $other->getName() : null;",
        );
    }

    #[test]
    fn leaves_a_ternary_passed_as_an_argument_untouched() {
        check(
            r"<?php take(null !== $object ? $object->name : null);",
            r"<?php take(null !== $object ? $object->name : null);",
        );
    }

    #[test]
    fn leaves_a_ternary_in_a_by_reference_function_untouched() {
        check(
            r"<?php function &name($object) { return null !== $object ? $object->name : null; }",
            r"<?php function &name($object) { return null !== $object ? $object->name : null; }",
        );
    }

    #[test]
    fn leaves_a_commented_ternary_untouched() {
        check(
            r"<?php $name = null !== $object /* set */ ? $object->name : null;",
            r"<?php $name = null !== $object /* set */ ? $object->name : null;",
        );
    }

    #[test]
    fn leaves_a_short_ternary_untouched() {
        check(r"<?php $name = $object ?: null;", r"<?php $name = $object ?: null;");
    }

    #[test]
    fn keeps_a_plain_property_fetch_before_the_coalesce() {
        check_with_collector(
            &with_classes(r" function run(?Item $item) { return null !== $item ? $item->name : 'fallback'; }"),
            &with_classes(r" function run(?Item $item) { return $item->name ?? 'fallback'; }"),
        );
    }

    #[test]
    fn makes_a_method_call_nullsafe() {
        check_with_collector(
            &with_classes(r" function run(?Item $item) { return $item === null ? '' : $item->getName(); }"),
            &with_classes(r" function run(?Item $item) { return $item?->getName() ?? ''; }"),
        );
    }

    #[test]
    fn wraps_an_assignment_fallback() {
        check_with_collector(
            &with_classes(r" function run(?Item $item) { return null !== $item ? $item->getName() : $other = 'x'; }"),
            &with_classes(r" function run(?Item $item) { return $item?->getName() ?? ($other = 'x'); }"),
        );
    }

    #[test]
    fn reads_a_builtin_return_type() {
        check_with_collector(
            r"<?php function run(?\DateTimeImmutable $date) { return null !== $date ? $date->format('Y') : ''; }",
            r"<?php function run(?\DateTimeImmutable $date) { return $date?->format('Y') ?? ''; }",
        );
    }

    #[test]
    fn skips_a_nullable_return() {
        check_with_collector(
            &with_classes(r" function run(?Item $item) { return null !== $item ? $item->findName() : ''; }"),
            &with_classes(r" function run(?Item $item) { return null !== $item ? $item->findName() : ''; }"),
        );
    }

    #[test]
    fn skips_a_void_call() {
        let source = r"<?php final class Logger { public function log(string $message): void { echo $message; } } final class Report { public ?Logger $logger = null; public function report(string $message): void { null === $this->logger ? $this->fallback($message) : $this->logger->log($message); } private function fallback(string $message): void { echo 'fallback: ', $message; } }";
        check_with_collector(source, source);
    }

    #[test]
    fn skips_an_untyped_property() {
        check_with_collector(
            &with_classes(r" function run(?Item $item) { return null !== $item ? $item->untyped : ''; }"),
            &with_classes(r" function run(?Item $item) { return null !== $item ? $item->untyped : ''; }"),
        );
    }

    #[test]
    fn keeps_a_partial_application_and_a_first_class_callable() {
        let source = "<?php\n$a = $object !== null ? $object->call(?, 1) : null;\n$b = $object !== null ? $object->call(...) : null;\n$c = $object !== null ? $object->chain()->call(?) : null;";
        assert_rule(&TernaryToNullsafe::new(None), source, source);
    }
}
