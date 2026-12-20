//! Replaces `empty($values)` with `$values === []`, and `!empty($values)` with `$values !== []`, when `$values`
//! is provably a defined array: an empty array is the only array empty() accepts.
//!
//! empty() also quietly accepts an undefined variable or an uninitialized property where the comparison warns or
//! throws, so the operand must be one of: a typed `array` parameter nothing retypes, a local first assigned an
//! array literal and only written array literals since, a property fetch of a property that always holds an array
//! (see [`collect_array_properties`]), anything an `is_array()` check on the left of `&&` guards, a variable
//! returned or tested right after an `if (!is_array($values))` that returns or throws, or a local the flow pass
//! proves to hold an array on every path.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{
    ExprArray, ExprBinaryIdentical, ExprBinaryNotIdentical, IntoNode, Node, StmtClass, StmtPropertyList,
};
use php_parser::token::TokenId;
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;
use php_parser::visitor::walk::for_each_child;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::flow::{Atom, TypeMap};
use rustor_base::rule::internal::nativetype::{self, Kind};
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{
    comment_text, inspect, leading_token, replace, rewrite_statements, set_leading_trivia, token_comments, token_text,
};
use rustor_base::rule::internal::scope;
use rustor_base::rule::internal::{arrayvariable, docblock, funccall, precedence, propertyinit, sideeffect, tokens};

/// Replaces empty() on a provable array with a comparison to `[]`.
#[derive(Default)]
pub struct SimplifyEmptyCheckOnEmptyArray {
    php_version: Option<Version>,
    signatures: Option<Arc<Collector>>,
}

impl SimplifyEmptyCheckOnEmptyArray {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        SimplifyEmptyCheckOnEmptyArray {
            php_version: Some(php_version),
            signatures: None,
        }
    }

    /// Reads the properties of classes declared in other scanned files from their signatures.
    pub fn with_collector(php_version: Option<Version>, signatures: Arc<Collector>) -> Self {
        SimplifyEmptyCheckOnEmptyArray {
            php_version,
            signatures: Some(signatures),
        }
    }
}

impl Rule for SimplifyEmptyCheckOnEmptyArray {
    fn name(&self) -> &'static str {
        "simplify-empty-check-on-empty-array"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        // PHP 5.4 introduced the short `[]` array the rewrite compares against
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(5, 4)))
        {
            return false;
        }

        let guarded_checks = collect_guarded_checks(root);
        let types = context.types(root, self.signatures.as_deref());
        let rewrites = {
            let root: &Node<'a> = root;
            let collected = Collected {
                resolver: nativetype::Resolver::new(root),
                defined_reads: arrayvariable::defined_reads(root),
                array_properties: self.collect_array_properties(root, context),
                guarded_checks,
                types: &types,
            };
            let mut rewrites = HashMap::new();
            collect_rewrites(root, &collected, &mut rewrites);
            rewrites
        };
        if rewrites.is_empty() {
            return false;
        }

        let arena = context.arena;
        replace(root, &mut |node| {
            let (negated, wrap) = *rewrites.get(&address(node))?;
            let leading = leading_token(node).and_then(|token| token.free_floating);
            let empty_check = match node {
                Node::ExprEmpty(empty_check) => empty_check,
                Node::ExprBooleanNot(boolean_not) => match boolean_not.expr.as_mut() {
                    Some(Node::ExprEmpty(empty_check)) => empty_check,
                    _ => return None,
                },
                _ => return None,
            };
            let mut checked = empty_check.expr.take()?;
            set_leading_trivia(arena, &mut checked, leading);

            let space = || tokens::whitespace(arena, " ");
            let empty_array = ExprArray {
                open_bracket_tkn: Some(tokens::with_trivia(arena, tokens::char_token(arena, b'['), space())),
                close_bracket_tkn: Some(tokens::char_token(arena, b']')),
                ..Default::default()
            }
            .node(arena);
            let comparison = if negated {
                ExprBinaryNotIdentical {
                    left: Some(checked),
                    op_tkn: Some(tokens::with_trivia(
                        arena,
                        tokens::token(arena, TokenId::T_IS_NOT_IDENTICAL, "!=="),
                        space(),
                    )),
                    right: Some(empty_array),
                    ..Default::default()
                }
                .node(arena)
            } else {
                ExprBinaryIdentical {
                    left: Some(checked),
                    op_tkn: Some(tokens::with_trivia(
                        arena,
                        tokens::token(arena, TokenId::T_IS_IDENTICAL, "==="),
                        space(),
                    )),
                    right: Some(empty_array),
                    ..Default::default()
                }
                .node(arena)
            };
            Some(if wrap {
                precedence::wrap(arena, comparison)
            } else {
                comparison
            })
        });
        true
    }
}

