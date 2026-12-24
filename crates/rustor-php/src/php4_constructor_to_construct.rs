//! Turns a PHP 4 style constructor - a method named after its own class - into
//! `__construct`, a port of Rector's Php4ConstructorRector. In a named class of
//! a non-namespaced file, the first non-static, non-abstract method named
//! exactly as the class (or with its first letter lowercased) is renamed, unless
//! the class already declares `__construct`; one that only delegates to
//! `$this->__construct()` is removed. Calls to the parent's PHP 4 constructor
//! become calls to the parent's `__construct`.

use std::sync::Arc;

use php_parser::ast::{Arena, ExprMethodCall, ExprStaticCall, IntoNode, Name, Node, StmtClass, StmtClassMethod, Vec};
use php_parser::token::TokenId;
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{self, has_modifier, identifier_name, name_text, node_id};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token, remove_statements};
use rustor_base::rule::internal::tokens::{self, Trivia};

const CONSTRUCT_NAME: &str = "__construct";

/// Renames the PHP 4 style constructor of every eligible class.
#[derive(Default)]
pub struct Php4ConstructorToConstruct {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl Php4ConstructorToConstruct {
    pub fn new(php_version: Option<Version>) -> Self {
        Php4ConstructorToConstruct {
            php_version,
            class_registry: None,
        }
    }

    /// Looks parent classes up in the project-wide registry.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        Php4ConstructorToConstruct {
            php_version,
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for Php4ConstructorToConstruct {
    fn name(&self) -> &'static str {
        "php4-constructor-to-construct"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        if declares_namespace(root) || has_curly_offset(root) {
            return false;
        }
        let local;
        let class_registry = match self.class_registry.as_deref() {
            Some(registry) => registry,
            None => {
                let mut registry = Registry::new();
                registry.collect(root);
                local = registry;
                &local
            }
        };
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node {
                changed |= rename_constructor(arena, class, class_registry);
            }
            true
        });
        changed
    }
}

/// Whether the file reads an offset as `$value{0}`: PHPStan cannot parse it, so Rector finds no reflection of the
/// classes in the file and skips them.
fn has_curly_offset(root: &Node<'_>) -> bool {
    let mut found = false;
    inspect(root, &mut |node| {
        if let Node::ExprArrayDimFetch(fetch) = node
            && fetch
                .open_bracket_tkn
                .is_some_and(|open| open.id == TokenId::char(b'{'))
        {
            found = true;
        }
        !found
    });
    found
}

/// Whether the file puts its declarations in a named namespace; the global
/// `namespace { ... }` does not count.
fn declares_namespace(root: &Node<'_>) -> bool {
    let mut found = false;
    inspect(root, &mut |node| {
        if let Node::StmtNamespace(namespace) = node
            && namespace.name.is_some()
        {
            found = true;
        }
        true
    });
    found
}

/// Whether a PHP 4 constructor was found, so the class may have changed.
fn rename_constructor<'a>(arena: &'a Arena, class: &mut StmtClass<'a>, class_registry: &Registry) -> bool {
    let Some(class_name) = identifier_name(class.name.as_ref()) else {
        return false;
    };
    let parent_name = class.extends.as_ref().map(name_text).unwrap_or_default();
    let parent_unique = class
        .extends
        .as_ref()
        .and_then(resolved_name)
        .is_some_and(|name| class_registry.is_unique(name));
    let Some(statements) = class.stmts.as_mut() else {
        return false;
    };
    let Some(index) = statements.iter().position(
        |statement| matches!(statement, Node::StmtClassMethod(method) if is_php4_constructor(method, class_name)),
    ) else {
        return false;
    };

    if !parent_name.is_empty()
        && parent_unique
        && let Node::StmtClassMethod(method) = &mut statements[index]
    {
        rename_parent_constructor_calls(arena, method, &parent_name);
    }
    if !has_method(statements, CONSTRUCT_NAME)
        && let Node::StmtClassMethod(method) = &mut statements[index]
    {
        rename_method(arena, method, CONSTRUCT_NAME);
    }
    let has_parent_method = has_method(statements, &parent_name);

    let mut removed = false;
    if let Node::StmtClassMethod(method) = &mut statements[index] {
        for method_statement in method_statements(method) {
            let Node::StmtExpression(expression) = method_statement else {
                continue;
            };
            if is_this_call_named(expression.expr.as_ref(), CONSTRUCT_NAME) {
                removed = true;
            }
            if !parent_name.is_empty()
                && !has_parent_method
                && is_this_call_named(expression.expr.as_ref(), &parent_name)
                && let Some(Node::ExprMethodCall(call)) = &mut expression.expr
            {
                let replacement = parent_construct_call(arena, call, &parent_name);
                expression.expr = Some(replacement);
            }
        }
    }
    if removed {
        let removed_address = node_id(&statements[index]);
        remove_statements(arena, statements, &mut |statement| {
            node_id(statement) == removed_address
        });
    }
    true
}

