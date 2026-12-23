//! Initializes a variable with `[]` instead of `""` when it is only ever
//! appended to: `$items = ""; $items[] = 1;`. Since PHP 7.1 the append throws
//! on a string. Nothing in the body may read or write the variable any other
//! way. An untyped property declared `""` that its class only appends to is
//! initialized with `[]` too.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Arena, ExprArray, ExprVariable, IntoNode, Node, StmtClass};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{self, leading_token, token_text};
use rustor_base::rule::internal::tokens;

/// The calls that read or write local variables by name.
const SCOPE_FUNCTIONS: &[&str] = &["extract", "compact", "get_defined_vars", "parse_str"];

/// Replaces `$items = ""` with `$items = []` for an append-only variable.
#[derive(Default)]
pub struct EmptyStringToArrayForAppend {
    pub php_version: Option<Version>,
}

impl EmptyStringToArrayForAppend {
    pub fn new(php_version: Option<Version>) -> Self {
        EmptyStringToArrayForAppend { php_version }
    }
}

impl Rule for EmptyStringToArrayForAppend {
    fn name(&self) -> &'static str {
        "empty-string-to-array-for-append"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["''", "\"\""]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 1)))
        {
            return false;
        }
        let mut targets = HashSet::new();
        nodewalk::inspect(root, &mut |node| {
            match node {
                Node::StmtFunction(function) => rewrite_scope(
                    function.params.as_deref().unwrap_or_default(),
                    &[],
                    function.stmts.as_deref().unwrap_or_default(),
                    &mut targets,
                ),
                Node::StmtClassMethod(method) => {
                    if let Some(Node::StmtStmtList(list)) = &method.stmt {
                        rewrite_scope(
                            method.params.as_deref().unwrap_or_default(),
                            &[],
                            list.stmts.as_deref().unwrap_or_default(),
                            &mut targets,
                        );
                    }
                }
                Node::ExprClosure(closure) => rewrite_scope(
                    closure.params.as_deref().unwrap_or_default(),
                    closure.uses.as_deref().unwrap_or_default(),
                    closure.stmts.as_deref().unwrap_or_default(),
                    &mut targets,
                ),
                Node::StmtClass(class) => rewrite_properties(class, &mut targets),
                _ => {}
            }
            true
        });
        if targets.is_empty() {
            return false;
        }

        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let slot = match node {
                Node::ExprAssign(assign) if targets.contains(&address(&**assign)) => &mut assign.expr,
                Node::StmtProperty(property) if targets.contains(&address(&**property)) => &mut property.expr,
                _ => return true,
            };
            if let Some(replaced) = slot.as_ref() {
                *slot = Some(empty_array(arena, replaced));
                changed = true;
            }
            true
        });
        changed
    }
}

fn address<T>(node: &T) -> usize {
    node as *const T as usize
}

/// The identity of a node: the address of the struct it wraps, shared by
/// every walk over the tree.
fn node_key(node: &Node<'_>) -> usize {
    match node {
        Node::ExprVariable(variable) => address(&**variable),
        Node::ExprPropertyFetch(fetch) => address(&**fetch),
        Node::ExprNullsafePropertyFetch(fetch) => address(&**fetch),
        Node::ExprStaticPropertyFetch(fetch) => address(&**fetch),
        _ => 0,
    }
}

/// Collects each untyped property declared `""` that the class only ever
/// appends to, as `$this->items[] = ...` or `self::$items[] = ...`.
fn rewrite_properties(class: &StmtClass<'_>, targets: &mut HashSet<usize>) {
    let mut candidates = HashMap::new();
    for statement in class.stmts.iter().flatten() {
        let Node::StmtPropertyList(list) = statement else {
            continue;
        };
        if list.r#type.is_some() {
            continue;
        }
        for property in list.props.iter().flatten() {
            let Node::StmtProperty(property) = property else {
                continue;
            };
            if !property.expr.as_ref().is_some_and(is_empty_string) {
                continue;
            }
            if let Some(name) = property.var.as_ref().and_then(property_variable_name) {
                candidates.insert(name.to_string(), address(&**property));
            }
        }
    }
    if candidates.is_empty() {
        return;
    }

    let class_name = match &class.name {
        Some(Node::Identifier(identifier)) => text(identifier.value),
        _ => "",
    };
    let mut appends = HashSet::new();
    let mut appended = HashSet::new();
    inspect_class_body(class, &mut |node| {
        let Node::ExprAssign(assign) = node else {
            return;
        };
        let Some(Node::ExprArrayDimFetch(dim_fetch)) = &assign.var else {
            return;
        };
        if dim_fetch.dim.is_some() {
            return;
        }
        if let Some(var) = &dim_fetch.var
            && let Some(name) = own_property_name(var, class_name)
        {
            appends.insert(node_key(var));
            appended.insert(name.to_string());
        }
    });
    inspect_class_body(class, &mut |node| {
        if !matches!(
            node,
            Node::ExprPropertyFetch(_) | Node::ExprNullsafePropertyFetch(_) | Node::ExprStaticPropertyFetch(_)
        ) {
            return;
        }
        let Some(name) = own_property_name(node, class_name) else {
            // a computed name may reach any property
            if dynamic_name(node) {
                candidates.clear();
            }
            return;
        };
        if !appends.contains(&node_key(node)) {
            candidates.remove(name);
        }
    });

    for (name, property) in candidates {
        if appended.contains(&name) {
            targets.insert(property);
        }
    }
}