/// What the decision pass reads.
struct Collected<'t, 'a> {
    resolver: nativetype::Resolver<'t, 'a>,
    defined_reads: HashSet<usize>,
    array_properties: HashSet<usize>,
    guarded_checks: HashSet<usize>,
    types: &'t TypeMap,
}

/// The key a node is identified by across the passes.
fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

/// Maps each empty() check, or its negation, to rewrite to whether it is negated and needs brackets.
fn collect_rewrites<'t, 'a>(
    parent: &'t Node<'a>,
    collected: &Collected<'t, 'a>,
    rewrites: &mut HashMap<usize, (bool, bool)>,
) {
    for_each_child(parent, &mut |node| {
        if let Some(rewrite) = decide(node, parent, collected) {
            rewrites.insert(address(node), rewrite);
        }
        collect_rewrites(node, collected, rewrites);
    });
}

fn decide<'a>(node: &Node<'a>, parent: &Node<'a>, collected: &Collected<'_, '_>) -> Option<(bool, bool)> {
    let (empty_check, negated) = match node {
        Node::ExprEmpty(empty_check) => (empty_check, false),
        Node::ExprBooleanNot(boolean_not) => match boolean_not.expr.as_ref() {
            Some(Node::ExprEmpty(empty_check)) => (empty_check, true),
            _ => return None,
        },
        _ => return None,
    };
    let checked = empty_check.expr.as_ref()?;
    let is_array = match checked {
        Node::ExprVariable(_) => {
            collected.defined_reads.contains(&address(checked))
                || collected.resolver.kind(checked) == Kind::Array
                || collected
                    .guarded_checks
                    .contains(&(std::ptr::from_ref(&empty_check.attributes) as usize))
                || collected
                    .types
                    .get_defined(checked)
                    .is_some_and(|known| known.is(&Atom::Array))
        }
        Node::ExprPropertyFetch(_) => collected.array_properties.contains(&address(checked)),
        _ => false,
    };
    if !is_array && !is_guarded_by_is_array(node, parent, checked) {
        return None;
    }
    // a comment inside the dropped empty() would be lost
    if comment_text(node) != token_comments(leading_token(node)) {
        return None;
    }
    Some((negated, precedence::needs_brackets(parent, precedence::EQUALITY)))
}

/// Matches `is_array($values) && empty($values)`: the right side of `&&` only runs once the left proved the same
/// plain fetch an array.
fn is_guarded_by_is_array<'a>(node: &Node<'a>, parent: &Node<'a>, checked: &Node<'_>) -> bool {
    let Node::ExprBinaryBooleanAnd(boolean_and) = parent else {
        return false;
    };
    if !boolean_and
        .right
        .as_ref()
        .is_some_and(|right| std::ptr::eq(right, node))
        || !sideeffect::free(checked)
    {
        return false;
    }
    let Some(guarded) = boolean_and
        .left
        .as_ref()
        .and_then(|left| funccall::named(left, "is_array", 1))
        .and_then(first_argument)
    else {
        return false;
    };
    token_text(guarded).trim() == token_text(checked).trim()
}

fn first_argument<'t, 'a>(call: &'t php_parser::ast::ExprFunctionCall<'a>) -> Option<&'t Node<'a>> {
    match call.args.as_deref()?.first()? {
        Node::Argument(argument) => argument.expr.as_ref(),
        _ => None,
    }
}

