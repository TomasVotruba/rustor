//! Turns `!empty($items) ? $items[0] : $default` into `$items[0] ?? $default`
//! (requires PHP 7.0+). `$items` must provably hold an array: a `$this->name`
//! read of a property its class declares typed `array`, outside closures and in
//! a class without `__get`/`__isset`, or a variable the native type resolver
//! proves an array. The fetched expression must be free of side effects.

use std::collections::HashSet;

use php_parser::ast::{ExprBinaryCoalesce, IntoNode, Node, StmtClass};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nativetype::{Kind, LazyResolver};
use rustor_base::rule::internal::nodeutil::node_id;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::{nodewalk, sideeffect, tokens};

/// Replaces a not-empty ternary reading an array element with `??`.
#[derive(Default)]
pub struct TernaryEmptyArrayDimFetchToCoalesce {
    php_version: Option<Version>,
}

impl TernaryEmptyArrayDimFetchToCoalesce {
    pub fn with_version(php_version: Option<Version>) -> Self {
        TernaryEmptyArrayDimFetchToCoalesce { php_version }
    }
}

impl Rule for TernaryEmptyArrayDimFetchToCoalesce {
    fn name(&self) -> &'static str {
        "ternary-empty-array-dim-fetch-to-coalesce"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let ternaries = coalescible_ternaries(root, context);
        if ternaries.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        nodewalk::replace(root, &mut |node| {
            if !ternaries.contains(&node_id(node)) {
                return None;
            }
            let trivia = nodewalk::leading_token(node).and_then(|leading| leading.free_floating);
            let Node::ExprTernary(ternary) = node else {
                return None;
            };
            let mut dim_fetch = ternary.if_true.take()?;
            changed = true;
            nodewalk::set_leading_trivia(arena, &mut dim_fetch, trivia);
            Some(
                ExprBinaryCoalesce {
                    left: Some(dim_fetch),
                    op_tkn: Some(tokens::with_trivia(
                        arena,
                        tokens::token(arena, TokenId::T_COALESCE, "??"),
                        tokens::whitespace(arena, " "),
                    )),
                    right: ternary.if_false.take(),
                    ..Default::default()
                }
                .node(arena),
            )
        });
        changed
    }
}

/// The ternaries, by address, that collapse to `??`.
fn coalescible_ternaries<'a>(root: &Node<'a>, context: &FileContext<'a>) -> HashSet<usize> {
    let resolver = LazyResolver::cached(root, context);
    let array_fetches = collect_array_property_fetches(root);
    let is_array = |expr: &Node<'_>| match expr {
        Node::ExprPropertyFetch(_) => array_fetches.contains(&node_id(expr)),
        _ => resolver.kind(expr) == Kind::Array,
    };
    let mut found = HashSet::new();
    nodewalk::inspect(root, &mut |node| {
        if is_coalescible(node, &is_array) {
            found.insert(node_id(node));
        }
        true
    });
    found
}

fn is_coalescible(node: &Node<'_>, is_array: &dyn Fn(&Node<'_>) -> bool) -> bool {
    let Node::ExprTernary(ternary) = node else {
        return false;
    };
    let Some(Node::ExprBooleanNot(boolean_not)) = &ternary.cond else {
        return false;
    };
    let Some(Node::ExprEmpty(empty_check)) = &boolean_not.expr else {
        return false;
    };
    let Some(Node::ExprArrayDimFetch(dim_fetch)) = &ternary.if_true else {
        return false;
    };
    if dim_fetch.dim.is_none() || matches!(ternary.if_false, Some(Node::ExprTernary(_))) {
        return false;
    }
    let (Some(checked), Some(fetched)) = (empty_check.expr.as_ref(), dim_fetch.var.as_ref()) else {
        return false;
    };
    if !same_expr(checked, fetched) || !sideeffect::free(checked) || !is_array(checked) {
        return false;
    }
    // a comment in the dropped condition would be lost
    let leading = nodewalk::leading_token(node);
    ternary
        .cond
        .as_ref()
        .is_some_and(|cond| nodewalk::comment_text(cond) == nodewalk::token_comments(leading))
        && nodewalk::token_comments(ternary.question_tkn).is_empty()
        && nodewalk::token_comments(ternary.colon_tkn).is_empty()
}

/// Compares two expressions by their source, ignoring the whitespace before them.
fn same_expr(first: &Node<'_>, second: &Node<'_>) -> bool {
    nodewalk::token_text(first).trim() == nodewalk::token_text(second).trim()
}

/// The `$this->name` reads, by address, outside closures and nested classes, of
/// properties their class declares typed `array`.
fn collect_array_property_fetches(root: &Node<'_>) -> HashSet<usize> {
    let mut fetches = HashSet::new();
    nodewalk::inspect(root, &mut |node| {
        let Node::StmtClass(class) = node else {
            return true;
        };
        let Some(names) = array_property_names(class) else {
            return true;
        };
        if names.is_empty() {
            return true;
        }
        for statement in class.stmts.iter().flatten() {
            let Node::StmtClassMethod(method) = statement else {
                continue;
            };
            let Some(body) = &method.stmt else {
                continue;
            };
            nodewalk::inspect(body, &mut |inner| match inner {
                Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtClass(_) | Node::StmtFunction(_) => false,
                Node::ExprPropertyFetch(fetch) => {
                    if let Some(property_name) = identifier_name(fetch.prop.as_ref())
                        && is_this(fetch.var.as_ref())
                        && names.contains(property_name)
                    {
                        fetches.insert(node_id(inner));
                    }
                    true
                }
                _ => true,
            });
        }
        true
    });
    fetches
}

