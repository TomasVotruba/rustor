//! Folds `if (!isset($x)) { $x = $default; }`, and the `=== null` and
//! `is_null()` forms of the guard, into `$x ??= $default`, the operator PHP
//! 7.4 added. The assigned value must not read the target. A property declared
//! with a type that rejects null is left alone. So is a target that runs code
//! when read, and an item of anything not proven to be an array: on an
//! `ArrayAccess`, `??=` calls both `offsetExists()` and `offsetGet()`.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, ExprAssignCoalesce, IntoNode, Node, StmtIf};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::attributes_resolved_name;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::flow::{Atom, TypeMap};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{
    comment_text, indentation, inspect, leading_token, reindent, rewrite_statements, set_leading_trivia,
    token_comments, token_text,
};
use rustor_base::rule::internal::{funccall, tokens};

use rustor_base::rule::internal::sideeffect::has_side_effect;

/// Replaces a null-guarded assignment with `??=`.
#[derive(Default)]
pub struct IfToNullCoalescingAssign {
    pub php_version: Option<Version>,
    collector: Option<Arc<Collector>>,
}

impl IfToNullCoalescingAssign {
    pub fn new(php_version: Option<Version>) -> Self {
        IfToNullCoalescingAssign {
            php_version,
            collector: None,
        }
    }

    /// Knows the types of inherited properties too.
    pub fn with_collector(php_version: Option<Version>, collector: Arc<Collector>) -> Self {
        IfToNullCoalescingAssign {
            php_version,
            collector: Some(collector),
        }
    }
}

impl Rule for IfToNullCoalescingAssign {
    fn name(&self) -> &'static str {
        "if-to-null-coalescing-assign"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["isset", "null"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 4)))
        {
            return false;
        }
        let mut nullable_properties = property_nullability(root);
        if let Some(collector) = &self.collector {
            add_inherited(root, collector, &mut nullable_properties);
        }
        let types = context.types(root, self.collector.as_deref());
        let arena = context.arena;
        let mut changed = false;
        rewrite_statements(root, &mut |statements| {
            for statement in statements.iter_mut() {
                if can_fold(statement, &nullable_properties, &types) {
                    fold(arena, statement);
                    changed = true;
                }
            }
        });
        changed
    }
}

/// Whether a statement is a null-guarded `if` holding only the assignment.
/// The `if` may keep no comment of its own but the one before it.
fn can_fold(statement: &Node<'_>, nullable_properties: &HashMap<String, bool>, types: &TypeMap) -> bool {
    let Node::StmtIf(if_statement) = statement else {
        return false;
    };
    if if_statement.if_tkn.is_none()
        || if_statement.colon_tkn.is_some()
        || if_statement
            .else_if
            .as_ref()
            .is_some_and(|else_ifs| !else_ifs.is_empty())
        || if_statement.r#else.is_some()
    {
        return false;
    }
    let Some(inner) = only_statement(if_statement) else {
        return false;
    };
    let Node::StmtExpression(expression) = inner else {
        return false;
    };
    let Some(Node::ExprAssign(assign)) = &expression.expr else {
        return false;
    };
    let (Some(variable), Some(value)) = (&assign.var, &assign.expr) else {
        return false;
    };
    let Some(tested) = if_statement.cond.as_ref().and_then(null_guarded) else {
        return false;
    };
    let target = token_text(variable);
    if target != token_text(tested) {
        return false;
    }
    // the `if` evaluates the target twice, `??=` once
    if has_side_effect(tested) || !is_array_item(tested, types) {
        return false;
    }
    if reads_target(value, &target) || !nullable_target(variable, nullable_properties) {
        return false;
    }
    comment_text(statement) == token_comments(if_statement.if_tkn) + &comment_text(inner)
}

