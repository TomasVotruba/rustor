//! Documents which class a test double property holds: a property natively
//! typed `MockObject` (or `Stub`) whose `setUp()` assigns it
//! `$this->createMock(Foo::class)` gains `@var \...\MockObject&\Foo`.
//!
//! Beyond Rector the property must be a single non-static one no subclass can
//! write - private, or in a final class - that the class writes only in that
//! `setUp()` statement, with no used trait; a complex existing @var is kept.

use std::collections::HashMap;

use php_parser::ast::{Arena, Node, StmtClass};
use php_parser::visitor::nsresolver::resolved_name;

use super::docblock::{
    add_tags, count_tags, doc_comment, parse_tag_line, property_leading_token, property_leading_token_mut, update,
};
use super::nodeutil::{identifier_name, text};
use super::nodewalk::inspect_mut;
use super::phpunit::extends_test_case;
use super::propertywrite;

/// Which double the property is typed with.
pub struct Options {
    /// The native property type, e.g. `PHPUnit\Framework\MockObject\MockObject`.
    pub double_class: &'static str,
    /// The `setUp()` call creating the double, e.g. `createMock`.
    pub create_method: &'static str,
    /// Intersects a bare single-class @var tag with the double when no
    /// `setUp()` call names the class.
    pub var_tag_fallback: bool,
}

/// Documents the eligible properties of every test case under root.
pub fn apply<'a>(arena: &'a Arena, root: &mut Node<'a>, options: &Options) -> bool {
    let mut changed = false;
    inspect_mut(root, &mut |node| {
        if !matches!(node, Node::StmtClass(_)) {
            return true;
        }
        if matches!(node, Node::StmtClass(class) if extends_test_case(class)) {
            changed |= refactor_class(arena, node, options);
        }
        false
    });
    changed
}