/// The `empty($values)` checks, by address, a return or an if condition makes as the statement right after
/// `if (!is_array($values))` whose body returns or throws: nothing runs in between that could retype $values.
fn collect_guarded_checks(root: &mut Node<'_>) -> HashSet<usize> {
    let mut checks = HashSet::new();
    rewrite_statements(root, &mut |statements| {
        for index in 1..statements.len() {
            let Some(guarded_name) = not_is_array_guard_name(&statements[index - 1]) else {
                continue;
            };
            let mut checked = match &statements[index] {
                Node::StmtReturn(statement) => statement.expr.as_ref(),
                Node::StmtIf(statement) => statement.cond.as_ref(),
                _ => None,
            };
            if let Some(Node::ExprBooleanNot(boolean_not)) = checked {
                checked = boolean_not.expr.as_ref();
            }
            let Some(Node::ExprEmpty(empty_check)) = checked else {
                continue;
            };
            if variable_name(empty_check.expr.as_ref()) == Some(guarded_name) {
                checks.insert(std::ptr::from_ref(&empty_check.attributes) as usize);
            }
        }
    });
    checks
}

/// Matches `if (!is_array($values)) { ... return; }` with no else branch and a body ending in a return or throw,
/// returning `$values`.
fn not_is_array_guard_name<'a>(statement: &Node<'a>) -> Option<&'a str> {
    let Node::StmtIf(if_statement) = statement else {
        return None;
    };
    if if_statement
        .else_if
        .as_ref()
        .is_some_and(|else_ifs| !else_ifs.is_empty())
        || if_statement.r#else.is_some()
    {
        return None;
    }
    let Some(Node::ExprBooleanNot(boolean_not)) = if_statement.cond.as_ref() else {
        return None;
    };
    let call = funccall::named(boolean_not.expr.as_ref()?, "is_array", 1)?;
    let name = variable_name(first_argument(call))?;
    if !exits(if_statement.stmt.as_ref()) {
        return None;
    }
    Some(name)
}

fn exits(statement: Option<&Node<'_>>) -> bool {
    let mut statement = statement;
    if let Some(Node::StmtStmtList(list)) = statement {
        let Some(last) = list.stmts.as_deref().and_then(<[Node<'_>]>::last) else {
            return false;
        };
        statement = Some(last);
    }
    match statement {
        Some(Node::StmtReturn(_) | Node::StmtThrow(_)) => true,
        Some(Node::StmtExpression(expression)) => matches!(expression.expr, Some(Node::ExprThrow(_))),
        _ => false,
    }
}

fn variable_name<'a>(expr: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = expr else {
        return None;
    };
    identifier_name(variable.name.as_ref())
}

impl SimplifyEmptyCheckOnEmptyArray {
    /// The property fetches, by address, `$this->name` or `$object->name` on an object of a proven class, of a
    /// property that always holds an array, as Rector reads it from the class reflection: one typed `array` and
    /// initialized from the start - by a default, by constructor promotion or by a first assignment in the
    /// constructor - or an untyped one documented as an array whose default and every assignment in its class are
    /// arrays. A class declared in another scanned file answers from its signature: a typed `array` with a
    /// default or promoted.
    fn collect_array_properties(&self, root: &Node<'_>, context: &FileContext<'_>) -> HashSet<usize> {
        collect_array_properties(root, context, self.signatures.as_deref())
    }
}

fn collect_array_properties(
    root: &Node<'_>,
    context: &FileContext<'_>,
    signatures: Option<&Collector>,
) -> HashSet<usize> {
    let mut classes = HashMap::new();
    inspect(root, &mut |node| {
        if let Node::StmtClass(class) = node
            && let Some(name) = resolved_name(node)
        {
            classes.insert(normalize_class_name(name), &**class);
        }
        true
    });
    let mut local_properties: HashMap<usize, HashSet<String>> = HashMap::new();

    let mut fetches = HashSet::new();
    let resolver = context.file_object_types(root);
    scope::walk(root, &mut |node, scope| {
        let Node::ExprPropertyFetch(fetch) = node else {
            return;
        };
        let Some(property_name) = identifier_name(fetch.prop.as_ref()) else {
            return;
        };
        let Some(class_names) = fetch.var.as_ref().and_then(|var| resolver.object_types(var, scope)) else {
            return;
        };
        if class_names.len() != 1 {
            return;
        }
        let class_name = normalize_class_name(&class_names[0]);
        if let Some(class) = classes.get(&class_name) {
            let names = local_properties
                .entry(std::ptr::from_ref(*class) as usize)
                .or_insert_with(|| array_properties(class));
            if names.contains(property_name) {
                fetches.insert(address(node));
            }
            return;
        }
        let Some(signatures) = signatures else {
            return;
        };
        let typed_array = signatures
            .property_type(&class_name, property_name, false)
            .is_some_and(|declared_type| declared_type.text == "array");
        if typed_array && signatures.property_initialized(&class_name, property_name) {
            fetches.insert(address(node));
        }
    });
    fetches
}

