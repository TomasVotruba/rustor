//! Replaces `Closure::fromCallable()` of a literal callable with the
//! first-class callable syntax PHP 8.1 added: `Closure::fromCallable('trim')`
//! becomes `\trim(...)`, `[$this, 'run']` becomes `$this->run(...)` and
//! `[Foo::class, 'run']` becomes `\App\Foo::run(...)`. A variable other than
//! `$this` in the array may hold a class name, so it is left alone - unless
//! it is a parameter typed with a class that its function mentions nowhere
//! else.

use std::collections::HashSet;

use php_parser::ast::{
    Arena, Argument, ExprFunctionCall, ExprMethodCall, ExprStaticCall, IntoNode, Node, ScalarString, Vec,
};
use php_parser::token::TokenId;
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, identifier, identifier_name, text};
use rustor_base::rule::internal::nodewalk::{
    comment_text, inspect, leading_token, replace, set_leading_trivia, token_comments, token_text,
};
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::variablescope;

/// The type keywords that do not name a class.
const NON_CLASS_TYPES: &[&str] = &[
    "array", "bool", "callable", "false", "float", "int", "iterable", "mixed", "never", "null", "string", "true",
    "void",
];

/// Turns `Closure::fromCallable()` into a first-class callable.
#[derive(Default)]
pub struct ClosureFromCallableToFirstClassCallable {
    pub php_version: Option<Version>,
}

impl ClosureFromCallableToFirstClassCallable {
    pub fn new(php_version: Option<Version>) -> Self {
        ClosureFromCallableToFirstClassCallable { php_version }
    }
}

/// What a literal callable becomes.
enum Plan {
    /// `\name(...)`
    Function(String),
    /// `$target->method(...)`
    Method(String),
    /// `\Class::method(...)`
    QualifiedStatic(String, String),
    /// `Class::method(...)`, the class kept as written
    KeptStatic(String),
}

impl Rule for ClosureFromCallableToFirstClassCallable {
    fn name(&self) -> &'static str {
        "closure-from-callable-to-first-class-callable"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["fromcallable"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 1)))
        {
            return false;
        }
        let objects = object_parameter_uses(root);
        let arena = context.arena;
        let mut changed = false;
        replace(root, &mut |node| {
            let plan = plan(node, &objects)?;
            changed = true;
            let trivia = leading_token(node).and_then(|token| token.free_floating);
            let Node::ExprStaticCall(call) = node else {
                return None;
            };
            let Some(Node::Argument(argument)) = call.args.as_mut().and_then(|args| args.first_mut()) else {
                return None;
            };
            let mut replacement = build(arena, plan, argument.expr.as_mut()?)?;
            set_leading_trivia(arena, &mut replacement, trivia);
            Some(replacement)
        });
        changed
    }
}

fn plan(node: &Node<'_>, objects: &HashSet<usize>) -> Option<Plan> {
    let Node::ExprStaticCall(call) = node else {
        return None;
    };
    if !is_closure_from_callable(call) {
        return None;
    }
    // a comment inside the call would go with it
    if comment_text(node) != token_comments(leading_token(node)) {
        return None;
    }
    let [Node::Argument(argument)] = call.args.as_deref().unwrap_or_default() else {
        return None;
    };
    if argument.name.is_some() || argument.variadic_tkn.is_some() || argument.ampersand_tkn.is_some() {
        return None;
    }
    match argument.expr.as_ref()? {
        Node::ScalarString(literal) => {
            let name = string_value(literal)?;
            is_qualified_name(&name).then_some(Plan::Function(name))
        }
        Node::ExprArray(array) => array_plan(array.items.as_deref().unwrap_or_default(), objects),
        _ => None,
    }
}

fn is_closure_from_callable(call: &ExprStaticCall<'_>) -> bool {
    let Some(Node::Identifier(method)) = &call.call else {
        return false;
    };
    if !text(method.value).eq_ignore_ascii_case("fromCallable") {
        return false;
    }
    let parts = match &call.class {
        Some(Node::NameFullyQualified(name)) => name.parts.as_deref(),
        Some(class @ Node::Name(name)) => {
            // an unqualified Closure only means \Closure when it resolves there
            let resolved = resolved_name(class);
            if !resolved.is_some_and(|resolved| {
                resolved
                    .strip_prefix('\\')
                    .unwrap_or(resolved)
                    .eq_ignore_ascii_case("Closure")
            }) {
                return false;
            }
            name.parts.as_deref()
        }
        _ => return false,
    };
    matches!(parts.unwrap_or_default(), [Node::NamePart(part)] if text(part.value).eq_ignore_ascii_case("Closure"))
}

