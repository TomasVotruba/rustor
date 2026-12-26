//! Turns `__wakeup()`, deprecated in PHP 8.5, into `__unserialize(array $data): void`, a loop
//! restoring every serialized property that exists on the object put ahead of its body. A method that
//! calls another `__wakeup()` or returns a value is left alone.

use php_parser::ast::{Arena, Node};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::methodreturn::collect_returns;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{self, indentation, leading_token, set_leading_trivia};
use rustor_base::rule::internal::{snippet, tokens};

/// Turns `__wakeup()` into `__unserialize()`.
#[derive(Default)]
pub struct WakeupToUnserialize {
    php_version: Option<Version>,
}

impl WakeupToUnserialize {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        WakeupToUnserialize {
            php_version: Some(php_version),
        }
    }
}

impl Rule for WakeupToUnserialize {
    fn name(&self) -> &'static str {
        "wakeup-to-unserialize"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["__wakeup"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 5)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            let Some(statements) = class.stmts.as_mut() else {
                return true;
            };
            if statements.iter().any(|statement| is_method(statement, "__unserialize")) {
                return true;
            }
            if let Some(wakeup) = statements.iter_mut().find(|statement| is_method(statement, "__wakeup")) {
                changed |= convert(arena, wakeup);
            }
            true
        });
        changed
    }
}

/// Whether the statement is a method of the given name.
fn is_method(statement: &Node<'_>, name: &str) -> bool {
    let Node::StmtClassMethod(method) = statement else {
        return false;
    };
    matches!(&method.name, Some(Node::Identifier(identifier)) if text(identifier.value).eq_ignore_ascii_case(name))
}

/// Whether the body calls `parent::__wakeup()`, to be changed together with the parent, or returns a value, not
/// allowed in a void method.
fn must_stay(body: &Node<'_>) -> bool {
    let mut calls_wakeup = false;
    nodewalk::inspect(body, &mut |node| {
        if let Node::ExprStaticCall(call) = node {
            calls_wakeup |=
                identifier_name(call.call.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("__wakeup"));
        }
        !calls_wakeup
    });
    calls_wakeup || collect_returns(body).iter().any(|returned| returned.expr.is_some())
}

/// Renames a parameterless `__wakeup()` with a body, types it and puts the
/// property-restoring loop first. Returns whether it changed the method.
fn convert<'a>(arena: &'a Arena, statement: &mut Node<'a>) -> bool {
    let method_indent = indentation(statement);
    let Node::StmtClassMethod(wakeup) = statement else {
        return false;
    };
    if !matches!(wakeup.stmt, Some(Node::StmtStmtList(_))) || wakeup.params.as_ref().is_some_and(|p| !p.is_empty()) {
        return false;
    }
    if wakeup.stmt.as_ref().is_some_and(must_stay) {
        return false;
    }
    let Some(Node::ExprClosure(closure)) = snippet::parse_expression(arena, "function (array $data): void {}") else {
        return false;
    };
    let body_indent = format!("{method_indent}    ");
    let loop_source = "