/// Whether a method is named exactly as its class, or as the class with its
/// first letter lowercased, as Rector matches it.
fn is_php4_constructor(method: &StmtClassMethod<'_>, class_name: &str) -> bool {
    let Some(method_name) = identifier_name(method.name.as_ref()) else {
        return false;
    };
    let mut lowered_first = String::new();
    let mut characters = class_name.chars();
    if let Some(first) = characters.next() {
        lowered_first.extend(first.to_lowercase());
        lowered_first.push_str(characters.as_str());
    }
    if method_name != class_name && method_name != lowered_first {
        return false;
    }
    !has_modifier(method, "static") && !has_modifier(method, "abstract")
}

/// Whether the class body declares the named method, in any casing.
fn has_method(statements: &[Node<'_>], name: &str) -> bool {
    statements.iter().any(|statement| {
        matches!(statement, Node::StmtClassMethod(method)
            if identifier_name(method.name.as_ref()).is_some_and(|method_name| method_name.eq_ignore_ascii_case(name)))
    })
}

fn method_statements<'t, 'a>(method: &'t mut StmtClassMethod<'a>) -> &'t mut [Node<'a>] {
    match &mut method.stmt {
        Some(Node::StmtStmtList(list)) => list.stmts.as_deref_mut().unwrap_or_default(),
        _ => &mut [],
    }
}

/// Turns `ParentClass::ParentClass()` and `parent::ParentClass()` statements
/// into `parent::__construct()`.
fn rename_parent_constructor_calls<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>, parent_name: &str) {
    for method_statement in method_statements(method) {
        let Node::StmtExpression(expression) = method_statement else {
            continue;
        };
        let Some(Node::ExprStaticCall(call)) = &mut expression.expr else {
            continue;
        };
        let Some(mut class_name) = call.class.as_ref().and_then(plain_name) else {
            continue;
        };
        if class_name.eq_ignore_ascii_case(parent_name) {
            let trivia = call.class.as_ref().and_then(leading_trivia);
            let mut parts = Vec::new_in(arena);
            parts.push(nodeutil::name_part(arena, "parent", trivia));
            call.class = Some(
                Name {
                    parts: Some(parts),
                    ..Default::default()
                }
                .node(arena),
            );
            class_name = "parent".to_string();
        }
        if !class_name.eq_ignore_ascii_case("parent") {
            continue;
        }
        if identifier_name(call.call.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case(parent_name))
            && let Some(Node::Identifier(identifier)) = &mut call.call
        {
            rename_identifier(arena, identifier, CONSTRUCT_NAME);
        }
    }
}

/// The text of a written class name.
fn plain_name(node: &Node<'_>) -> Option<String> {
    if !matches!(node, Node::Name(_) | Node::NameFullyQualified(_)) {
        return None;
    }
    let text = name_text(node);
    (!text.is_empty()).then_some(text)
}

fn leading_trivia<'a>(node: &Node<'a>) -> Trivia<'a> {
    leading_token(node).and_then(|token| token.free_floating)
}

/// Whether expr is `$this->name(...)`, the name matched exactly.
fn is_this_call_named(expr: Option<&Node<'_>>, name: &str) -> bool {
    let Some(Node::ExprMethodCall(call)) = expr else {
        return false;
    };
    let Some(Node::ExprVariable(variable)) = &call.var else {
        return false;
    };
    if identifier_name(variable.name.as_ref()) != Some("$this") {
        return false;
    }
    matches!(&call.method, Some(Node::Identifier(identifier)) if identifier.value == Some(name.as_bytes()))
}

/// Builds `\ParentClass::__construct(...)` from a `$this->ParentClass(...)`
/// call, keeping its arguments.
fn parent_construct_call<'a>(arena: &'a Arena, call: &mut ExprMethodCall<'a>, parent_name: &str) -> Node<'a> {
    let trivia = call.var.as_ref().and_then(leading_trivia);
    ExprStaticCall {
        class: Some(nodeutil::fully_qualified_name(arena, parent_name, trivia)),
        double_colon_tkn: Some(tokens::token(arena, TokenId::T_PAAMAYIM_NEKUDOTAYIM, "::")),
        call: Some(nodeutil::identifier(arena, TokenId::T_STRING, CONSTRUCT_NAME)),
        open_parenthesis_tkn: call.open_parenthesis_tkn,
        args: call.args.take(),
        separator_tkns: call.separator_tkns.take(),
        close_parenthesis_tkn: call.close_parenthesis_tkn,
        ..Default::default()
    }
    .node(arena)
}

/// Rewrites the method's name, keeping the trivia of its token.
fn rename_method<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>, name: &str) {
    if let Some(Node::Identifier(identifier)) = &mut method.name {
        rename_identifier(arena, identifier, name);
    }
}