fn array_plan(items: &[Node<'_>], objects: &HashSet<usize>) -> Option<Plan> {
    let [first, second] = items else {
        return None;
    };
    let target = plain_item(first)?;
    let Node::ScalarString(method_literal) = plain_item(second)? else {
        return None;
    };
    let method = string_value(method_literal)?;
    if !is_identifier(&method) {
        return None;
    }

    match target {
        Node::ExprVariable(_) => {
            (token_text(target) == "$this" || objects.contains(&node_id(target))).then_some(Plan::Method(method))
        }
        Node::ScalarString(literal) => {
            let class_name = string_value(literal)?;
            if !is_qualified_name(&class_name)
                || is_special_class_name(class_name.strip_prefix('\\').unwrap_or(&class_name))
            {
                return None;
            }
            Some(Plan::QualifiedStatic(class_name, method))
        }
        Node::ExprClassConstFetch(fetch) => {
            let Some(Node::Identifier(constant)) = &fetch.r#const else {
                return None;
            };
            if !text(constant.value).eq_ignore_ascii_case("class") {
                return None;
            }
            match &fetch.class {
                Some(class @ Node::Name(name)) => {
                    if name.parts.as_ref().is_some_and(|parts| parts.len() == 1)
                        && token_text(class).eq_ignore_ascii_case("parent")
                    {
                        return None;
                    }
                    // like Rector, write the class out fully qualified
                    if let Some(resolved) = resolved_name(class)
                        && !is_special_class_name(resolved.strip_prefix('\\').unwrap_or(resolved))
                    {
                        return Some(Plan::QualifiedStatic(resolved.to_string(), method));
                    }
                }
                Some(Node::NameFullyQualified(_) | Node::NameRelative(_)) => {}
                _ => return None,
            }
            Some(Plan::KeptStatic(method))
        }
        _ => None,
    }
}

fn build<'a>(arena: &'a Arena, plan: Plan, callable: &mut Node<'a>) -> Option<Node<'a>> {
    Some(match plan {
        Plan::Function(name) => ExprFunctionCall {
            function: Some(fully_qualified_name(arena, &name, None)),
            open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
            args: Some(placeholder_arguments(arena)),
            close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
            ..Default::default()
        }
        .node(arena),
        Plan::Method(method) => ExprMethodCall {
            var: Some(take_item(callable)?),
            object_operator_tkn: Some(tokens::token(arena, TokenId::T_OBJECT_OPERATOR, "->")),
            method: Some(identifier(arena, TokenId::T_STRING, &method)),
            open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
            args: Some(placeholder_arguments(arena)),
            close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
            ..Default::default()
        }
        .node(arena),
        Plan::QualifiedStatic(class, method) => static_call(arena, fully_qualified_name(arena, &class, None), &method),
        Plan::KeptStatic(method) => {
            let Node::ExprClassConstFetch(fetch) = &mut take_item(callable)? else {
                return None;
            };
            static_call(arena, fetch.class.take()?, &method)
        }
    })
}

/// Takes the first item value out of the array callable.
fn take_item<'a>(callable: &mut Node<'a>) -> Option<Node<'a>> {
    let Node::ExprArray(array) = callable else {
        return None;
    };
    let Some(Node::ExprArrayItem(item)) = array.items.as_mut().and_then(|items| items.first_mut()) else {
        return None;
    };
    item.val.take()
}

/// The value of an array item that has no key, reference or spread.
fn plain_item<'t, 'a>(item: &'t Node<'a>) -> Option<&'t Node<'a>> {
    let Node::ExprArrayItem(item) = item else {
        return None;
    };
    if item.key.is_some() || item.ampersand_tkn.is_some() || item.ellipsis_tkn.is_some() {
        return None;
    }
    item.val.as_ref()
}