/// Replaces the `if` with its assignment turned into `??=`. The comment before
/// the `if` moves onto the result along with any comment above the
/// assignment.
fn fold<'a>(arena: &'a Arena, statement: &mut Node<'a>) {
    let if_indent = indentation(statement);
    let Node::StmtIf(if_statement) = statement else {
        return;
    };
    let if_trivia = if_statement.if_tkn.and_then(|token| token.free_floating);
    let Some(mut inner) = take_only_statement(if_statement) else {
        return;
    };
    let inner_indent = indentation(&inner);
    if !inner_indent.is_empty() {
        reindent(arena, &mut inner, &inner_indent, &if_indent);
    }
    let mut inner_trivia = leading_token(&inner)
        .and_then(|leading| leading.free_floating)
        .unwrap_or_default();
    if inner_trivia
        .first()
        .is_some_and(|first| first.id == TokenId::T_WHITESPACE)
    {
        inner_trivia = &inner_trivia[1..];
    }
    let mut combined: std::vec::Vec<Token<'a>> = if_trivia.unwrap_or_default().to_vec();
    combined.extend_from_slice(inner_trivia);
    let combined: &'a [Token<'a>] = arena.alloc_slice_copy(&combined);
    set_leading_trivia(arena, &mut inner, Some(combined));

    if let Node::StmtExpression(expression) = &mut inner
        && let Some(Node::ExprAssign(assign)) = &mut expression.expr
    {
        let trivia = assign.equal_tkn.and_then(|equal| equal.free_floating);
        let equal = tokens::with_trivia(arena, tokens::token(arena, TokenId::T_COALESCE_EQUAL, "??="), trivia);
        let coalesce = ExprAssignCoalesce {
            var: assign.var.take(),
            equal_tkn: Some(equal),
            expr: assign.expr.take(),
            ..Default::default()
        }
        .node(arena);
        expression.expr = Some(coalesce);
    }
    *statement = inner;
}

/// The expression a `!isset($x)`, `is_null($x)`, `$x === null` or
/// `null === $x` condition tests.
fn null_guarded<'t, 'a>(cond: &'t Node<'a>) -> Option<&'t Node<'a>> {
    match cond {
        Node::ExprBooleanNot(not) => {
            let Some(Node::ExprIsset(isset)) = &not.expr else {
                return None;
            };
            match isset.vars.as_deref().unwrap_or_default() {
                [only] => Some(only),
                _ => None,
            }
        }
        Node::ExprFunctionCall(_) => {
            let call = funccall::named(cond, "is_null", 1)?;
            match call.args.as_deref()?.first()? {
                Node::Argument(argument) => argument.expr.as_ref(),
                _ => None,
            }
        }
        Node::ExprBinaryIdentical(identical) => {
            let (left, right) = (identical.left.as_ref()?, identical.right.as_ref()?);
            if funccall::is_constant(left, "null") {
                return Some(right);
            }
            if funccall::is_constant(right, "null") {
                return Some(left);
            }
            None
        }
        _ => None,
    }
}

/// Whether every item fetch in the target reads a native array, or null, of which both forms make an array.
fn is_array_item(target: &Node<'_>, types: &TypeMap) -> bool {
    match target {
        Node::ExprArrayDimFetch(fetch) => fetch.var.as_ref().is_some_and(|var| {
            types
                .bound(var)
                .is_some_and(|known| known.without_null().is(&Atom::ARRAY))
                && is_array_item(var, types)
        }),
        Node::ExprPropertyFetch(fetch) => fetch.var.as_ref().is_none_or(|var| is_array_item(var, types)),
        _ => true,
    }
}

/// Whether the assigned value mentions the target, as in
/// `$x = $x . 'suffix'`.
fn reads_target(value: &Node<'_>, target: &str) -> bool {
    let mut found = false;
    inspect(value, &mut |node| {
        if !found && token_text(node) == target {
            found = true;
        }
        !found
    });
    found
}

/// Whether the target can hold null. Only a property of `$this`, `self` or
/// `static` declared with a type that rejects null is known not to; anything
/// else is folded, as Rector does.
fn nullable_target(target: &Node<'_>, nullable_properties: &HashMap<String, bool>) -> bool {
    own_property(target).is_none_or(|(name, _)| nullable_properties.get(&name).copied().unwrap_or(true))
}