/// Visits the nodes of a class body, leaving out nested classes, whose `$this`
/// and `self` are another class.
fn inspect_class_body<'a>(class: &StmtClass<'a>, visit: &mut dyn FnMut(&Node<'a>)) {
    for statement in class.stmts.iter().flatten() {
        nodewalk::inspect(statement, &mut |node| {
            if matches!(node, Node::StmtClass(_)) {
                return false;
            }
            visit(node);
            true
        });
    }
}

/// The property of the class a fetch reads: `$this->name`, `self::$name`,
/// `static::$name` or `ClassName::$name`.
fn own_property_name<'a>(node: &Node<'a>, class_name: &str) -> Option<&'a str> {
    match node {
        Node::ExprPropertyFetch(fetch) => {
            if !is_this_variable(fetch.var.as_ref()) {
                return None;
            }
            match &fetch.prop {
                Some(Node::Identifier(identifier)) => Some(text(identifier.value)),
                _ => None,
            }
        }
        Node::ExprNullsafePropertyFetch(fetch) => {
            if !is_this_variable(fetch.var.as_ref()) {
                return None;
            }
            match &fetch.prop {
                Some(Node::Identifier(identifier)) => Some(text(identifier.value)),
                _ => None,
            }
        }
        Node::ExprStaticPropertyFetch(fetch) => {
            let class = fetch.class.as_ref().map(token_text).unwrap_or_default();
            let class = class.trim().to_lowercase();
            if class != "self"
                && class != "static"
                && (class_name.is_empty() || !class.eq_ignore_ascii_case(class_name))
            {
                return None;
            }
            fetch.prop.as_ref().and_then(property_variable_name)
        }
        _ => None,
    }
}

/// Whether a property fetch's name is computed.
fn dynamic_name(node: &Node<'_>) -> bool {
    match node {
        Node::ExprPropertyFetch(fetch) => !matches!(fetch.prop, Some(Node::Identifier(_))),
        Node::ExprNullsafePropertyFetch(fetch) => !matches!(fetch.prop, Some(Node::Identifier(_))),
        Node::ExprStaticPropertyFetch(fetch) => fetch.prop.as_ref().and_then(property_variable_name).is_none(),
        _ => false,
    }
}

fn is_this_variable(node: Option<&Node<'_>>) -> bool {
    node.and_then(property_variable_name) == Some("this")
}

/// Reads `$name` as name.
fn property_variable_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    let Node::ExprVariable(variable) = node else {
        return None;
    };
    let Some(Node::Identifier(identifier)) = &variable.name else {
        return None;
    };
    let name = text(identifier.value);
    Some(name.strip_prefix('$').unwrap_or(name))
}

/// How a variable is mentioned within one body.
#[derive(Default)]
struct VariableUse {
    empty_assigns: std::vec::Vec<usize>,
    appends: usize,
    other: bool,
}