fn normalize_class_name(name: &str) -> String {
    name.strip_prefix('\\').unwrap_or(name).to_lowercase()
}

/// The names of the class's properties that always hold an array, dropping those an `unset()` in the class may
/// clear.
fn array_properties(class: &StmtClass<'_>) -> HashSet<String> {
    let mut names = initialized_array_properties(class);
    let unset = unset_properties(class);
    names.retain(|name| !unset.contains(name) && !unset.contains("*"));
    names
}

fn initialized_array_properties(class: &StmtClass<'_>) -> HashSet<String> {
    let mut names = HashSet::new();
    let constructor_assigned = propertyinit::assigned_first(class);
    for statement in class.stmts.iter().flatten() {
        match statement {
            Node::StmtPropertyList(member) => {
                if member.hooks.is_some() || propertyinit::has_modifier(member.modifiers.as_deref(), "static") {
                    continue;
                }
                let typed = is_array_type(member.r#type.as_ref());
                // untyped non-private properties can be written from outside the class
                if !typed
                    && (member.r#type.is_some()
                        || !propertyinit::has_modifier(member.modifiers.as_deref(), "private")
                        || !is_array_doc_type(&doc_var_type(member)))
                {
                    continue;
                }
                for property in member.props.iter().flatten() {
                    let Node::StmtProperty(property) = property else {
                        continue;
                    };
                    let Some(Node::ExprVariable(variable)) = property.var.as_ref() else {
                        continue;
                    };
                    let Some(name) = identifier_name(variable.name.as_ref()) else {
                        continue;
                    };
                    let name = name.strip_prefix('$').unwrap_or(name);
                    if typed && (property.expr.is_some() || constructor_assigned.contains(name)) {
                        names.insert(name.to_string());
                    }
                    if !typed && is_array_literal(property.expr.as_ref()) && only_arrays_assigned(class, name) {
                        names.insert(name.to_string());
                    }
                }
            }
            Node::StmtClassMethod(member) => {
                if !identifier_name(member.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("__construct")) {
                    continue;
                }
                for parameter in member.params.iter().flatten() {
                    let Node::Parameter(parameter) = parameter else {
                        continue;
                    };
                    if parameter.hooks.is_some()
                        || parameter
                            .modifiers
                            .as_ref()
                            .is_none_or(|modifiers| modifiers.is_empty())
                        || !is_array_type(parameter.r#type.as_ref())
                    {
                        continue;
                    }
                    if let Some(Node::ExprVariable(variable)) = parameter.var.as_ref()
                        && let Some(name) = identifier_name(variable.name.as_ref())
                    {
                        names.insert(name.strip_prefix('$').unwrap_or(name).to_string());
                    }
                }
            }
            _ => {}
        }
    }
    names
}

fn doc_var_type(property_list: &StmtPropertyList<'_>) -> String {
    match docblock::doc_comment(docblock::property_leading_token(property_list)) {
        Some((_, comment)) => docblock::parse(comment).var_type,
        None => String::new(),
    }
}

/// Whether a docblock type is an array in every member: `array`, `string[]`, `array<...>`, `list<...>`,
/// `array{...}` and the like.
fn is_array_doc_type(type_text: &str) -> bool {
    if type_text.is_empty() {
        return false;
    }
    docblock::type_members(type_text).iter().all(|member| {
        let bare = member
            .find(['<', '{'])
            .map_or(member.as_str(), |index| &member[..index]);
        member.ends_with("[]") || matches!(bare, "array" | "list" | "non-empty-array" | "non-empty-list")
    })
}

fn is_array_literal(expr: Option<&Node<'_>>) -> bool {
    matches!(expr, Some(Node::ExprArray(_)))
}

/// Whether every assignment to `$this->name` in the class stores an array literal or writes into the array by a
/// dim fetch, with no assignment to a property named dynamically that could be this one.
fn only_arrays_assigned(class: &StmtClass<'_>, name: &str) -> bool {
    let mut arrays = true;
    for statement in class.stmts.iter().flatten() {
        inspect(statement, &mut |node| {
            if !arrays {
                return false;
            }
            let Node::ExprAssign(assign) = node else {
                return true;
            };
            if let Some(Node::ExprArrayDimFetch(dim_fetch)) = assign.var.as_ref()
                && let Some(Node::ExprPropertyFetch(fetch)) = dim_fetch.var.as_ref()
                && is_this_variable(fetch.var.as_ref())
            {
                return true;
            }
            let Some(Node::ExprPropertyFetch(fetch)) = assign.var.as_ref() else {
                return true;
            };
            if !is_this_variable(fetch.var.as_ref()) {
                return true;
            }
            match identifier_name(fetch.prop.as_ref()) {
                Some(property_name) if property_name != name || is_array_literal(assign.expr.as_ref()) => {}
                _ => arrays = false,
            }
            arrays
        });
    }
    arrays
}

fn is_this_variable(node: Option<&Node<'_>>) -> bool {
    variable_name(node) == Some("$this")
}

fn is_array_type(type_node: Option<&Node<'_>>) -> bool {
    match type_node {
        Some(Node::Identifier(identifier)) => text(identifier.value).eq_ignore_ascii_case("array"),
        Some(Node::Name(name)) => match name.parts.as_deref() {
            Some([Node::NamePart(part)]) => text(part.value).eq_ignore_ascii_case("array"),
            _ => false,
        },
        _ => false,
    }
}

/// The property names an `unset()` anywhere in the class names, holding "*" when one unsets a property by a
/// dynamic name.
fn unset_properties(class: &StmtClass<'_>) -> HashSet<String> {
    let mut names = HashSet::new();
    for statement in class.stmts.iter().flatten() {
        inspect(statement, &mut |node| {
            let Node::StmtUnset(unset) = node else {
                return true;
            };
            for variable in unset.vars.iter().flatten() {
                let Node::ExprPropertyFetch(fetch) = variable else {
                    continue;
                };
                match identifier_name(fetch.prop.as_ref()) {
                    Some(name) => names.insert(name.to_string()),
                    None => names.insert("*".to_string()),
                };
            }
            true
        });
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&SimplifyEmptyCheckOnEmptyArray::new(), source, expected);
    }

    #[test]
    fn compares_a_typed_array_parameter() {
        check(
            "<?php\nfunction run(array $values) {\n    return empty($values);\n}",
            "<?php\nfunction run(array $values) {\n    return $values === [];\n}",
        );
    }

    #[test]
    fn compares_a_negated_check() {
        check(
            "<?php\nfunction run(array $values) {\n    return !empty($values);\n}",
            "<?php\nfunction run(array $values) {\n    return $values !== [];\n}",
        );
    }

    #[test]
    fn compares_a_local_array_literal() {
        check(
            "<?php\nfunction run() {\n    $values = [];\n    return empty($values);\n}",
            "<?php\nfunction run() {\n    $values = [];\n    return $values === [];\n}",
        );
    }

    #[test]
    fn compares_a_private_typed_property_with_a_default() {
        check(
            "<?php\nclass Some {\n    private array $items = [];\n    public function run() {\n        return empty($this->items);\n    }\n}",
            "<?php\nclass Some {\n    private array $items = [];\n    public function run() {\n        return $this->items === [];\n    }\n}",
        );
    }

    #[test]
    fn compares_a_promoted_private_array() {
        check(
            "<?php\nclass Some {\n    public function __construct(private array $items) {}\n    public function run() {\n        return empty($this->items);\n    }\n}",
            "<?php\nclass Some {\n    public function __construct(private array $items) {}\n    public function run() {\n        return $this->items === [];\n    }\n}",
        );
    }

    #[test]
    fn compares_behind_an_is_array_guard() {
        check(
            "<?php\nreturn is_array($values) && !empty($values);",
            "<?php\nreturn is_array($values) && $values !== [];",
        );
    }

    #[test]
    fn compares_after_an_early_return_is_array_guard() {
        check(
            "<?php\nfunction run(mixed $values) {\n    if (!is_array($values)) {\n        return false;\n    }\n\n    return empty($values);\n}",
            "<?php\nfunction run(mixed $values) {\n    if (!is_array($values)) {\n        return false;\n    }\n\n    return $values === [];\n}",
        );
    }

    #[test]
    fn keeps_a_check_not_right_after_the_guard() {
        check(
            "<?php\nfunction run($values) {\n    if (!is_array($values)) {\n        return false;\n    }\n    $values = null;\n    return empty($values);\n}",
            "<?php\nfunction run($values) {\n    if (!is_array($values)) {\n        return false;\n    }\n    $values = null;\n    return empty($values);\n}",
        );
    }

    #[test]
    fn keeps_a_check_after_a_guard_that_falls_through() {
        check(
            "<?php\nfunction run($values) {\n    if (!is_array($values)) {\n        echo 1;\n    }\n    return empty($values);\n}",
            "<?php\nfunction run($values) {\n    if (!is_array($values)) {\n        echo 1;\n    }\n    return empty($values);\n}",
        );
    }

    #[test]
    fn wraps_next_to_a_looser_operator() {
        check(
            "<?php\nfunction run(array $values) {\n    return empty($values) == $flag;\n}",
            "<?php\nfunction run(array $values) {\n    return ($values === []) == $flag;\n}",
        );
    }

    #[test]
    fn keeps_an_untyped_parameter() {
        check(
            "<?php\nfunction run($values) {\n    return empty($values);\n}",
            "<?php\nfunction run($values) {\n    return empty($values);\n}",
        );
    }

    #[test]
    fn keeps_a_possibly_undefined_local() {
        check(
            "<?php\nfunction run($flag) {\n    if ($flag) {\n        $values = [];\n    }\n    return empty($values);\n}",
            "<?php\nfunction run($flag) {\n    if ($flag) {\n        $values = [];\n    }\n    return empty($values);\n}",
        );
    }

    #[test]
    fn keeps_a_superglobal() {
        check(
            "<?php\nfunction run() {\n    return empty($_SESSION);\n}",
            "<?php\nfunction run() {\n    return empty($_SESSION);\n}",
        );
    }

    #[test]
    fn keeps_a_typed_property_without_a_default_maybe_uninitialized() {
        check(
            "<?php\nclass Some {\n    private array $items;\n    public function run() {\n        return empty($this->items);\n    }\n}",
            "<?php\nclass Some {\n    private array $items;\n    public function run() {\n        return empty($this->items);\n    }\n}",
        );
    }

    #[test]
    fn compares_a_typed_property_the_constructor_assigns_first() {
        check(
            "<?php\nclass Some {\n    private array $items;\n    public function __construct(array $items) {\n        $this->items = $items;\n    }\n    public function run() {\n        return empty($this->items);\n    }\n}",
            "<?php\nclass Some {\n    private array $items;\n    public function __construct(array $items) {\n        $this->items = $items;\n    }\n    public function run() {\n        return $this->items === [];\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_typed_property_the_constructor_assigns_after_a_call() {
        check(
            "<?php\nclass Some {\n    private array $items;\n    public function __construct(array $items) {\n        $this->run();\n        $this->items = $items;\n    }\n    public function run() {\n        return empty($this->items);\n    }\n}",
            "<?php\nclass Some {\n    private array $items;\n    public function __construct(array $items) {\n        $this->run();\n        $this->items = $items;\n    }\n    public function run() {\n        return empty($this->items);\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_property_the_class_unsets() {
        check(
            "<?php\nclass Some {\n    private array $items = [];\n    public function reset() {\n        unset($this->items);\n    }\n    public function run() {\n        return empty($this->items);\n    }\n}",
            "<?php\nclass Some {\n    private array $items = [];\n    public function reset() {\n        unset($this->items);\n    }\n    public function run() {\n        return empty($this->items);\n    }\n}",
        );
    }

    #[test]
    fn compares_a_public_typed_property_with_a_default() {
        check(
            "<?php\nclass Some {\n    public array $items = [];\n    public function run() {\n        return empty($this->items);\n    }\n}",
            "<?php\nclass Some {\n    public array $items = [];\n    public function run() {\n        return $this->items === [];\n    }\n}",
        );
    }

    #[test]
    fn compares_an_untyped_property_documented_as_an_array_and_only_assigned_arrays() {
        check(
            "<?php\nclass Some {\n    /** @var array */\n    private $items = [];\n    public function run() {\n        return empty($this->items);\n    }\n}",
            "<?php\nclass Some {\n    /** @var array */\n    private $items = [];\n    public function run() {\n        return $this->items === [];\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_public_untyped_property_documented_as_an_array() {
        check(
            "<?php\nfinal class SomeForm\n{\n    /** @var string[] */\n    public $items = [];\n\n    public function isEmpty(): bool\n    {\n        return empty($this->items);\n    }\n}",
            "<?php\nfinal class SomeForm\n{\n    /** @var string[] */\n    public $items = [];\n\n    public function isEmpty(): bool\n    {\n        return empty($this->items);\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_protected_untyped_property_documented_as_an_array() {
        check(
            "<?php\nfinal class SomeForm\n{\n    /** @var string[] */\n    protected $items = [];\n\n    public function isEmpty(): bool\n    {\n        return empty($this->items);\n    }\n}",
            "<?php\nfinal class SomeForm\n{\n    /** @var string[] */\n    protected $items = [];\n\n    public function isEmpty(): bool\n    {\n        return empty($this->items);\n    }\n}",
        );
    }

    #[test]
    fn keeps_an_untyped_property_also_assigned_null() {
        check(
            "<?php\nclass Some {\n    /** @var array */\n    private $items = [];\n    public function reset() {\n        $this->items = null;\n    }\n    public function run() {\n        return empty($this->items);\n    }\n}",
            "<?php\nclass Some {\n    /** @var array */\n    private $items = [];\n    public function reset() {\n        $this->items = null;\n    }\n    public function run() {\n        return empty($this->items);\n    }\n}",
        );
    }

    #[test]
    fn keeps_an_untyped_property_without_an_array_docblock() {
        check(
            "<?php\nclass Some {\n    private $items = [];\n    public function run() {\n        return empty($this->items);\n    }\n}",
            "<?php\nclass Some {\n    private $items = [];\n    public function run() {\n        return empty($this->items);\n    }\n}",
        );
    }

    #[test]
    fn compares_a_read_inside_a_closure() {
        check(
            "<?php\nclass Some {\n    private array $items = [];\n    public function run() {\n        return function () { return empty($this->items); };\n    }\n}",
            "<?php\nclass Some {\n    private array $items = [];\n    public function run() {\n        return function () { return $this->items === []; };\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_comment_inside() {
        check(
            "<?php\nfunction run(array $values) {\n    return empty(/* list */ $values);\n}",
            "<?php\nfunction run(array $values) {\n    return empty(/* list */ $values);\n}",
        );
    }

    #[test]
    fn compares_a_local_written_by_a_call() {
        check(
            "<?php\nfunction run($data) {\n    $values = array_filter((array) $data);\n    return empty($values);\n}",
            "<?php\nfunction run($data) {\n    $values = array_filter((array) $data);\n    return $values === [];\n}",
        );
    }

    #[test]
    fn keeps_a_local_a_call_writes_on_one_path() {
        let source = "<?php\nfunction run($flag) {\n    if ($flag) {\n        $values = explode(',', 'a,b');\n    }\n    return empty($values);\n}";
        check(source, source);
    }
}