fn refactor_class<'a>(arena: &'a Arena, class_node: &mut Node<'a>, options: &Options) -> bool {
    let Node::StmtClass(class) = &*class_node else {
        return false;
    };
    let created_classes = set_up_doubles(class, options.create_method);
    let writes = (!created_classes.is_empty()).then(|| propertywrite::collect(class_node));
    let is_final = has_modifier(class.modifiers.as_deref(), "final");
    let uses_trait = class
        .stmts
        .iter()
        .flatten()
        .any(|statement| matches!(statement, Node::StmtTraitUse(_)));

    let Node::StmtClass(class) = class_node else {
        return false;
    };
    let mut changed = false;
    for statement in class.stmts.iter_mut().flatten() {
        let Node::StmtPropertyList(list) = statement else {
            continue;
        };
        let props = list.props.as_deref().unwrap_or_default();
        if props.len() != 1 || has_modifier(list.modifiers.as_deref(), "static") {
            continue;
        }
        let resolved = list.r#type.as_ref().and_then(resolved_name);
        if !resolved.is_some_and(|resolved| trim_backslash(resolved).eq_ignore_ascii_case(options.double_class)) {
            continue;
        }
        let Node::StmtProperty(property) = &props[0] else {
            continue;
        };
        let name = variable_name(property.var.as_ref());
        let name = name.strip_prefix('$').unwrap_or(name);
        if name.is_empty() {
            continue;
        }
        let Some(carrier) = property_leading_token(list) else {
            continue;
        };
        let doc = doc_comment(Some(carrier));
        let mut lines: Vec<String> = doc.map_or_else(Vec::new, |(_, comment)| {
            comment.split('\n').map(str::to_string).collect()
        });
        let mut var_tag = None;
        if let Some((_, comment)) = doc {
            if count_tags(comment, "@var") > 1 {
                continue;
            }
            for (index, line) in lines.iter().enumerate() {
                if let Some(tag) = parse_tag_line(line)
                    && tag.name == "@var"
                {
                    var_tag = Some((index, tag.r#type));
                }
            }
        }
        if var_tag.as_ref().is_some_and(|(_, type_text)| {
            type_text.contains(&['&', '|', '(', ')', '<', '>', '{', '}', '[', ']', '?'][..])
        }) {
            continue;
        }

        let intersection = if let Some(created_class) = created_classes.get(name) {
            let sealed = has_modifier(list.modifiers.as_deref(), "private") || is_final;
            let written_once = writes
                .as_ref()
                .is_some_and(|writes| !writes.computed && writes.counts.get(name) == Some(&1));
            if !written_once || !sealed || uses_trait {
                continue;
            }
            format!("\\{}&\\{}", options.double_class, created_class)
        } else if options.var_tag_fallback
            && let Some((_, type_text)) = &var_tag
            && is_class_name(type_text)
        {
            format!("\\{}&{}", options.double_class, type_text)
        } else {
            continue;
        };

        let carrier = property_leading_token_mut(list);
        let (Some((var_line, type_text)), Some((doc_index, _))) = (var_tag, doc) else {
            changed |= add_tags(arena, carrier, &[format!("@var {intersection}")]);
            continue;
        };
        let line = &lines[var_line];
        let Some(tag_start) = line.find("@var") else {
            continue;
        };
        let type_start = tag_start + "@var".len();
        let Some(offset) = line[type_start..].find(&type_text) else {
            continue;
        };
        let type_start = type_start + offset;
        lines[var_line] = format!(
            "{}{}{}",
            &line[..type_start],
            intersection,
            &line[type_start + type_text.len()..]
        );
        if let Some(carrier) = carrier {
            update(arena, carrier, doc_index, &lines.join("\n"));
            changed = true;
        }
    }
    changed
}

/// Each property a top-level `setUp()` statement assigns a
/// `create_method(Foo::class)` double, mapped to the class it doubles.
fn set_up_doubles(class: &StmtClass<'_>, create_method: &str) -> HashMap<String, String> {
    let mut doubles = HashMap::new();
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        if !identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("setUp")) {
            continue;
        }
        let Some(Node::StmtStmtList(body)) = &method.stmt else {
            continue;
        };
        for body_statement in body.stmts.iter().flatten() {
            let Node::StmtExpression(expression) = body_statement else {
                continue;
            };
            let Some(Node::ExprAssign(assign)) = &expression.expr else {
                continue;
            };
            let Some(Node::ExprPropertyFetch(fetch)) = &assign.var else {
                continue;
            };
            if variable_name(fetch.var.as_ref()) != "$this" {
                continue;
            }
            let Some(property_name) = identifier_name(fetch.prop.as_ref()) else {
                continue;
            };
            match assign.expr.as_ref().and_then(|expr| created_class(expr, create_method)) {
                Some(doubled_class) => doubles.insert(property_name.to_string(), doubled_class),
                None => doubles.remove(property_name),
            };
        }
    }
    doubles
}

/// Foo from a `$this->create_method(Foo::class)` or
/// `self::create_method(Foo::class)` call.
fn created_class(expr: &Node<'_>, create_method: &str) -> Option<String> {
    let (method, arguments) = match expr {
        Node::ExprMethodCall(call) => (call.method.as_ref(), call.args.as_deref()),
        Node::ExprStaticCall(call) => (call.call.as_ref(), call.args.as_deref()),
        _ => return None,
    };
    if !identifier_name(method).is_some_and(|name| name.eq_ignore_ascii_case(create_method)) {
        return None;
    }
    let Some(Node::Argument(argument)) = arguments.unwrap_or_default().first() else {
        return None;
    };
    if argument.name.is_some() || argument.variadic_tkn.is_some() {
        return None;
    }
    let Some(Node::ExprClassConstFetch(fetch)) = &argument.expr else {
        return None;
    };
    if !identifier_name(fetch.r#const.as_ref()).is_some_and(|constant| constant.eq_ignore_ascii_case("class")) {
        return None;
    }
    let resolved = fetch.class.as_ref().and_then(resolved_name)?;
    if matches!(resolved.to_lowercase().as_str(), "self" | "static" | "parent") {
        return None;
    }
    Some(trim_backslash(resolved).to_string())
}

