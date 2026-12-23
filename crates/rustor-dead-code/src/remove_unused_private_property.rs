//! Drops a private property nothing in its class reads, along with the plain
//! `$this->name = <value>;` statements writing it. On an untyped property an
//! impure value stays behind as a statement of its own, and a write nested in
//! an expression leaves the value in its place unless a scalar property type
//! could coerce it. Classes that may reach a property by a computed name,
//! through reflection-like helpers, from a used trait or through Doctrine's
//! static PHP mapping are left alone, and so is a property whose write is the
//! only use of a constructor parameter, which would be left unused.

mod foreign;

use std::collections::{HashMap, HashSet};

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{has_modifier_in, node_id};
use rustor_base::rule::internal::{doctrine, funccall, includedfile, nodeutil, nodewalk};

/// Functions that read every property of an object handed to them.
const OBJECT_DUMPING_FUNCTIONS: &[&str] = &[
    "get_object_vars",
    "get_mangled_object_vars",
    "array_walk",
    "serialize",
    "var_export",
    "var_dump",
    "print_r",
];

/// Removes a private property its class never reads.
pub struct RemoveUnusedPrivateProperty;

impl Rule for RemoveUnusedPrivateProperty {
    fn name(&self) -> &'static str {
        "remove-unused-private-property"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["private"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            if !matches!(node, Node::StmtClass(_)) {
                return true;
            }
            let Some(plan) = plan(node) else {
                return true;
            };
            let Node::StmtClass(class) = node else {
                return true;
            };
            if includedfile::has_included_file(class.stmts.as_deref().unwrap_or_default()) {
                return true;
            }
            // a plan always names a property to remove
            changed = true;

            if let Some(statements) = class.stmts.as_mut() {
                nodewalk::remove_statements(arena, statements, &mut |statement| {
                    plan.properties.contains(&node_id(statement))
                });
            }
            nodewalk::inspect_mut(node, &mut |child| {
                if plan.kept_values.contains(&node_id(child))
                    && let Node::StmtExpression(statement) = child
                {
                    keep_assigned_value(arena, statement);
                }
                true
            });
            if !plan.removed_assignments.is_empty() {
                nodewalk::inspect_mut(node, &mut |child| {
                    let statements = match child {
                        Node::StmtStmtList(list) => &mut list.stmts,
                        Node::StmtCase(case) => &mut case.stmts,
                        Node::StmtDefault(default) => &mut default.stmts,
                        _ => return true,
                    };
                    if let Some(statements) = statements {
                        nodewalk::remove_statements(arena, statements, &mut |statement| {
                            plan.removed_assignments.contains(&node_id(statement))
                        });
                    }
                    true
                });
            }
            if !plan.unwrapped_assignments.is_empty() {
                nodewalk::replace(node, &mut |child| {
                    if !plan.unwrapped_assignments.contains(&node_id(child)) {
                        return None;
                    }
                    let trivia = nodewalk::leading_token(child).map(|own| own.free_floating);
                    let Node::ExprAssign(assign) = child else {
                        return None;
                    };
                    let mut value = assign.expr.take()?;
                    if let Some(trivia) = trivia
                        && nodewalk::leading_token(&value).is_some()
                    {
                        nodewalk::set_leading_trivia(arena, &mut value, trivia);
                    }
                    Some(value)
                });
            }
            true
        });
        changed
    }
}

/// What to change in one class, every node by address.
#[derive(Default)]
struct Plan {
    properties: HashSet<usize>,
    removed_assignments: HashSet<usize>,
    unwrapped_assignments: HashSet<usize>,
    kept_values: HashSet<usize>,
}