/// Collects the empty-string assignments of every append-only variable of one
/// body.
fn rewrite_scope<'t, 'a>(
    params: &'t [Node<'a>],
    uses: &'t [Node<'a>],
    statements: &'t [Node<'a>],
    targets: &mut HashSet<usize>,
) {
    let mut empty_assign_variables: HashMap<usize, usize> = HashMap::new();
    let mut append_variables = HashSet::new();
    let mut copy_variables = HashSet::new();
    let mut copies: std::vec::Vec<(String, String)> = std::vec::Vec::new();
    let mut mentions: std::vec::Vec<&'t ExprVariable<'a>> = std::vec::Vec::new();
    let mut dynamic = false;

    let mut visit = |node: &'t Node<'a>| -> bool {
        match node {
            Node::StmtFunction(_)
            | Node::StmtClass(_)
            | Node::StmtTrait(_)
            | Node::StmtInterface(_)
            | Node::StmtEnum(_) => {
                return false;
            }
            Node::ExprClosure(closure) => {
                for closure_use in closure.uses.iter().flatten() {
                    nodewalk::inspect(closure_use, &mut |child| {
                        if let Node::ExprVariable(variable) = child {
                            mentions.push(&**variable);
                        }
                        true
                    });
                }
                return false;
            }
            Node::ExprEval(_)
            | Node::ExprInclude(_)
            | Node::ExprIncludeOnce(_)
            | Node::ExprRequire(_)
            | Node::ExprRequireOnce(_) => dynamic = true,
            Node::ExprFunctionCall(call) => {
                if let Some(part) = funccall::single_name_part(call.function.as_ref())
                    && SCOPE_FUNCTIONS
                        .iter()
                        .any(|name| text(part.value).eq_ignore_ascii_case(name))
                {
                    dynamic = true;
                }
            }
            Node::StmtExpression(statement) => {
                if let Some(Node::ExprAssign(assign)) = &statement.expr
                    && let Some(Node::ExprVariable(variable)) = &assign.var
                {
                    if assign.expr.as_ref().is_some_and(is_empty_string) {
                        empty_assign_variables.insert(address(&**variable), address(&**assign));
                    }
                    // `$target = $source;` as a whole statement hands the value on unread
                    if let Some(Node::ExprVariable(source)) = &assign.expr
                        && let (Some(Node::Identifier(target_name)), Some(Node::Identifier(source_name))) =
                            (&variable.name, &source.name)
                    {
                        copy_variables.insert(address(&**variable));
                        copy_variables.insert(address(&**source));
                        copies.push((text(target_name.value).to_string(), text(source_name.value).to_string()));
                    }
                }
            }
            Node::ExprAssign(assign) => {
                if let Some(Node::ExprArrayDimFetch(dim_fetch)) = &assign.var
                    && dim_fetch.dim.is_none()
                    && let Some(Node::ExprVariable(variable)) = &dim_fetch.var
                {
                    append_variables.insert(address(&**variable));
                }
            }
            Node::ExprVariable(variable) => {
                if !matches!(variable.name, Some(Node::Identifier(_))) {
                    dynamic = true;
                }
                mentions.push(&**variable);
            }
            _ => {}
        }
        true
    };
    for node in params.iter().chain(uses).chain(statements) {
        nodewalk::inspect(node, &mut visit);
    }
    if dynamic {
        return;
    }

    let mut uses_by_name: HashMap<&str, VariableUse> = HashMap::new();
    for variable in mentions {
        let Some(Node::Identifier(name)) = &variable.name else {
            continue;
        };
        let use_entry = uses_by_name.entry(text(name.value)).or_default();
        let key = address(variable);
        if let Some(assign) = empty_assign_variables.get(&key) {
            use_entry.empty_assigns.push(*assign);
        } else if append_variables.contains(&key) {
            use_entry.appends += 1;
        } else if !copy_variables.contains(&key) {
            use_entry.other = true;
        }
    }

    // a copy is only unobserved while both ends stay append-only
    if let Some(this) = uses_by_name.get_mut("$this") {
        this.other = true;
    }
    let mut changed = true;
    while changed {
        changed = false;
        for (target, source) in &copies {
            let target_other = uses_by_name.get(target.as_str()).is_some_and(|entry| entry.other);
            let source_other = uses_by_name.get(source.as_str()).is_some_and(|entry| entry.other);
            if target_other != source_other {
                for name in [target, source] {
                    if let Some(entry) = uses_by_name.get_mut(name.as_str()) {
                        entry.other = true;
                    }
                }
                changed = true;
            }
        }
    }

    for entry in uses_by_name.values() {
        if entry.other || entry.appends == 0 || entry.empty_assigns.is_empty() {
            continue;
        }
        targets.extend(entry.empty_assigns.iter().copied());
    }
}

/// Whether an expression is an empty string literal.
fn is_empty_string(expr: &Node<'_>) -> bool {
    let Node::ScalarString(literal) = expr else {
        return false;
    };
    matches!(text(literal.value), "''" | "\"\"")
}

