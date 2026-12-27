//! Rewrites `$this->method()` into a static call when the class itself
//! declares `method` static, as PHP 7.0 flags calling a static method through
//! an instance. The call becomes `static::method()`; a private method, and any
//! method of a final or anonymous class, becomes `self::method()`. Calls inside
//! a closure or arrow function are left alone, since their `$this` can be
//! rebound, and so are the calls of a PHPUnit test case, which takes both forms.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Arena, ExprMethodCall, ExprStaticCall, IntoNode, Node, StmtClass};
use php_parser::token::TokenId;
use php_parser::version::Version;
use php_parser::visitor::nsresolver::attributes_resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::methodreturn::file_registry;
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name, text};
use rustor_base::rule::internal::{classscope, nodewalk, tokens};

const TEST_CASE_CLASS: &str = "PHPUnit\\Framework\\TestCase";

/// Replaces `$this->staticMethod()` with `static::staticMethod()`.
#[derive(Default)]
pub struct ThisCallOnStaticMethodToStaticCall {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl ThisCallOnStaticMethodToStaticCall {
    pub fn with_version(php_version: Option<Version>) -> Self {
        ThisCallOnStaticMethodToStaticCall {
            php_version,
            class_registry: None,
        }
    }

    /// Reaches PHPUnit's TestCase through the project's and the vendor's classes.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

/// What the walk tells about a class: whether nothing can extend it, and the
/// lowercased names of its static methods, each with whether it is private.
#[derive(Clone)]
struct ClassInfo {
    is_final: bool,
    is_test_case: bool,
    static_methods: HashMap<String, bool>,
}

impl Rule for ThisCallOnStaticMethodToStaticCall {
    fn name(&self) -> &'static str {
        "this-call-on-static-method-to-static-call"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let arena = context.arena;
        let test_cases = test_cases(root, self.class_registry.as_deref());
        let describe = |class: &StmtClass<'_>| describe(class, &test_cases);
        let mut changed = false;
        classscope::walk_mut(root, &describe, &mut |node, scope| {
            let Node::ExprMethodCall(call) = node else {
                return !matches!(node, Node::ScalarEncapsed(_) | Node::ScalarHeredoc(_));
            };
            if scope.kind != classscope::Kind::Class || scope.in_closure {
                return true;
            }
            let Some(class) = scope.class.as_ref().filter(|class| !class.is_test_case) else {
                return true;
            };
            let Some(name) = called_name(call) else {
                return true;
            };
            let Some(&is_private) = class.static_methods.get(&name.to_lowercase()) else {
                return true;
            };
            let keyword = if is_private || class.is_final { "self" } else { "static" };
            *node = static_call(arena, call, keyword);
            changed = true;
            true
        });
        changed
    }
}

fn describe(class: &StmtClass<'_>, test_cases: &HashSet<String>) -> ClassInfo {
    ClassInfo {
        is_final: class.name.is_none() || classscope::has_final_modifier(class),
        is_test_case: attributes_resolved_name(&class.attributes).is_some_and(|name| test_cases.contains(name)),
        static_methods: collect_static_methods(class),
    }
}

/// The classes of the file that are PHPUnit's TestCase or extend it, as Rector's `ClassReflection::is()` reads them.
fn test_cases(root: &Node<'_>, class_registry: Option<&Registry>) -> HashSet<String> {
    let file_wide;
    let class_registry = match class_registry {
        Some(class_registry) => class_registry,
        None => {
            file_wide = file_registry(root);
            &file_wide
        }
    };
    let mut test_cases = HashSet::new();
    nodewalk::inspect(root, &mut |node| {
        if let Node::StmtClass(class) = node
            && let Some(name) = attributes_resolved_name(&class.attributes)
            && class_registry.is_subtype_of(name, TEST_CASE_CLASS)
        {
            test_cases.insert(name.to_string());
        }
        true
    });
    test_cases
}

/// Maps the lowercased name of each static method a class declares to whether
/// it is private.
fn collect_static_methods(class: &StmtClass<'_>) -> HashMap<String, bool> {
    let mut static_methods = HashMap::new();
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        if !has_modifier(method, "static") {
            continue;
        }
        if let Some(name) = identifier_name(method.name.as_ref()) {
            static_methods.insert(name.to_lowercase(), has_modifier(method, "private"));
        }
    }
    static_methods
}