fn plan(class_node: &Node<'_>) -> Option<Plan> {
    let Node::StmtClass(class) = class_node else {
        return None;
    };
    // the static PHP mapping driver names properties in code
    if has_method(class, "loadMetadata") {
        return None;
    }
    let mapping_text = if doctrine::is_mapped(class) {
        class_mapping_text(class_node)
    } else {
        String::new()
    };
    let statements = class.stmts.as_deref().unwrap_or_default();
    if statements
        .iter()
        .any(|statement| matches!(statement, Node::StmtTraitUse(_)))
    {
        return None;
    }

    let usage = collect_usage(statements, &foreign::foreign_fetches(class_node));
    if usage.dynamic {
        return None;
    }
    let sole_parameter_uses = sole_constructor_parameter_uses(statements);

    let mut plan = Plan::default();
    for statement in statements {
        let Some(name) = removable_property_name(statement) else {
            continue;
        };
        if usage.mentioned_in_string(name) || mapping_text.contains(name) {
            continue;
        }
        let Node::StmtPropertyList(property_list) = statement else {
            continue;
        };
        let property_type = property_list.r#type.as_ref();
        // a scalar property type may coerce the value an assignment expression yields
        let Some(writes) =
            usage.only_removable_writes(name, property_type.is_none(), !foreign::may_coerce(property_type))
        else {
            continue;
        };
        if writes.assignments.iter().any(|statement| {
            assigned_value(statement).is_some_and(|value| sole_parameter_uses.contains(&node_id(value)))
        }) {
            continue;
        }
        for statement in writes.kept_values {
            // a value pure once its inert casts are gone has no effect to keep
            let value = match statement {
                Node::StmtExpression(expression) => match expression.expr.as_ref() {
                    Some(Node::ExprAssign(assign)) => assign.expr.as_ref(),
                    _ => None,
                },
                _ => None,
            };
            if value.is_some_and(|value| is_droppable(without_inert_casts(value))) {
                plan.removed_assignments.insert(node_id(statement));
            } else {
                plan.kept_values.insert(node_id(statement));
            }
        }
        plan.removed_assignments
            .extend(writes.assignments.iter().map(|assignment| node_id(assignment)));
        plan.unwrapped_assignments.extend(
            writes
                .expression_assignments
                .iter()
                .map(|assignment| node_id(assignment)),
        );
        plan.properties.insert(node_id(statement));
    }
    (!plan.properties.is_empty()).then_some(plan)
}

/// The value of a `$this->name = <value>;` statement.
fn assigned_value<'t, 'a>(statement: &'t Node<'a>) -> Option<&'t Node<'a>> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = expression.expr.as_ref() else {
        return None;
    };
    assign.expr.as_ref()
}

/// Each variable in the constructor that is the only use of one of its
/// parameters, by address.
fn sole_constructor_parameter_uses(statements: &[Node<'_>]) -> HashSet<usize> {
    let mut sole_uses = HashSet::new();
    let constructor = statements.iter().find_map(|statement| match statement {
        Node::StmtClassMethod(method)
            if nodeutil::identifier_name(method.name.as_ref())
                .is_some_and(|name| name.eq_ignore_ascii_case("__construct")) =>
        {
            Some(method)
        }
        _ => None,
    });
    let Some(constructor) = constructor else {
        return sole_uses;
    };
    let mut uses: HashMap<&str, Vec<usize>> = HashMap::new();
    for parameter in constructor.params.iter().flatten() {
        if let Node::Parameter(parameter) = parameter
            && let Some(Node::ExprVariable(variable)) = parameter.var.as_ref()
            && let Some(name) = nodeutil::identifier_name(variable.name.as_ref())
        {
            uses.insert(name, Vec::new());
        }
    }
    if let Some(body) = constructor.stmt.as_ref() {
        nodewalk::inspect(body, &mut |node| {
            if let Node::ExprVariable(variable) = node
                && let Some(name) = nodeutil::identifier_name(variable.name.as_ref())
                && let Some(addresses) = uses.get_mut(name)
            {
                addresses.push(node_id(node));
            }
            true
        });
    }
    for addresses in uses.into_values() {
        if let [only] = addresses[..] {
            sole_uses.insert(only);
        }
    }
    sole_uses
}

/// Turns a `$this->name = <value>;` statement into `<value>;`, without the
/// casts that run no user code. The statement's indentation moves onto the
/// value now printed first.
fn keep_assigned_value<'a>(arena: &'a php_parser::ast::Arena, statement: &mut php_parser::ast::StmtExpression<'a>) {
    let Some(Node::ExprAssign(assign)) = statement.expr.as_mut() else {
        return;
    };
    let trivia = assign
        .var
        .as_ref()
        .and_then(nodewalk::leading_token)
        .map(|own| own.free_floating);
    let Some(mut value) = assign.expr.take() else {
        return;
    };
    loop {
        let inner = match &mut value {
            Node::ExprCastObject(cast) => cast.expr.take(),
            Node::ExprCastArray(cast) => cast.expr.take(),
            Node::ExprCastBool(cast) => cast.expr.take(),
            _ => break,
        };
        let Some(inner) = inner else {
            break;
        };
        value = inner;
    }
    if let Some(trivia) = trivia
        && nodewalk::leading_token(&value).is_some()
    {
        nodewalk::set_leading_trivia(arena, &mut value, trivia);
    }
    statement.expr = Some(value);
}