/// Whether a @var type is a single class name, not a keyword type or the
/// PHPUnit double itself.
fn is_class_name(type_text: &str) -> bool {
    if type_text.is_empty()
        || type_text.contains(&['&', '|', '(', ')', '<', '>', '{', '}', '[', ']', '?', '$', ' '][..])
    {
        return false;
    }
    let short_name = type_text.rsplit('\\').next().unwrap_or(type_text);
    if short_name == "Stub" || short_name == "MockObject" {
        return false;
    }
    !matches!(
        type_text.to_lowercase().as_str(),
        "int"
            | "integer"
            | "float"
            | "double"
            | "string"
            | "bool"
            | "boolean"
            | "true"
            | "false"
            | "null"
            | "array"
            | "iterable"
            | "callable"
            | "object"
            | "mixed"
            | "void"
            | "never"
            | "resource"
            | "scalar"
            | "self"
            | "static"
            | "parent"
            | "number"
            | "numeric"
    )
}

fn has_modifier(modifiers: Option<&[Node<'_>]>, name: &str) -> bool {
    modifiers.unwrap_or_default().iter().any(|modifier| {
        matches!(modifier, Node::Identifier(identifier) if text(identifier.value).eq_ignore_ascii_case(name))
    })
}

fn variable_name<'a>(node: Option<&Node<'a>>) -> &'a str {
    match node {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()).unwrap_or_default(),
        _ => "",
    }
}

fn trim_backslash(name: &str) -> &str {
    name.strip_prefix('\\').unwrap_or(name)
}

#[cfg(test)]
mod tests {
    use super::{Options, apply};
    use crate::testing::{print, with_root};

    const MOCK_OBJECT: Options = Options {
        double_class: "PHPUnit\\Framework\\MockObject\\MockObject",
        create_method: "createMock",
        var_tag_fallback: false,
    };

    fn assert_applied(source: &str, expected: &str) {
        let actual = with_root(source, |arena, root| {
            apply(arena, root, &MOCK_OBJECT);
            print(root)
        });
        assert_eq!(actual, expected);
    }

    #[test]
    fn adds_a_var_tag() {
        assert_applied(
            r"<?php

use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    private \PHPUnit\Framework\MockObject\MockObject $someServiceMock;

    protected function setUp(): void
    {
        $this->someServiceMock = $this->createMock(\stdClass::class);
    }
}",
            r"<?php

use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    /**
     * @var \PHPUnit\Framework\MockObject\MockObject&\stdClass
     */
    private \PHPUnit\Framework\MockObject\MockObject $someServiceMock;

    protected function setUp(): void
    {
        $this->someServiceMock = $this->createMock(\stdClass::class);
    }
}",
        );
    }

    #[test]
    fn overwrites_a_bare_var_tag() {
        assert_applied(
            r"<?php

use PHPUnit\Framework\TestCase;

final class OverwriteExistingVarTest extends TestCase
{
    /**
     * @var \PHPUnit\Framework\MockObject\MockObject
     */
    private \PHPUnit\Framework\MockObject\MockObject $someServiceMock;

    protected function setUp(): void
    {
        $this->someServiceMock = $this->createMock(\stdClass::class);
    }
}",
            r"<?php

use PHPUnit\Framework\TestCase;

final class OverwriteExistingVarTest extends TestCase
{
    /**
     * @var \PHPUnit\Framework\MockObject\MockObject&\stdClass
     */
    private \PHPUnit\Framework\MockObject\MockObject $someServiceMock;

    protected function setUp(): void
    {
        $this->someServiceMock = $this->createMock(\stdClass::class);
    }
}",
        );
    }
}