/// The method name of a plain `$this->name(...)` call, one that is not a
/// first-class callable and carries no comment before its name.
fn called_name<'a>(call: &ExprMethodCall<'a>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = &call.var else {
        return None;
    };
    let Some(Node::Identifier(variable_name)) = &variable.name else {
        return None;
    };
    if text(variable_name.value) != "$this" {
        return None;
    }
    let Some(Node::Identifier(name)) = &call.method else {
        return None;
    };
    if call.open_curly_bracket_tkn.is_some()
        || carries_comment(call.object_operator_tkn)
        || carries_comment(name.identifier_tkn)
    {
        return None;
    }
    let first_class_callable = call.args.iter().flatten().any(|argument| {
        matches!(argument, Node::Argument(argument) if argument.variadic_tkn.is_some() && argument.expr.is_none())
    });
    if first_class_callable {
        return None;
    }
    Some(text(name.value))
}

fn carries_comment(carrier: Option<&php_parser::token::Token<'_>>) -> bool {
    carrier.is_some_and(|carrier| !tokens::whitespace_only(carrier.free_floating))
}

/// Builds `<keyword>::name(...)` from the method call, reusing its name,
/// arguments and parentheses.
fn static_call<'a>(arena: &'a Arena, call: &mut ExprMethodCall<'a>, keyword: &str) -> Node<'a> {
    let trivia = call
        .var
        .as_ref()
        .and_then(nodewalk::leading_token)
        .and_then(|leading| leading.free_floating);
    ExprStaticCall {
        class: Some(classscope::keyword(arena, keyword, trivia)),
        double_colon_tkn: Some(tokens::token(arena, TokenId::T_PAAMAYIM_NEKUDOTAYIM, "::")),
        call: call.method.take(),
        open_parenthesis_tkn: call.open_parenthesis_tkn,
        args: call.args.take(),
        separator_tkns: call.separator_tkns.take(),
        close_parenthesis_tkn: call.close_parenthesis_tkn,
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::ThisCallOnStaticMethodToStaticCall;
    use rustor_base::testing::assert_rule;

    fn assert(source: &str, expected: &str) {
        assert_rule(&ThisCallOnStaticMethodToStaticCall::default(), source, expected);
    }

    #[test]
    fn leaves_the_calls_of_a_test_case_and_of_its_subclasses_alone() {
        assert(
            r"<?php
namespace App;

use PHPUnit\Framework\TestCase;

abstract class TransportTestCase extends TestCase
{
    abstract public static function createTransport(): object;

    public function testSend(): void
    {
        $transport = $this->createTransport();
    }
}

abstract class BridgeTestCase extends TransportTestCase
{
    public static function create(): object
    {
        return new \stdClass();
    }

    public function testCreate(): void
    {
        $this->create();
    }
}

class Other
{
    public static function create(): object
    {
        return new \stdClass();
    }

    public function run(): void
    {
        $this->create();
    }
}",
            r"<?php
namespace App;

use PHPUnit\Framework\TestCase;

abstract class TransportTestCase extends TestCase
{
    abstract public static function createTransport(): object;

    public function testSend(): void
    {
        $transport = $this->createTransport();
    }
}

abstract class BridgeTestCase extends TransportTestCase
{
    public static function create(): object
    {
        return new \stdClass();
    }

    public function testCreate(): void
    {
        $this->create();
    }
}

class Other
{
    public static function create(): object
    {
        return new \stdClass();
    }

    public function run(): void
    {
        static::create();
    }
}",
        );
    }

    #[test]
    fn turns_a_call_on_a_public_static_method_into_static() {
        assert(
            r"<?php class Foo { public function run() { return $this->name(1, 2); } public static function name($a, $b) {} }",
            r"<?php class Foo { public function run() { return static::name(1, 2); } public static function name($a, $b) {} }",
        );
    }

    #[test]
    fn turns_a_call_on_a_private_static_method_into_self() {
        assert(
            r"<?php class Foo { public function run() { return $this->name(); } private static function name() {} }",
            r"<?php class Foo { public function run() { return self::name(); } private static function name() {} }",
        );
    }

    #[test]
    fn turns_a_call_in_a_final_class_into_self() {
        assert(
            r"<?php final class Foo { public function run() { return $this->name(); } public static function name() {} }",
            r"<?php final class Foo { public function run() { return self::name(); } public static function name() {} }",
        );
    }

    #[test]
    fn matches_the_method_name_without_regard_to_case() {
        assert(
            r"<?php class Foo { public function run() { return $this->NAME(); } protected static function name() {} }",
            r"<?php class Foo { public function run() { return static::NAME(); } protected static function name() {} }",
        );
    }

    #[test]
    fn keeps_a_call_on_an_instance_method() {
        assert(
            r"<?php class Foo { public function run() { return $this->name(); } public function name() {} }",
            r"<?php class Foo { public function run() { return $this->name(); } public function name() {} }",
        );
    }

    #[test]
    fn keeps_a_call_on_a_method_the_class_does_not_declare() {
        assert(
            r"<?php class Foo extends Bar { public function run() { return $this->name(); } }",
            r"<?php class Foo extends Bar { public function run() { return $this->name(); } }",
        );
    }

    #[test]
    fn keeps_a_call_on_another_object() {
        assert(
            r"<?php class Foo { public function run($other) { return $other->name(); } public static function name() {} }",
            r"<?php class Foo { public function run($other) { return $other->name(); } public static function name() {} }",
        );
    }

    #[test]
    fn keeps_a_first_class_callable() {
        assert(
            r"<?php class Foo { public function run() { return $this->name(...); } public static function name() {} }",
            r"<?php class Foo { public function run() { return $this->name(...); } public static function name() {} }",
        );
    }

    #[test]
    fn keeps_a_call_inside_an_interpolated_string() {
        assert(
            r#"<?php class Foo { public function run() { return "{$this->name()}"; } public static function name() {} }"#,
            r#"<?php class Foo { public function run() { return "{$this->name()}"; } public static function name() {} }"#,
        );
    }

    #[test]
    fn keeps_a_call_inside_a_closure() {
        assert(
            r"<?php class Foo { public function run() { return fn () => $this->name(); } public static function name() {} }",
            r"<?php class Foo { public function run() { return fn () => $this->name(); } public static function name() {} }",
        );
    }

    #[test]
    fn keeps_a_call_in_a_trait() {
        assert(
            r"<?php trait Foo { public function run() { return $this->name(); } public static function name() {} }",
            r"<?php trait Foo { public function run() { return $this->name(); } public static function name() {} }",
        );
    }

    #[test]
    fn keeps_a_call_inside_a_nested_anonymous_class() {
        assert(
            r"<?php class Foo { public function run() { return new class { public function run() { return $this->name(); } }; } public static function name() {} }",
            r"<?php class Foo { public function run() { return new class { public function run() { return $this->name(); } }; } public static function name() {} }",
        );
    }

    #[test]
    fn skips_old_version() {
        let source =
            r"<?php class Foo { public function run() { return $this->name(); } public static function name() {} }";
        assert_rule(
            &ThisCallOnStaticMethodToStaticCall::with_version(Some(Version::new(5, 6))),
            source,
            source,
        );
    }
}