/// The expression without the `(object)`, `(array)` and `(bool)` casts around
/// it, none of which calls user code.
fn without_inert_casts<'t, 'a>(node: &'t Node<'a>) -> &'t Node<'a> {
    let inner = match node {
        Node::ExprCastObject(cast) => cast.expr.as_ref(),
        Node::ExprCastArray(cast) => cast.expr.as_ref(),
        Node::ExprCastBool(cast) => cast.expr.as_ref(),
        _ => return node,
    };
    inner.map_or(node, without_inert_casts)
}

/// The name, without `$`, of a lone, private, non-static property free of
/// attributes and framework annotations.
fn removable_property_name<'a>(statement: &Node<'a>) -> Option<&'a str> {
    let Node::StmtPropertyList(property_list) = statement else {
        return None;
    };
    if property_list
        .attr_groups
        .as_ref()
        .is_some_and(|groups| !groups.is_empty())
    {
        return None;
    }
    let modifiers = property_list.modifiers.as_deref().unwrap_or_default();
    if !has_modifier_in(Some(modifiers), "private") || has_modifier_in(Some(modifiers), "static") {
        return None;
    }
    if has_annotation(&nodewalk::comment_text(statement)) {
        return None;
    }
    let Some([Node::StmtProperty(property)]) = property_list.props.as_deref() else {
        return None;
    };
    let Some(Node::ExprVariable(variable)) = property.var.as_ref() else {
        return None;
    };
    let name = nodeutil::identifier_name(variable.name.as_ref())?;
    Some(name.strip_prefix('$').unwrap_or(name))
}

/// Whether the text holds a framework annotation like `@ORM\Column` or
/// `@Inject`, which may read the property through reflection.
fn has_annotation(text: &str) -> bool {
    text.as_bytes()
        .windows(2)
        .any(|pair| pair[0] == b'@' && (pair[1].is_ascii_uppercase() || pair[1] == b'\\'))
}

fn has_method(class: &php_parser::ast::StmtClass<'_>, wanted: &str) -> bool {
    class.stmts.iter().flatten().any(|statement| {
        matches!(statement, Node::StmtClassMethod(method)
            if nodeutil::identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case(wanted)))
    })
}

/// The class's own docblock and attributes, where a mapping may name a
/// property.
fn class_mapping_text(class_node: &Node<'_>) -> String {
    let mut text = nodewalk::token_comments(nodewalk::leading_token(class_node));
    if let Node::StmtClass(class) = class_node {
        for group in class.attr_groups.iter().flatten() {
            text.push_str(&nodewalk::token_text(group));
        }
    }
    text
}

/// What one class body does with its properties, every node by address.
#[derive(Default)]
struct Usage<'t, 'a> {
    /// Every `->name` fetch of each property name, on any object
    fetches: HashMap<&'a str, Vec<usize>>,
    /// A `$this->name` target of a plain `$this->name = <pure value>;`
    /// statement, to that statement
    removable_writes: HashMap<usize, &'t Node<'a>>,
    /// A `$this->name` target of an assignment nested in an expression, to
    /// that assignment
    expression_writes: HashMap<usize, &'t Node<'a>>,
    /// A `$this->name` target of a plain `$this->name = <impure value>;`
    /// statement, to that statement
    value_writes: HashMap<usize, &'t Node<'a>>,
    string_literals: Vec<&'a str>,
    dynamic: bool,
}

/// The writes of one property that go with it.
struct Writes<'t, 'a> {
    assignments: Vec<&'t Node<'a>>,
    expression_assignments: Vec<&'t Node<'a>>,
    kept_values: Vec<&'t Node<'a>>,
}

impl<'t, 'a> Usage<'t, 'a> {
    /// Whether a string is the property name, which code like `__sleep()` may read it by.
    fn mentioned_in_string(&self, name: &str) -> bool {
        self.string_literals
            .iter()
            .any(|literal| literal.trim_matches(['"', '\'']) == name)
    }