fn is_special_class_name(name: &str) -> bool {
    ["self", "static", "parent"]
        .iter()
        .any(|special| name.eq_ignore_ascii_case(special))
}

/// The content of a string literal that has no escape sequence or
/// interpolation beyond a doubled backslash in single quotes.
fn string_value(literal: &ScalarString<'_>) -> Option<String> {
    let raw = text(literal.value);
    if literal.minus_tkn.is_some() || raw.len() < 2 {
        return None;
    }
    let content = &raw[1..raw.len() - 1];
    match raw.as_bytes()[0] {
        b'\'' => (!content.contains("\\'")).then(|| content.replace("\\\\", "\\")),
        b'"' => (!content.contains(['\\', '$'])).then(|| content.to_string()),
        _ => None,
    }
}

fn is_identifier_start(character: char) -> bool {
    character.is_ascii_alphabetic() || character == '_' || ('\u{80}'..='\u{ff}').contains(&character)
}

fn is_identifier_char(character: char) -> bool {
    is_identifier_start(character) || character.is_ascii_digit()
}

/// Matches `^[A-Za-z_\x80-\xff][A-Za-z0-9_\x80-\xff]*$`.
fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(is_identifier_start) && chars.all(is_identifier_char)
}

/// An identifier, or several joined by `\`, with an optional leading `\`.
fn is_qualified_name(name: &str) -> bool {
    name.strip_prefix('\\').unwrap_or(name).split('\\').all(is_identifier)
}

fn static_call<'a>(arena: &'a Arena, class: Node<'a>, method: &str) -> Node<'a> {
    ExprStaticCall {
        class: Some(class),
        double_colon_tkn: Some(tokens::token(arena, TokenId::T_PAAMAYIM_NEKUDOTAYIM, "::")),
        call: Some(identifier(arena, TokenId::T_STRING, method)),
        open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
        args: Some(placeholder_arguments(arena)),
        close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
        ..Default::default()
    }
    .node(arena)
}

fn placeholder_arguments<'a>(arena: &'a Arena) -> Vec<'a, Node<'a>> {
    let mut arguments = Vec::new_in(arena);
    arguments.push(
        Argument {
            variadic_tkn: Some(tokens::token(arena, TokenId::T_ELLIPSIS, "...")),
            ..Default::default()
        }
        .node(arena),
    );
    arguments
}

