//! Makes the `__set_state()` magic method static, as PHP 8.0 requires.

use php_parser::ast::{Arena, Node, StmtClassMethod, Vec};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier, identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, set_leading_trivia};
use rustor_base::rule::internal::tokens;

/// Turns `public function __set_state($array)` into
/// `public static function __set_state($array)`.
#[derive(Default)]
pub struct SetStateToStatic {
    pub php_version: Option<Version>,
}

impl SetStateToStatic {
    pub fn new(php_version: Option<Version>) -> Self {
        SetStateToStatic { php_version }
    }
}

impl Rule for SetStateToStatic {
    fn name(&self) -> &'static str {
        "set-state-to-static"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["__set_state"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node
                && is_non_static_set_state(method)
                && !method.stmt.as_ref().is_some_and(uses_this)
            {
                append_static(context.arena, method);
                changed = true;
            }
            true
        });
        changed
    }
}

fn is_non_static_set_state(method: &StmtClassMethod<'_>) -> bool {
    identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("__set_state"))
        && !has_modifier(method, "static")
}

/// Whether the body reads `$this`, which a static method has no access to.
fn uses_this(body: &Node<'_>) -> bool {
    let mut found = false;
    inspect(body, &mut |node| {
        if let Node::ExprVariable(variable) = node
            && let Some(Node::Identifier(name)) = variable.name.as_ref()
            && text(name.value) == "$this"
        {
            found = true;
        }
        !found
    });
    found
}

/// Adds `static` as the last modifier, right before `function`. Without any
/// modifier, it takes over the indentation held by `function`.
fn append_static<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>) {
    let mut trivia = tokens::whitespace(arena, " ");
    let modifiers = method.modifiers.get_or_insert_with(|| Vec::new_in(arena));
    if modifiers.is_empty()
        && let Some(function_tkn) = method.function_tkn
    {
        trivia = function_tkn.free_floating;
        method.function_tkn = Some(tokens::with_trivia(arena, function_tkn, tokens::whitespace(arena, " ")));
    }
    let mut keyword = identifier(arena, TokenId::T_STATIC, "static");
    set_leading_trivia(arena, &mut keyword, trivia);
    modifiers.push(keyword);
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::SetStateToStatic;
    use rustor_base::testing::assert_rule;

    #[test]
    fn applies() {
        let cases = [
            // adds static after the visibility
            (
                "<?php class A {
    public function __set_state($array) { return new A(); }
}",
                "<?php class A {
    public static function __set_state($array) { return new A(); }
}",
            ),
            // adds static to a method without modifiers
            (
                "<?php class A {
    function __set_state($array) { return new A(); }
}",
                "<?php class A {
    static function __set_state($array) { return new A(); }
}",
            ),
            // matches the name in any casing
            (
                "<?php class A {
    public function __SET_STATE($array) { return new A(); }
}",
                "<?php class A {
    public static function __SET_STATE($array) { return new A(); }
}",
            ),
            // adds static to an interface method
            (
                "<?php interface A {
    public function __set_state(array $array);
}",
                "<?php interface A {
    public static function __set_state(array $array);
}",
            ),
            // leaves a static method untouched
            (
                "<?php class A {
    public static function __set_state($array) { return new A(); }
}",
                "<?php class A {
    public static function __set_state($array) { return new A(); }
}",
            ),
            // leaves a method reading $this untouched
            (
                "<?php class A {
    public function __set_state($array) { return $this; }
}",
                "<?php class A {
    public function __set_state($array) { return $this; }
}",
            ),
            // leaves another method untouched
            (
                "<?php class A {
    public function setState($array) { return new A(); }
}",
                "<?php class A {
    public function setState($array) { return new A(); }
}",
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&SetStateToStatic::default(), source, expected);
        }
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php class A {\n    public function __set_state($array) { return new A(); }\n}";
        assert_rule(&SetStateToStatic::new(Some(Version::new(7, 4))), source, source);
    }
}