    /// The writes of the property when every fetch of it is such a write, none
    /// when anything reads it.
    fn only_removable_writes(
        &self,
        name: &str,
        allow_value_writes: bool,
        allow_expression_writes: bool,
    ) -> Option<Writes<'t, 'a>> {
        let mut writes = Writes {
            assignments: Vec::new(),
            expression_assignments: Vec::new(),
            kept_values: Vec::new(),
        };
        for fetch in self.fetches.get(name).into_iter().flatten() {
            if let Some(assignment) = self.removable_writes.get(fetch) {
                writes.assignments.push(assignment);
                continue;
            }
            if allow_expression_writes && let Some(assignment) = self.expression_writes.get(fetch) {
                writes.expression_assignments.push(assignment);
                continue;
            }
            if allow_value_writes && let Some(statement) = self.value_writes.get(fetch) {
                writes.kept_values.push(statement);
                continue;
            }
            return None;
        }
        Some(writes)
    }
}

/// Walks the class statements for property fetches, string literals and
/// anything reaching a property by a computed name, then marks the writes that
/// may go with their property. A write inside a closure, an arrow function or
/// an anonymous class is never removable.
fn collect_usage<'t, 'a>(statements: &'t [Node<'a>], foreign: &HashSet<usize>) -> Usage<'t, 'a> {
    let mut usage = Usage::default();
    let mut foreign_scopes = Vec::new();
    let mut statement_expressions = HashSet::new();
    for statement in statements {
        nodewalk::inspect(statement, &mut |node| {
            match node {
                Node::ExprPropertyFetch(fetch) => record_fetch(&mut usage, foreign, node, fetch.prop.as_ref()),
                Node::ExprNullsafePropertyFetch(fetch) => record_fetch(&mut usage, foreign, node, fetch.prop.as_ref()),
                Node::StmtStmtList(list) => record_writes(&mut usage, list.stmts.as_deref()),
                Node::StmtCase(case) => record_writes(&mut usage, case.stmts.as_deref()),
                Node::StmtDefault(default) => record_writes(&mut usage, default.stmts.as_deref()),
                Node::StmtExpression(expression) => {
                    if let Some(expr) = expression.expr.as_ref() {
                        statement_expressions.insert(node_id(expr));
                    }
                }
                // a variable value is left out: in a by-reference argument
                // slot it would become writable
                Node::ExprAssign(assign) => {
                    // `$self = $this` lets the properties be read through the alias
                    usage.dynamic |= matches!(assign.var, Some(Node::ExprVariable(_)))
                        && assign.expr.as_ref().is_some_and(is_this);
                    if !statement_expressions.contains(&node_id(node))
                        && let Some(var) = assign.var.as_ref()
                        && is_this_property_fetch(var)
                        && !matches!(assign.expr, Some(Node::ExprVariable(_)))
                    {
                        usage.expression_writes.insert(node_id(var), node);
                    }
                }
                Node::ScalarString(literal) => usage.string_literals.push(nodeutil::text(literal.value)),
                Node::ScalarEncapsedStringPart(part) => usage.string_literals.push(nodeutil::text(part.value)),
                // `(array) $this` exposes every property
                Node::ExprCastArray(cast) => usage.dynamic |= cast.expr.as_ref().is_some_and(is_this_or_its_clone),
                // `foreach ($this as ...)` iterates the properties
                Node::StmtForeach(foreach) => usage.dynamic |= foreach.expr.as_ref().is_some_and(is_this_or_its_clone),
                Node::ExprFunctionCall(call) => {
                    if let Some(part) = funccall::single_name_part(call.function.as_ref())
                        && OBJECT_DUMPING_FUNCTIONS.contains(&nodeutil::text(part.value).to_lowercase().as_str())
                        && call.args.iter().flatten().any(|argument| {
                            matches!(argument, Node::Argument(argument) if argument.expr.as_ref().is_some_and(is_this_or_its_clone))
                        })
                    {
                        usage.dynamic = true;
                    }
                }
                Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtClass(_) => foreign_scopes.push(node),
                _ => {}
            }
            true
        });
    }
    for scope in foreign_scopes {
        nodewalk::inspect(scope, &mut |node| {
            if matches!(node, Node::ExprPropertyFetch(_)) {
                let fetch = node_id(node);
                usage.removable_writes.remove(&fetch);
                usage.expression_writes.remove(&fetch);
                usage.value_writes.remove(&fetch);
            }
            true
        });
    }
    usage
}

fn record_fetch<'a>(
    usage: &mut Usage<'_, 'a>,
    foreign: &HashSet<usize>,
    fetch: &Node<'a>,
    property: Option<&Node<'a>>,
) {
    if foreign.contains(&node_id(fetch)) {
        return;
    }
    match nodeutil::identifier_name(property) {
        Some(name) => usage.fetches.entry(name).or_default().push(node_id(fetch)),
        None => usage.dynamic = true,
    }
}