/// The variables that are the only mention of a parameter typed with a class,
/// without a default, in its function's own scope: such a variable always
/// holds an object.
fn object_parameter_uses(root: &Node<'_>) -> HashSet<usize> {
    let mut objects = HashSet::new();
    inspect(root, &mut |node| {
        let (parameters, statements) = match node {
            Node::StmtFunction(function) => (&function.params, &function.stmts),
            Node::ExprClosure(closure) => (&closure.params, &closure.stmts),
            Node::StmtClassMethod(method) => match &method.stmt {
                Some(Node::StmtStmtList(body)) => (&method.params, &body.stmts),
                _ => return true,
            },
            _ => return true,
        };
        let statements = statements.as_deref().unwrap_or_default();
        if statements.iter().any(variablescope::has_hidden_access) {
            return true;
        }
        for parameter in parameters.iter().flatten() {
            let Node::Parameter(parameter) = parameter else {
                continue;
            };
            if !is_class_type(parameter.r#type.as_ref())
                || parameter.default_value.is_some()
                || parameter.ampersand_tkn.is_some()
                || parameter.variadic_tkn.is_some()
            {
                continue;
            }
            let Some(Node::ExprVariable(variable)) = &parameter.var else {
                continue;
            };
            let Some(name) = identifier_name(variable.name.as_ref()) else {
                continue;
            };
            let count: usize = statements
                .iter()
                .map(|statement| variablescope::count_variable(statement, name))
                .sum();
            if count != 1 {
                continue;
            }
            if let Some(found) = own_scope_variable(statements, name) {
                objects.insert(found);
            }
        }
        true
    });
    objects
}

fn is_class_type(type_node: Option<&Node<'_>>) -> bool {
    match type_node {
        Some(name @ Node::Name(_)) => !NON_CLASS_TYPES.contains(&token_text(name).to_lowercase().as_str()),
        Some(Node::NameFullyQualified(_)) => true,
        _ => false,
    }
}

/// The identity of the variable of the given name outside any nested function
/// or class.
fn own_scope_variable(statements: &[Node<'_>], name: &str) -> Option<usize> {
    let mut found = None;
    for statement in statements {
        inspect(statement, &mut |node| match node {
            Node::StmtFunction(_) | Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtClass(_) => false,
            Node::ExprVariable(variable) => {
                if identifier_name(variable.name.as_ref()) == Some(name) {
                    found = Some(node_id(node));
                }
                true
            }
            _ => true,
        });
    }
    found
}

fn node_id(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn assert_default(source: &str, expected: &str) {
        assert_rule(
            &ClosureFromCallableToFirstClassCallable::new(Some(Version::new(8, 1))),
            source,
            expected,
        );
    }

    #[test]
    fn turns_a_function_name_into_a_fully_qualified_callable() {
        assert_default(
            "<?php\nnamespace App;\n$trim = \\Closure::fromCallable('trim');\n$other = \\Closure::fromCallable('\\Psl\\Str\\trim');",
            "<?php\nnamespace App;\n$trim = \\trim(...);\n$other = \\Psl\\Str\\trim(...);",
        );
    }

    #[test]
    fn turns_a_this_method_into_a_method_callable() {
        assert_default(
            "<?php\nclass Runner {\n    public function run() {\n        return \\Closure::fromCallable([$this, 'handle']);\n    }\n}",
            "<?php\nclass Runner {\n    public function run() {\n        return $this->handle(...);\n    }\n}",
        );
    }

    #[test]
    fn turns_a_class_constant_and_a_class_string_into_static_callables() {
        assert_default(
            "<?php\nuse Closure;\nClosure::fromCallable([self::class, 'run']);\nClosure::fromCallable([Foo::class, 'run']);\nClosure::fromCallable(['Foo\\Bar', 'run']);",
            "<?php\nuse Closure;\nself::run(...);\n\\Foo::run(...);\n\\Foo\\Bar::run(...);",
        );
    }

    #[test]
    fn keeps_another_variable_that_may_hold_a_class_name() {
        let source = "<?php\n\\Closure::fromCallable([$object, 'run']);";
        assert_default(source, source);
    }

    #[test]
    fn turns_a_class_typed_parameter_into_a_method_callable() {
        assert_default(
            "<?php\nfunction run(\\stdClass $object) {\n    return \\Closure::fromCallable([$object, 'run']);\n}",
            "<?php\nfunction run(\\stdClass $object) {\n    return $object->run(...);\n}",
        );
    }

    #[test]
    fn keeps_a_class_typed_parameter_that_is_reassigned_nullable_or_used_in_a_closure() {
        let source = "<?php\nfunction run(Foo $object, ?Foo $other, Foo $third) {\n    $object = 'Foo';\n    \\Closure::fromCallable([$object, 'run']);\n    \\Closure::fromCallable([$other, 'run']);\n    function () { \\Closure::fromCallable([$third, 'run']); };\n}";
        assert_default(source, source);
    }

    #[test]
    fn keeps_parent_and_a_method_string() {
        let source = "<?php\n\\Closure::fromCallable([parent::class, 'run']);\n\\Closure::fromCallable('Foo::run');";
        assert_default(source, source);
    }

    #[test]
    fn keeps_a_closure_class_of_the_current_namespace() {
        let source = "<?php\nnamespace App;\nClosure::fromCallable('trim');";
        assert_default(source, source);
    }

    #[test]
    fn keeps_a_dynamic_callable() {
        let source = "<?php\n\\Closure::fromCallable($callable);\n\\Closure::fromCallable([$this, $method]);";
        assert_default(source, source);
    }

    #[test]
    fn keeps_a_call_with_a_comment_inside() {
        let source = "<?php\n\\Closure::fromCallable(/* trim */ 'trim');";
        assert_default(source, source);
    }

    #[test]
    fn keeps_below_php81() {
        let source = "<?php\n\\Closure::fromCallable('trim');";
        assert_rule(
            &ClosureFromCallableToFirstClassCallable::new(Some(Version::new(8, 0))),
            source,
            source,
        );
    }
}
