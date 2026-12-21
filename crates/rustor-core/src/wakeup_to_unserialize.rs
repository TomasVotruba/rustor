//! Turns `__wakeup()`, deprecated in PHP 8.5, into `__unserialize(array $data): void`, its body
//! replaced by a loop restoring every serialized property that exists on the object - as Rector
//! does, the original `__wakeup()` body is dropped.

use php_parser::ast::{Arena, Node};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{self, indentation};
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

/// Renames a parameterless `__wakeup()` with a body, types it and replaces its
/// body with the property-restoring loop. Returns whether it changed the method.
fn convert<'a>(arena: &'a Arena, statement: &mut Node<'a>) -> bool {
    let method_indent = indentation(statement);
    let Node::StmtClassMethod(wakeup) = statement else {
        return false;
    };
    if !matches!(wakeup.stmt, Some(Node::StmtStmtList(_))) || wakeup.params.as_ref().is_some_and(|p| !p.is_empty()) {
        return false;
    }
    let Some(Node::ExprClosure(closure)) = snippet::parse_expression(arena, "function (array $data): void {}") else {
        return false;
    };
    let body_indent = format!("{method_indent}    ");
    let loop_source = "
|foreach ($data as $property => $value) {
|    if (property_exists($this, $property)) {
|        $this->{$property} = $value;
|    }
|}"
    .replace('|', &body_indent);
    let Some(statements) = snippet::parse_statements(arena, &loop_source) else {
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
    body.stmts = Some(statements);
    if let Some(close) = body.close_curly_bracket_tkn {
        let trivia = tokens::whitespace(arena, &format!("\n{method_indent}"));
        body.close_curly_bracket_tkn = Some(tokens::with_trivia(arena, close, trivia));
    }
    true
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
            if (property_exists($this, $property)) {
                $this->{$property} = $value;
            }
        }
    }
}",
        );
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