/// Records the removable writes sitting in a statement list.
fn record_writes<'t, 'a>(usage: &mut Usage<'t, 'a>, statements: Option<&'t [Node<'a>]>) {
    for statement in statements.unwrap_or_default() {
        let Node::StmtExpression(expression) = statement else {
            continue;
        };
        let Some(Node::ExprAssign(assign)) = expression.expr.as_ref() else {
            continue;
        };
        let (Some(var), Some(value)) = (assign.var.as_ref(), assign.expr.as_ref()) else {
            continue;
        };
        if !is_this_property_fetch(var) {
            continue;
        }
        // a comment on the statement would be lost with it
        if !nodewalk::comment_text(statement).is_empty() {
            continue;
        }
        if is_droppable(value) {
            usage.removable_writes.insert(node_id(var), statement);
            continue;
        }
        // a chained `$this->name = $local = <value>;` stays whole, as Rector leaves it
        if matches!(value, Node::ExprAssign(_)) {
            continue;
        }
        usage.value_writes.insert(node_id(var), statement);
    }
}

fn is_this(node: &Node<'_>) -> bool {
    matches!(node, Node::ExprVariable(variable) if nodeutil::identifier_name(variable.name.as_ref()) == Some("$this"))
}

/// Whether the node is `$this` or `clone $this`, which holds the same private properties.
fn is_this_or_its_clone(node: &Node<'_>) -> bool {
    match node {
        Node::ExprClone(clone) => clone.expr.as_ref().is_some_and(is_this),
        _ => is_this(node),
    }
}

fn is_this_property_fetch(node: &Node<'_>) -> bool {
    matches!(node, Node::ExprPropertyFetch(fetch)
        if fetch.var.as_ref().is_some_and(is_this) && matches!(fetch.prop, Some(Node::Identifier(_))))
}

/// Whether an assigned value can be dropped without dropping behaviour: a pure
/// one, or a closure, whose body does not run on assign.
fn is_droppable(node: &Node<'_>) -> bool {
    matches!(node, Node::ExprClosure(_) | Node::ExprArrowFunction(_)) || is_pure(node)
}