|foreach ($data as $property => $value) {
|    $property = array_last(explode(\"\\x00\", $property));
|    if (property_exists($this, $property)) {
|        $this->{$property} = $value;
|    }
|}"
    .replace('|', &body_indent);
    let Some(mut statements) = snippet::parse_statements(arena, &loop_source) else {
        return false;
    };

    if let Some(Node::Identifier(name)) = wakeup.name.as_mut() {
        name.value = Some(arena.alloc_str("__unserialize").as_bytes());
        if let Some(identifier_tkn) = name.identifier_tkn {
            name.identifier_tkn = Some(tokens::with_value(arena, identifier_tkn, "__unserialize"));
        }
    }
    wakeup.params = closure.params.take();
    wakeup.separator_tkns = closure.separator_tkns.take();
    wakeup.colon_tkn = closure.colon_tkn;
    wakeup.return_type = closure.return_type.take();
    let Some(Node::StmtStmtList(body)) = wakeup.stmt.as_mut() else {
        return true;
    };
    for (index, mut statement) in body.stmts.take().into_iter().flatten().enumerate() {
        if index == 0 && is_on_same_line(leading_token(&statement)) {
            set_leading_trivia(
                arena,
                &mut statement,
                tokens::whitespace(arena, &format!("\n{body_indent}")),
            );
        }
        statements.push(statement);
    }
    body.stmts = Some(statements);
    if let Some(close) = body.close_curly_bracket_tkn
        && is_on_same_line(Some(close))
    {
        let trivia = tokens::whitespace(arena, &format!("\n{method_indent}"));
        body.close_curly_bracket_tkn = Some(tokens::with_trivia(arena, close, trivia));
    }
    true
}

/// Whether nothing but spaces parts the token from the one before.
fn is_on_same_line(token: Option<&Token<'_>>) -> bool {
    token.is_some_and(|token| {
        token
            .free_floating
            .unwrap_or_default()
            .iter()
            .all(|trivia| trivia.id == TokenId::T_WHITESPACE && !text(trivia.value).contains('\n'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn turns_wakeup_into_unserialize_restoring_the_properties() {
        assert_rule(
            &WakeupToUnserialize::with_version(Version::new(8, 5)),
            "<?php
class User {
    private $id;

    public function __wakeup() {
        $this->id = 1;
    }
}",
            "<?php
class User {
    private $id;

    public function __unserialize(array $data): void {
        foreach ($data as $property => $value) {
            $property = array_last(explode(\"\\x00\", $property));
            if (property_exists($this, $property)) {
                $this->{$property} = $value;
            }
        }
        $this->id = 1;
    }
}",
        );
    }

    #[test]
    fn keeps_the_comments_and_the_nested_returns_of_the_body() {
        assert_rule(
            &WakeupToUnserialize::with_version(Version::new(8, 5)),
            "<?php
class User {
    public function __wakeup() {
        // connect again
        $this->ids = array_map(function ($id) { return $id; }, $this->ids);
        if ($this->ids === []) {
            return;
        }
        $this->connect();
        // done
    }
}",
            "<?php
class User {
    public function __unserialize(array $data): void {
        foreach ($data as $property => $value) {
            $property = array_last(explode(\"\\x00\", $property));
            if (property_exists($this, $property)) {
                $this->{$property} = $value;
            }
        }
        // connect again
        $this->ids = array_map(function ($id) { return $id; }, $this->ids);
        if ($this->ids === []) {
            return;
        }
        $this->connect();
        // done
    }
}",
        );
    }

    #[test]
    fn breaks_a_body_on_one_line() {
        for (body, kept) in [("{}", ""), ("{ $this->connect(); }", "\n        $this->connect();")] {
            assert_rule(
                &WakeupToUnserialize::with_version(Version::new(8, 5)),
                &format!("<?php\nclass User {{\n    public function __wakeup() {body}\n}}"),
                &format!(
                    "<?php
class User {{
    public function __unserialize(array $data): void {{
        foreach ($data as $property => $value) {{
            $property = array_last(explode(\"\\x00\", $property));
            if (property_exists($this, $property)) {{
                $this->{{$property}} = $value;
            }}
        }}{kept}
    }}
}}"
                ),
            );
        }
    }

    #[test]
    fn skips_a_parent_call_and_a_returned_value() {
        for body in ["parent::__wakeup();", "return $this->id = 1;"] {
            let source = format!("<?php\nclass User {{\n    public function __wakeup() {{\n        {body}\n    }}\n}}");
            assert_rule(&WakeupToUnserialize::with_version(Version::new(8, 5)), &source, &source);
        }
    }

    #[test]
    fn keeps_a_class_that_already_declares_unserialize() {
        let source = "<?php
class User {
    public function __wakeup() {}
    public function __unserialize(array $data): void {}
}";
        assert_rule(&WakeupToUnserialize::with_version(Version::new(8, 5)), source, source);
    }

    #[test]
    fn skips_below_php_85() {
        let source = "<?php\nclass User {\n    public function __wakeup() {}\n}";
        assert_rule(&WakeupToUnserialize::with_version(Version::new(8, 4)), source, source);
    }
}