/// The name of a property fetched from `$this`, `self` or `static`, and whether it is static.
fn own_property(node: &Node<'_>) -> Option<(String, bool)> {
    match node {
        Node::ExprPropertyFetch(fetch) => {
            if token_text(fetch.var.as_ref()?) != "$this" {
                return None;
            }
            let Some(Node::Identifier(name)) = &fetch.prop else {
                return None;
            };
            Some((text(name.value).to_string(), false))
        }
        Node::ExprStaticPropertyFetch(fetch) => {
            let class = token_text(fetch.class.as_ref()?).to_lowercase();
            if class != "self" && class != "static" {
                return None;
            }
            let property = token_text(fetch.prop.as_ref()?);
            Some((property.strip_prefix('$').unwrap_or(&property).to_string(), true))
        }
        _ => None,
    }
}

/// Adds the properties the classes of the file use but inherit from a parent declared elsewhere.
fn add_inherited(root: &Node<'_>, collector: &Collector, nullable: &mut HashMap<String, bool>) {
    inspect(root, &mut |node| {
        let Node::StmtClass(class) = node else {
            return true;
        };
        let Some(class_fqn) = attributes_resolved_name(&class.attributes) else {
            return true;
        };
        for statement in class.stmts.iter().flatten() {
            inspect(statement, &mut |inner| {
                if let Some((name, is_static)) = own_property(inner)
                    && !nullable.contains_key(&name)
                    && let Some(declared) = collector.property_type(class_fqn, &name, is_static)
                {
                    nullable.insert(name, declared.text.is_empty() || names_null(&declared.text));
                }
                true
            });
        }
        true
    });
}