/// Builds `[]` carrying the leading trivia of the string it replaces.
fn empty_array<'a>(arena: &'a Arena, replaced: &Node<'a>) -> Node<'a> {
    let trivia = leading_token(replaced).and_then(|leading| leading.free_floating);
    ExprArray {
        open_bracket_tkn: Some(tokens::with_trivia(arena, tokens::char_token(arena, b'['), trivia)),
        close_bracket_tkn: Some(tokens::char_token(arena, b']')),
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use super::EmptyStringToArrayForAppend;
    use php_parser::version::Version;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&EmptyStringToArrayForAppend::default(), source, expected);
    }

    #[test]
    fn skips_old_version() {
        let source = r"<?php function run() { $items = ''; $items[] = 1; }";
        assert_rule(
            &EmptyStringToArrayForAppend::new(Some(Version::new(7, 0))),
            source,
            source,
        );
    }

    #[test]
    fn initializes_an_append_only_variable_with_an_array() {
        check(
            r#"<?php function run() { $items = ''; $items[] = 1; }"#,
            r#"<?php function run() { $items = []; $items[] = 1; }"#,
        );
    }

    #[test]
    fn rewrites_appends_inside_a_loop() {
        check(
            r#"<?php class Foo { public function run($rows) { $items = ""; foreach ($rows as $row) { $items[] = $row; } } }"#,
            r#"<?php class Foo { public function run($rows) { $items = []; foreach ($rows as $row) { $items[] = $row; } } }"#,
        );
    }

    #[test]
    fn rewrites_inside_a_closure_body() {
        check(
            r#"<?php $run = function () { $items = ''; $items[] = 1; };"#,
            r#"<?php $run = function () { $items = []; $items[] = 1; };"#,
        );
    }

    #[test]
    fn keeps_a_variable_that_is_read() {
        let source = r#"<?php function run() { $items = ''; $items[] = 1; return $items; }"#;
        check(source, source);
    }

    #[test]
    fn rewrites_a_variable_copied_into_another_append_only_variable() {
        check(
            r#"<?php function run() { $items = ''; $items[] = 1; $copy = $items; $items = ''; $copy = $items; $copy[] = 1; }"#,
            r#"<?php function run() { $items = []; $items[] = 1; $copy = $items; $items = []; $copy = $items; $copy[] = 1; }"#,
        );
    }

    #[test]
    fn keeps_a_variable_copied_into_a_variable_that_is_read() {
        let source = r#"<?php function run() { $items = ''; $items[] = 1; $copy = $items; echo $copy; }"#;
        check(source, source);
    }

    #[test]
    fn keeps_a_variable_reassigned_a_string() {
        let source = r#"<?php function run() { $items = ''; $items[] = 1; $items = 'x'; }"#;
        check(source, source);
    }

    #[test]
    fn keeps_a_variable_written_at_a_key() {
        let source = r#"<?php function run() { $items = ''; $items[1] = 1; }"#;
        check(source, source);
    }

    #[test]
    fn keeps_a_variable_never_appended_to() {
        let source = r#"<?php function run() { $items = ''; }"#;
        check(source, source);
    }

    #[test]
    fn keeps_a_parameter() {
        let source = r#"<?php function run(&$items) { $items = ''; $items[] = 1; }"#;
        check(source, source);
    }

    #[test]
    fn keeps_a_variable_a_closure_captures() {
        let source = r#"<?php function run() { $items = ''; $items[] = 1; return function () use ($items) {}; }"#;
        check(source, source);
    }

    #[test]
    fn keeps_a_body_calling_compact() {
        let source = r#"<?php function run() { $items = ''; $items[] = 1; return compact('items'); }"#;
        check(source, source);
    }

    #[test]
    fn keeps_a_body_with_a_variable_variable() {
        let source = r#"<?php function run($name) { $items = ''; $items[] = 1; return $$name; }"#;
        check(source, source);
    }

    #[test]
    fn keeps_code_outside_a_function() {
        let source = r#"<?php $items = ''; $items[] = 1;"#;
        check(source, source);
    }

    #[test]
    fn keeps_an_assignment_nested_in_an_expression() {
        let source = r#"<?php function run() { foo($items = ''); $items[] = 1; }"#;
        check(source, source);
    }

    #[test]
    fn initializes_an_append_only_property() {
        check(
            r#"<?php class Box { public $items = ''; static $shared = ''; function run() { $this->items[] = 1; self::$shared[] = 2; } }"#,
            r#"<?php class Box { public $items = []; static $shared = []; function run() { $this->items[] = 1; self::$shared[] = 2; } }"#,
        );
    }

    #[test]
    fn keeps_a_property_the_class_also_reads_or_keys() {
        let source = r#"<?php class Box { public $items = ''; public $keyed = ''; function run() { $this->items[] = 1; echo $this->items; $this->keyed['a'] = 1; } }"#;
        check(source, source);
    }

    #[test]
    fn keeps_a_typed_property_and_one_behind_a_computed_name() {
        let source = r#"<?php class Box { public string $typed = ''; public $items = ''; function run($name) { $this->typed[] = 1; $this->items[] = 1; $this->$name = 1; } }"#;
        check(source, source);
    }
}