fn rename_identifier<'a>(arena: &'a Arena, identifier: &mut php_parser::ast::Identifier<'a>, name: &str) {
    let value: &'a str = arena.alloc_str(name);
    identifier.value = Some(value.as_bytes());
    if let Some(token) = identifier.identifier_tkn {
        identifier.identifier_tkn = Some(tokens::with_value(arena, token, name));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&Php4ConstructorToConstruct::default(), source, expected);
    }

    #[test]
    fn renames_the_class_named_method() {
        check(
            "<?php class Registry { public function Registry() {} }",
            "<?php class Registry { public function __construct() {} }",
        );
    }

    #[test]
    fn leaves_a_class_in_a_file_with_a_curly_offset() {
        let source = "<?php class Registry { function Registry() {} function first($value) { return $value{0}; } }";
        rustor_base::testing::assert_rule_as(
            &Php4ConstructorToConstruct::default(),
            Version::new(7, 4),
            source,
            source,
        );
    }

    #[test]
    fn renames_a_method_with_the_first_letter_lowercased() {
        check(
            "<?php class Registry { function registry() {} }",
            "<?php class Registry { function __construct() {} }",
        );
    }

    #[test]
    fn leaves_a_method_written_in_another_case() {
        let source = "<?php class Registry { function REGISTRY() {} }";
        check(source, source);
    }

    #[test]
    fn keeps_the_parameters_and_the_body() {
        check(
            "<?php class Registry { public function Registry($items) { $this->items = $items; } }",
            "<?php class Registry { public function __construct($items) { $this->items = $items; } }",
        );
    }

    #[test]
    fn keeps_the_docblock_above_the_method() {
        check(
            "<?php class Registry {\n    /** Builds it. */\n    public function Registry() {}\n}",
            "<?php class Registry {\n    /** Builds it. */\n    public function __construct() {}\n}",
        );
    }

    #[test]
    fn leaves_the_other_methods_untouched() {
        check(
            "<?php class Registry { public function Registry() {} public function all() {} }",
            "<?php class Registry { public function __construct() {} public function all() {} }",
        );
    }

    #[test]
    fn leaves_a_class_already_declaring_construct() {
        let source = "<?php class Registry { public function __construct() {} public function Registry() {} }";
        check(source, source);
    }

    #[test]
    fn leaves_a_static_method() {
        let source = "<?php class Registry { public static function Registry() {} }";
        check(source, source);
    }

    #[test]
    fn leaves_an_abstract_method() {
        let source = "<?php abstract class Registry { abstract public function Registry(); }";
        check(source, source);
    }

    #[test]
    fn leaves_a_namespaced_class() {
        let source = "<?php namespace App; class Registry { public function Registry() {} }";
        check(source, source);
    }

    #[test]
    fn leaves_an_interface_method() {
        let source = "<?php interface Registry { public function Registry(); }";
        check(source, source);
    }

    #[test]
    fn leaves_a_trait_method() {
        let source = "<?php trait Registry { public function Registry() {} }";
        check(source, source);
    }

    #[test]
    fn leaves_a_method_not_named_after_its_class() {
        let source = "<?php class Registry { public function build() {} }";
        check(source, source);
    }

    #[test]
    fn renames_a_class_whose_subclass_calls_the_parent_by_its_new_name() {
        check(
            "<?php class Registry { function Registry() {} } class Cache extends Registry { function Cache() { parent::__construct(); } }",
            "<?php class Registry { function __construct() {} } class Cache extends Registry { function __construct() { parent::__construct(); } }",
        );
    }

    #[test]
    fn renames_a_parent_call_to_the_parent_php4_constructor() {
        check(
            "<?php class Registry { function Registry() {} } class Cache extends Registry { function Cache() { parent::REGISTRY(); } }",
            "<?php class Registry { function __construct() {} } class Cache extends Registry { function __construct() { parent::__construct(); } }",
        );
    }

    #[test]
    fn renames_a_call_through_the_parent_class_name() {
        check(
            "<?php class Registry { function Registry() {} } class Cache extends Registry { function Cache() { Registry::Registry(); } }",
            "<?php class Registry { function __construct() {} } class Cache extends Registry { function __construct() { parent::__construct(); } }",
        );
    }

    #[test]
    fn turns_a_this_call_to_the_parent_php4_constructor_into_a_parent_construct_call() {
        check(
            "<?php class Cache extends Registry { function Cache($size) { $this->Registry($size); } }",
            "<?php class Cache extends Registry { function __construct($size) { \\Registry::__construct($size); } }",
        );
    }

    #[test]
    fn removes_a_php4_constructor_delegating_to_construct() {
        check(
            "<?php\nclass Registry\n{\n    function __construct() {}\n\n    function Registry()\n    {\n        $this->__construct();\n    }\n}",
            "<?php\nclass Registry\n{\n    function __construct() {}\n}",
        );
    }

    #[test]
    fn renames_despite_an_unrelated_class_calling_the_old_name() {
        check(
            "<?php class Registry { function Registry() {} } class Other { function run() { $this->Registry(); } }",
            "<?php class Registry { function __construct() {} } class Other { function run() { $this->Registry(); } }",
        );
    }

    #[test]
    fn skips_below_php70() {
        let source = "<?php class Registry { public function Registry() {} }";
        assert_rule(
            &Php4ConstructorToConstruct::new(Some(Version::new(5, 6))),
            source,
            source,
        );
    }

    #[test]
    fn runs_on_php74() {
        assert_rule(
            &Php4ConstructorToConstruct::new(Some(Version::new(7, 4))),
            "<?php class Registry { public function Registry() {} }",
            "<?php class Registry { public function __construct() {} }",
        );
    }
}