/// Maps each property the file declares, promoted ones included, to whether
/// every declaration of that name can hold null.
fn property_nullability(root: &Node<'_>) -> HashMap<String, bool> {
    let mut nullable: HashMap<String, bool> = HashMap::new();
    let mut record = |variable: Option<&Node<'_>>, type_node: Option<&Node<'_>>| {
        let text = variable.map(token_text).unwrap_or_default();
        let name = text.strip_prefix('$').unwrap_or(&text).to_string();
        let can_hold_null = accepts_null(type_node);
        let entry = nullable.entry(name).or_insert(true);
        *entry = *entry && can_hold_null;
    };
    inspect(root, &mut |node| {
        match node {
            Node::StmtPropertyList(list) => {
                for property in list.props.iter().flatten() {
                    if let Node::StmtProperty(property) = property {
                        record(property.var.as_ref(), list.r#type.as_ref());
                    }
                }
            }
            Node::Parameter(parameter)
                if parameter
                    .modifiers
                    .as_ref()
                    .is_some_and(|modifiers| !modifiers.is_empty()) =>
            {
                record(parameter.var.as_ref(), parameter.r#type.as_ref());
            }
            _ => {}
        }
        true
    });
    nullable
}

/// Whether a declared type admits null: no type, `?T`, or a union naming
/// null or mixed.
fn accepts_null(type_node: Option<&Node<'_>>) -> bool {
    let Some(type_node) = type_node else {
        return true;
    };
    if matches!(type_node, Node::Nullable(_)) {
        return true;
    }
    names_null(&token_text(type_node).to_lowercase())
}

/// Whether a lowercased type text admits null.
fn names_null(text: &str) -> bool {
    text.starts_with('?') || text.split('|').any(|part| part == "null" || part == "mixed")
}

/// The single statement an `if` body consists of, braced or not.
fn only_statement<'t, 'a>(if_statement: &'t StmtIf<'a>) -> Option<&'t Node<'a>> {
    match if_statement.stmt.as_ref()? {
        Node::StmtStmtList(list) => match list.stmts.as_deref().unwrap_or_default() {
            [only] => Some(only),
            _ => None,
        },
        body => Some(body),
    }
}

fn take_only_statement<'a>(if_statement: &mut StmtIf<'a>) -> Option<Node<'a>> {
    match if_statement.stmt.as_mut()? {
        Node::StmtStmtList(list) => list.stmts.as_mut()?.pop(),
        _ => if_statement.stmt.take(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        assert_rule(&IfToNullCoalescingAssign::default(), source, expected);
    }

    fn unchanged(source: &str) {
        check(source, source);
    }

    #[test]
    fn folds_a_null_comparison() {
        check(
            "<?php function run($value) {\n    if (null === $value) {\n        $value = 'default';\n    }\n}",
            "<?php function run($value) {\n    $value ??= 'default';\n}",
        );
    }

    #[test]
    fn folds_a_reversed_null_comparison() {
        check(
            "<?php function run($value) {\n    if ($value === null) {\n        $value = 'default';\n    }\n}",
            "<?php function run($value) {\n    $value ??= 'default';\n}",
        );
    }

    #[test]
    fn folds_a_negated_isset_of_a_subscript() {
        check(
            "<?php\n$array = [];\n// fallback\nif (! isset($array['user_id'])) {\n    $array['user_id'] = 'value';\n}",
            "<?php\n$array = [];\n// fallback\n$array['user_id'] ??= 'value';",
        );
    }

    #[test]
    fn folds_is_null_on_an_untyped_property() {
        check(
            "<?php class A {\n    private $instance;\n\n    public function get() {\n        if (is_null($this->instance)) {\n            $this->instance = new self();\n        }\n    }\n}",
            "<?php class A {\n    private $instance;\n\n    public function get() {\n        $this->instance ??= new self();\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_comment_above_the_assignment() {
        check(
            "<?php function run($value) {\n    if ($value === null) {\n        /* @phpstan-ignore some.rule */\n        $value = [\n            'a' => 1,\n        ];\n    }\n}",
            "<?php function run($value) {\n    /* @phpstan-ignore some.rule */\n    $value ??= [\n        'a' => 1,\n    ];\n}",
        );
    }

    #[test]
    fn folds_an_unbraced_body() {
        check("<?php if (!isset($a)) $a = 1;", "<?php $a ??= 1;");
    }

    #[test]
    fn leaves_a_non_nullable_typed_property_untouched() {
        unchanged(
            "<?php class A {\n    private static array $parameters;\n\n    public function get() {\n        if (! isset(self::$parameters)) {\n            self::$parameters = ['default'];\n        }\n    }\n}",
        );
    }

    #[test]
    fn folds_a_property_declared_elsewhere() {
        check(
            "<?php class A extends B {\n    public function get() {\n        if ($this->cache === null) {\n            $this->cache = [];\n        }\n    }\n}",
            "<?php class A extends B {\n    public function get() {\n        $this->cache ??= [];\n    }\n}",
        );
    }

    #[test]
    fn leaves_an_inherited_non_nullable_property_untouched() {
        let mut collector = Collector::new();
        with_root(
            "<?php class B {\n    protected array $items;\n    protected ?array $cache;\n}",
            |_, root| collector.collect(root),
        );
        let source = "<?php class A extends B {\n    public function get() {\n        if (! isset($this->items)) {\n            $this->items = [];\n        }\n        if (! isset($this->cache)) {\n            $this->cache = [];\n        }\n    }\n}";
        with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &IfToNullCoalescingAssign::with_collector(None, Arc::new(collector)),
            source,
            "<?php class A extends B {\n    public function get() {\n        if (! isset($this->items)) {\n            $this->items = [];\n        }\n        $this->cache ??= [];\n    }\n}",
        );
    }

    #[test]
    fn folds_static_dynamic_and_foreign_properties() {
        check(
            "<?php class A {\n    private static $mime;\n\n    public static function get($query, $name) {\n        if (self::$mime === null) {\n            self::$mime = new Mime;\n        }\n        if (is_null($query->columns)) {\n            $query->columns = ['*'];\n        }\n        if (! isset($query->{$name})) {\n            $query->{$name} = [];\n        }\n    }\n}",
            "<?php class A {\n    private static $mime;\n\n    public static function get($query, $name) {\n        self::$mime ??= new Mime;\n        $query->columns ??= ['*'];\n        $query->{$name} ??= [];\n    }\n}",
        );
    }

    #[test]
    fn leaves_a_self_referencing_value_untouched() {
        unchanged("<?php if (null === $value) {\n    $value = $value . 'suffix';\n}");
    }

    #[test]
    fn leaves_a_different_target_untouched() {
        unchanged("<?php if (null === $value) {\n    $other = 'default';\n}");
    }

    #[test]
    fn leaves_an_if_with_else_untouched() {
        unchanged("<?php if (null === $value) {\n    $value = 1;\n} else {\n    $value = 2;\n}");
    }

    #[test]
    fn leaves_several_isset_vars_untouched() {
        unchanged("<?php if (! isset($first, $second)) {\n    $first = 1;\n}");
    }

    #[test]
    fn folds_an_item_of_a_native_array() {
        check(
            "<?php class A {\n    private array $items = [];\n    private ?array $nullable = null;\n    private static array $shared = [];\n\n    public function run(array $values, string $key) {\n        if (! isset($this->items[$key])) {\n            $this->items[$key] = 1;\n        }\n        if (! isset($this->nullable[$key])) {\n            $this->nullable[$key] = 1;\n        }\n        if (! isset(self::$shared[$key])) {\n            self::$shared[$key] = 1;\n        }\n        if ($values[$key] === null) {\n            $values[$key] = 1;\n        }\n    }\n}",
            "<?php class A {\n    private array $items = [];\n    private ?array $nullable = null;\n    private static array $shared = [];\n\n    public function run(array $values, string $key) {\n        $this->items[$key] ??= 1;\n        $this->nullable[$key] ??= 1;\n        self::$shared[$key] ??= 1;\n        $values[$key] ??= 1;\n    }\n}",
        );
    }

    #[test]
    fn folds_an_item_of_a_local_a_loop_fills_by_nested_writes() {
        check(
            "<?php function fill(array $tags, array $parameters): array {\n    $arguments = [];\n    foreach ($tags as $tag) {\n        foreach ($parameters as $name => $value) {\n            if (!isset($arguments[$tag][$name])) {\n                $arguments[$tag][$name] = $value;\n            }\n        }\n    }\n    return $arguments;\n}",
            "<?php function fill(array $tags, array $parameters): array {\n    $arguments = [];\n    foreach ($tags as $tag) {\n        foreach ($parameters as $name => $value) {\n            $arguments[$tag][$name] ??= $value;\n        }\n    }\n    return $arguments;\n}",
        );
        unchanged(
            "<?php function mixed(array $tags, \\ArrayObject $object): array {\n    $arguments = [];\n    foreach ($tags as $tag) {\n        $arguments[$tag] = $object;\n    }\n    foreach ($tags as $tag) {\n        if (!isset($arguments[$tag]['a'])) {\n            $arguments[$tag]['a'] = 1;\n        }\n    }\n    return $arguments;\n}",
        );
    }

    #[test]
    fn leaves_array_access_untouched() {
        unchanged(
            "<?php function run(\\ArrayAccess $items) {\n    if (! isset($items['a'])) {\n        $items['a'] = 1;\n    }\n    if ($items['a'] === null) {\n        $items['a'] = 1;\n    }\n    if ($items['a']['b'] === null) {\n        $items['a']['b'] = 1;\n    }\n}",
        );
    }

    #[test]
    fn leaves_an_unproven_array_untouched() {
        unchanged(
            "<?php\n/**\n * @param array<string, int> $items\n */\nfunction run($items) {\n    if (! isset($items['a'])) {\n        $items['a'] = 1;\n    }\n}",
        );
        unchanged(
            "<?php\n/**\n * @param \\ArrayAccess[] $items\n */\nfunction run(array $items) {\n    if (! isset($items['a']['b'])) {\n        $items['a']['b'] = 1;\n    }\n}",
        );
    }

    #[test]
    fn leaves_a_key_with_side_effects_untouched() {
        unchanged(
            "<?php function run(array $items, \\Iterator $keys, int $i) {\n    if ($items[$keys->key()] === null) {\n        $items[$keys->key()] = 1;\n    }\n    if (! isset($items[$i++])) {\n        $items[$i++] = 1;\n    }\n}",
        );
    }

    #[test]
    fn leaves_a_comment_after_the_assignment_untouched() {
        unchanged("<?php if (null === $value) {\n    $value = 1;\n    // done\n}");
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php if (null === $value) {\n    $value = 1;\n}";
        assert_rule(&IfToNullCoalescingAssign::new(Some(Version::new(7, 3))), source, source);
    }
}