/// Whether evaluating the value has no effect: a plain variable, a literal, a constant or an array of those.
fn is_pure(node: &Node<'_>) -> bool {
    match node {
        Node::ExprVariable(variable) => matches!(variable.name, Some(Node::Identifier(_))),
        Node::ScalarString(_) | Node::ScalarLnumber(_) | Node::ScalarDnumber(_) => true,
        Node::ExprConstFetch(_) | Node::ExprClassConstFetch(_) => true,
        Node::ExprArray(array) => array.items.iter().flatten().all(|item| {
            let Node::ExprArrayItem(item) = item else {
                return false;
            };
            item.ellipsis_tkn.is_none()
                && item.ampersand_tkn.is_none()
                && item.key.as_ref().is_none_or(is_pure)
                && item.val.as_ref().is_none_or(is_pure)
        }),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::RemoveUnusedPrivateProperty;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveUnusedPrivateProperty, source, expected);
    }

    #[test]
    fn keeps_properties_of_a_class_that_includes_a_file() {
        for statement in [
            "require __DIR__ . '/template.php';",
            "return include 'template.php';",
            "echo (require_once 'template.php');",
        ] {
            let source = format!(
                "<?php\nclass SomeClass\n{{\n    private $title = '';\n\n    public function render()\n    {{\n        {statement}\n    }}\n}}"
            );
            check(&source, &source);
        }
    }

    #[test]
    fn removes_a_property_of_a_class_that_assigns_an_included_file() {
        check(
            "<?php\nclass SomeClass\n{\n    private $title = '';\n\n    public function run()\n    {\n        $config = include 'config.php';\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run()\n    {\n        $config = include 'config.php';\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_property_read_through_the_whole_object() {
        for statement in [
            "foreach (clone $this as $key => $value) {}",
            "$self = $this;",
            "array_walk($this, $callback);",
            "return get_mangled_object_vars($this);",
            "return \\serialize(clone $this);",
            "return (array) clone $this;",
        ] {
            let source = format!(
                "<?php\nclass SomeClass\n{{\n    private $name;\n\n    public function run($value)\n    {{\n        $this->name = $value;\n        {statement}\n    }}\n}}"
            );
            check(&source, &source);
        }
    }

    #[test]
    fn removes_an_assigned_closure() {
        check(
            "<?php\nclass SomeClass\n{\n    private $value;\n\n    public function run()\n    {\n        $this->value = function () { yield 1; };\n        $this->value = fn () => include 'config.php';\n        $this->value = function () { some_call(); };\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run()\n    {\n    }\n}",
        );
    }

    #[test]
    fn removes_a_private_property_nothing_touches() {
        check(
            "<?php\nclass SomeClass\n{\n    private $property;\n\n    public function run()\n    {\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_property_whose_write_is_the_only_use_of_a_constructor_parameter() {
        let source = r#"<?php
class SomeClass
{
    /**
     * @var int
     */
    private $contentFinder;

    private string $configFile;

    public function __construct(int $contentFinder, string $configFile)
    {
        $this->contentFinder = $contentFinder;
        $this->configFile = $configFile;
        $this->load($this->configFile);
    }
}"#;
        check(source, source);
    }

    #[test]
    fn removes_a_constructor_only_property_whose_parameter_is_used_elsewhere() {
        check(
            r#"<?php
class SomeClass extends \Exception
{
    private $previous;

    public function __construct(\Throwable $previous)
    {
        parent::__construct("Message", 0, $previous);
        $this->previous = $previous;
    }
}"#,
            r#"<?php
class SomeClass extends \Exception
{
    public function __construct(\Throwable $previous)
    {
        parent::__construct("Message", 0, $previous);
    }
}"#,
        );
    }

    #[test]
    fn removes_write_only_properties_and_keeps_the_read_one() {
        check(
            "<?php\nclass SomeClass\n{\n    private $a;\n    private $b = [];\n    private $c;\n\n    public function run()\n    {\n        $this->a = 5;\n        $this->b = ['key' => self::VALUE];\n\n        $this->process($this->c);\n    }\n}",
            "<?php\nclass SomeClass\n{\n    private $c;\n\n    public function run()\n    {\n        $this->process($this->c);\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_write_only_property_whose_assigned_value_is_a_call() {
        check(
            "<?php\nclass SomeClass\n{\n    private $logger;\n\n    public function __construct($container)\n    {\n        $this->logger = $container->get('logger');\n    }\n}",
            "<?php\nclass SomeClass\n{\n    private $logger;\n\n    public function __construct($container)\n    {\n        $this->logger = $container->get('logger');\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_property_written_inside_a_closure() {
        check(
            "<?php\nclass SomeClass\n{\n    private $value;\n\n    public function run()\n    {\n        return function () {\n            $this->value = 1;\n        };\n    }\n}",
            "<?php\nclass SomeClass\n{\n    private $value;\n\n    public function run()\n    {\n        return function () {\n            $this->value = 1;\n        };\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_property_written_as_the_lone_body_of_a_brace_less_if() {
        check(
            "<?php\nclass SomeClass\n{\n    private $value;\n\n    public function run($flag)\n    {\n        if ($flag) $this->value = 1;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    private $value;\n\n    public function run($flag)\n    {\n        if ($flag) $this->value = 1;\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_property_appended_to() {
        check(
            "<?php\nclass SomeClass\n{\n    private $items = [];\n\n    public function add($item)\n    {\n        $this->items[] = $item;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    private $items = [];\n\n    public function add($item)\n    {\n        $this->items[] = $item;\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_property_used_as_the_base_of_a_fetch() {
        check(
            "<?php\nclass SomeClass\n{\n    private $config;\n\n    public function run()\n    {\n        $this->config = new Cache();\n        $this->config->path .= 'x';\n    }\n}",
            "<?php\nclass SomeClass\n{\n    private $config;\n\n    public function run()\n    {\n        $this->config = new Cache();\n        $this->config->path .= 'x';\n    }\n}",
        );
    }

    #[test]
    fn keeps_every_property_when_one_is_fetched_by_a_computed_name() {
        check(
            "<?php\nclass SomeClass\n{\n    private $seemsUnused;\n\n    public function getValue($magicName)\n    {\n        return $this->$magicName;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    private $seemsUnused;\n\n    public function getValue($magicName)\n    {\n        return $this->$magicName;\n    }\n}",
        );
    }

    #[test]
    fn keeps_every_property_when_get_object_vars_reads_this() {
        check(
            "<?php\nclass SomeClass\n{\n    private $value;\n\n    public function toArray()\n    {\n        return get_object_vars($this);\n    }\n}",
            "<?php\nclass SomeClass\n{\n    private $value;\n\n    public function toArray()\n    {\n        return get_object_vars($this);\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_property_named_in_a_string() {
        check(
            "<?php\nclass SomeClass\n{\n    private $value;\n\n    public function __sleep()\n    {\n        return ['value'];\n    }\n}",
            "<?php\nclass SomeClass\n{\n    private $value;\n\n    public function __sleep()\n    {\n        return ['value'];\n    }\n}",
        );
    }

    #[test]
    fn removes_a_property_whose_name_is_part_of_a_string() {
        check(
            "<?php\nclass SomeClass\n{\n    private $config;\n\n    public function load()\n    {\n        $this->config = include __DIR__ . '/config.php';\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function load()\n    {\n        include __DIR__ . '/config.php';\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_property_with_an_attribute() {
        check(
            "<?php\nclass SomeClass\n{\n    #[Inject]\n    private $value;\n}",
            "<?php\nclass SomeClass\n{\n    #[Inject]\n    private $value;\n}",
        );
    }

    #[test]
    fn keeps_a_property_with_a_framework_annotation() {
        check(
            "<?php\nclass SomeClass\n{\n    /**\n     * @Serializer\\Type(\"string\")\n     */\n    private $value;\n}",
            "<?php\nclass SomeClass\n{\n    /**\n     * @Serializer\\Type(\"string\")\n     */\n    private $value;\n}",
        );
    }

    #[test]
    fn keeps_the_mapped_properties_of_a_doctrine_entity_and_drops_an_unmapped_one() {
        check(
            "<?php\n#[ORM\\Entity]\nclass SomeEntity\n{\n    private $unused;\n\n    #[ORM\\Id]\n    private $id;\n\n    /**\n     * @ORM\\Column\n     */\n    private $name;\n}",
            "<?php\n#[ORM\\Entity]\nclass SomeEntity\n{\n    #[ORM\\Id]\n    private $id;\n\n    /**\n     * @ORM\\Column\n     */\n    private $name;\n}",
        );
    }

    #[test]
    fn keeps_a_property_a_doctrine_entity_s_class_mapping_names() {
        check(
            "<?php\n#[ORM\\Entity]\n#[ORM\\AttributeOverrides([new ORM\\AttributeOverride(name: 'label')])]\nclass SomeEntity\n{\n    private $label;\n}",
            "<?php\n#[ORM\\Entity]\n#[ORM\\AttributeOverrides([new ORM\\AttributeOverride(name: 'label')])]\nclass SomeEntity\n{\n    private $label;\n}",
        );
    }

    #[test]
    fn keeps_every_property_of_a_class_using_a_trait() {
        check(
            "<?php\nclass SomeClass\n{\n    use SomeTrait;\n\n    private $value;\n}",
            "<?php\nclass SomeClass\n{\n    use SomeTrait;\n\n    private $value;\n}",
        );
    }

    #[test]
    fn keeps_a_static_property() {
        check(
            "<?php\nclass SomeClass\n{\n    private static $value;\n}",
            "<?php\nclass SomeClass\n{\n    private static $value;\n}",
        );
    }

    #[test]
    fn keeps_a_protected_property() {
        check(
            "<?php\nclass SomeClass\n{\n    protected $value;\n}",
            "<?php\nclass SomeClass\n{\n    protected $value;\n}",
        );
    }

    #[test]
    fn removes_a_property_written_inside_a_returned_expression_and_keeps_the_value() {
        check(
            "<?php\nclass SomeClass\n{\n    private $count = 0;\n\n    public function run()\n    {\n        return $this->count = 2;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run()\n    {\n        return 2;\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_typed_property_written_inside_an_expression_whose_value_it_may_coerce() {
        check(
            "<?php\nclass SomeClass\n{\n    private int $count = 0;\n\n    public function run()\n    {\n        return $this->count = '2';\n    }\n}",
            "<?php\nclass SomeClass\n{\n    private int $count = 0;\n\n    public function run()\n    {\n        return $this->count = '2';\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_property_written_inside_an_expression_with_a_variable_value() {
        check(
            "<?php\nclass SomeClass\n{\n    private $value;\n\n    public function run($input)\n    {\n        modify($this->value = $input);\n    }\n}",
            "<?php\nclass SomeClass\n{\n    private $value;\n\n    public function run($input)\n    {\n        modify($this->value = $input);\n    }\n}",
        );
    }

    #[test]
    fn removes_a_property_written_inside_an_expression_with_a_call_value() {
        check(
            "<?php\nclass SomeClass\n{\n    private Clock $now;\n\n    public function run()\n    {\n        setNow($this->now = now());\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run()\n    {\n        setNow(now());\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_scalar_typed_property_written_inside_an_expression_which_may_coerce_the_value() {
        check(
            "<?php\nclass SomeClass\n{\n    private int $count;\n\n    public function run()\n    {\n        return $this->count = '5';\n    }\n}",
            "<?php\nclass SomeClass\n{\n    private int $count;\n\n    public function run()\n    {\n        return $this->count = '5';\n    }\n}",
        );
    }

    #[test]
    fn removes_a_property_only_written_on_an_object_of_a_built_in_class() {
        check(
            "<?php\nclass SomeClass\n{\n    public \\stdClass $data;\n\n    private string $name;\n\n    public function run()\n    {\n        $this->data->name = 'value';\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public \\stdClass $data;\n\n    public function run()\n    {\n        $this->data->name = 'value';\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_property_fetched_on_an_object_of_another_class_in_a_non_final_class() {
        check(
            "<?php\nclass SomeClass\n{\n    public Other $other;\n\n    private string $name;\n\n    public function run()\n    {\n        return $this->other->name;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public Other $other;\n\n    private string $name;\n\n    public function run()\n    {\n        return $this->other->name;\n    }\n}",
        );
    }

    #[test]
    fn removes_a_property_whose_assigned_value_is_a_call_and_keeps_the_call_as_a_statement() {
        check(
            "<?php\nclass SomeClass\n{\n    private $connection;\n\n    public function __construct($factory)\n    {\n        $this->connection = (object) $factory->connect();\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function __construct($factory)\n    {\n        $factory->connect();\n    }\n}",
        );
    }

    #[test]
    fn removes_a_property_whose_assigned_value_is_a_new_and_keeps_the_new_as_a_statement() {
        check(
            "<?php\nclass SomeClass\n{\n    private $client;\n\n    public function __construct()\n    {\n        $this->client = new Client();\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function __construct()\n    {\n        new Client();\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_string_cast_which_may_call_tostring_on_the_kept_value() {
        check(
            "<?php\nclass SomeClass\n{\n    private $label;\n\n    public function __construct($item)\n    {\n        $this->label = (string) $item;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function __construct($item)\n    {\n        (string) $item;\n    }\n}",
        );
    }

    #[test]
    fn removes_the_whole_write_when_the_value_is_pure_once_its_inert_cast_is_gone() {
        check(
            "<?php\nclass SomeClass\n{\n    private $data;\n\n    public function __construct($input)\n    {\n        $this->data = (object) $input;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function __construct($input)\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_typed_property_whose_assigned_value_is_a_call_which_it_may_reject() {
        check(
            "<?php\nclass SomeClass\n{\n    private Client $client;\n\n    public function __construct($factory)\n    {\n        $this->client = $factory->create();\n    }\n}",
            "<?php\nclass SomeClass\n{\n    private Client $client;\n\n    public function __construct($factory)\n    {\n        $this->client = $factory->create();\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_property_written_in_a_chained_assignment() {
        check(
            "<?php\nclass SomeClass\n{\n    private $type;\n\n    public function run()\n    {\n        $this->type = $type = compute();\n\n        return $type;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    private $type;\n\n    public function run()\n    {\n        $this->type = $type = compute();\n\n        return $type;\n    }\n}",
        );
    }

    #[test]
    fn removes_an_unused_property_of_an_anonymous_class() {
        check(
            "<?php\n$object = new class\n{\n    private $value;\n\n    public function run()\n    {\n    }\n};",
            "<?php\n$object = new class\n{\n    public function run()\n    {\n    }\n};",
        );
    }

    #[test]
    fn keeps_a_read_property_of_an_anonymous_class() {
        check(
            "<?php\n$object = new class\n{\n    private $value;\n\n    public function run()\n    {\n        return $this->value;\n    }\n};",
            "<?php\n$object = new class\n{\n    private $value;\n\n    public function run()\n    {\n        return $this->value;\n    }\n};",
        );
    }

    #[test]
    fn keeps_a_property_used_in_a_property_hook() {
        let source = "<?php\nabstract class SomeClass\n{\n    private array $map = [];\n\n    protected array $items {\n        get => $this->map;\n        set (array $items) { $this->map = $items; }\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_grouped_properties() {
        check(
            "<?php\nclass SomeClass\n{\n    private $first, $second;\n}",
            "<?php\nclass SomeClass\n{\n    private $first, $second;\n}",
        );
    }
}