/// The names, without `$`, of the hookless properties the class declares - or
/// promotes - typed `array`. A class with `__get` or `__isset` may answer for an
/// unset property, so it reports none.
fn array_property_names(class: &StmtClass<'_>) -> Option<HashSet<String>> {
    let mut names = HashSet::new();
    for statement in class.stmts.iter().flatten() {
        match statement {
            Node::StmtPropertyList(member) => {
                if member.hooks.is_some() || !member.r#type.as_ref().is_some_and(is_array_type) {
                    continue;
                }
                for property in member.props.iter().flatten() {
                    if let Node::StmtProperty(property) = property {
                        add_variable_name(property.var.as_ref(), &mut names);
                    }
                }
            }
            Node::StmtClassMethod(member) => {
                let name = identifier_name(member.name.as_ref()).unwrap_or_default().to_lowercase();
                match name.as_str() {
                    "__get" | "__isset" => return None,
                    "__construct" => {
                        for parameter in member.params.iter().flatten() {
                            if let Node::Parameter(parameter) = parameter
                                && parameter
                                    .modifiers
                                    .as_ref()
                                    .is_some_and(|modifiers| !modifiers.is_empty())
                                && parameter.hooks.is_none()
                                && parameter.r#type.as_ref().is_some_and(is_array_type)
                            {
                                add_variable_name(parameter.var.as_ref(), &mut names);
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    Some(names)
}

fn add_variable_name(node: Option<&Node<'_>>, names: &mut HashSet<String>) {
    if let Some(Node::ExprVariable(variable)) = node
        && let Some(name) = identifier_name(variable.name.as_ref())
    {
        names.insert(name.strip_prefix('$').unwrap_or(name).to_string());
    }
}

fn is_array_type(type_node: &Node<'_>) -> bool {
    match type_node {
        Node::Identifier(identifier) => text(identifier.value).eq_ignore_ascii_case("array"),
        Node::Name(name) => {
            matches!(name.parts.as_deref(), Some([Node::NamePart(part)]) if text(part.value).eq_ignore_ascii_case("array"))
        }
        _ => false,
    }
}

fn is_this(expr: Option<&Node<'_>>) -> bool {
    matches!(expr, Some(Node::ExprVariable(variable)) if identifier_name(variable.name.as_ref()) == Some("$this"))
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::TernaryEmptyArrayDimFetchToCoalesce;
    use rustor_base::testing::assert_rule;

    fn assert(source: &str, expected: &str) {
        assert_rule(
            &TernaryEmptyArrayDimFetchToCoalesce::with_version(Some(Version::new(8, 0))),
            source,
            expected,
        );
    }

    #[test]
    fn replaces_the_ternary_on_an_array_property() {
        assert(
            "<?php\nfinal class Foo { private array $items = []; public function run() { return ! empty($this->items) ? $this->items[0] : 'default'; } }",
            "<?php\nfinal class Foo { private array $items = []; public function run() { return $this->items[0] ?? 'default'; } }",
        );
    }

    #[test]
    fn replaces_the_ternary_on_a_promoted_array_property() {
        assert(
            "<?php\nclass Foo { public function __construct(private array $items) {} public function run() { return !empty($this->items) ? $this->items['key'] : null; } }",
            "<?php\nclass Foo { public function __construct(private array $items) {} public function run() { return $this->items['key'] ?? null; } }",
        );
    }

    #[test]
    fn replaces_the_ternary_on_an_array_parameter() {
        assert(
            "<?php\nfunction run(array $items) { return !empty($items) ? $items[0] : 'default'; }",
            "<?php\nfunction run(array $items) { return $items[0] ?? 'default'; }",
        );
    }

    #[test]
    fn keeps_an_untyped_property() {
        assert(
            "<?php\nfinal class Foo { private $items; public function run() { return ! empty($this->items) ? $this->items[0] : 'default'; } }",
            "<?php\nfinal class Foo { private $items; public function run() { return ! empty($this->items) ? $this->items[0] : 'default'; } }",
        );
    }

    #[test]
    fn keeps_a_plain_empty_check() {
        assert(
            "<?php\nfinal class Foo { private array $items = []; public function run() { return empty($this->items) ? $this->items[0] : 'default'; } }",
            "<?php\nfinal class Foo { private array $items = []; public function run() { return empty($this->items) ? $this->items[0] : 'default'; } }",
        );
    }

    #[test]
    fn keeps_a_different_array() {
        assert(
            "<?php\nfunction run(array $items, array $other) { return !empty($items) ? $other[0] : 'default'; }",
            "<?php\nfunction run(array $items, array $other) { return !empty($items) ? $other[0] : 'default'; }",
        );
    }

    #[test]
    fn keeps_a_class_with_get() {
        assert(
            "<?php\nclass Foo { private array $items = []; public function __get($name) {} public function run() { return !empty($this->items) ? $this->items[0] : 1; } }",
            "<?php\nclass Foo { private array $items = []; public function __get($name) {} public function run() { return !empty($this->items) ? $this->items[0] : 1; } }",
        );
    }

    #[test]
    fn keeps_a_fetch_inside_a_closure() {
        assert(
            "<?php\nclass Foo { private array $items = []; public function run() { return function () { return !empty($this->items) ? $this->items[0] : 1; }; } }",
            "<?php\nclass Foo { private array $items = []; public function run() { return function () { return !empty($this->items) ? $this->items[0] : 1; }; } }",
        );
    }
}
