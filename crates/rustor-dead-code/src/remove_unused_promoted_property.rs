//! Drops a private promoted property its class never reads. The parameter
//! itself goes only while it trails the signature and the constructor body
//! never reads it; any other such parameter is demoted to a plain one instead.
//! Classes that may reach properties without naming them - a dynamic fetch,
//! `get_object_vars($this)`, an array cast, magic accessors, a trait - are
//! left alone.

use std::collections::HashSet;

use php_parser::ast::{Arena, Node, Parameter, StmtClass};

use rustor_base::methodusage;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::has_modifier_in;
use rustor_base::rule::internal::{includedfile, nodeutil, nodewalk, paramremove};

/// Methods that reach or expose properties by a name the walk cannot see.
const MAGIC_METHODS: &[&str] = &["__get", "__isset", "__unset", "__sleep", "__serialize"];

/// Functions that read the constructor's arguments without naming the parameter.
const SCOPE_READERS: &[&str] = &[
    "func_get_args",
    "func_get_arg",
    "func_num_args",
    "get_defined_vars",
    "compact",
];

/// Removes private promoted properties nothing in the class reads.
pub struct RemoveUnusedPromotedProperty;

impl Rule for RemoveUnusedPromotedProperty {
    fn name(&self) -> &'static str {
        "remove-unused-promoted-property"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["__construct"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node
                && let Some(plan) = plan(class)
                && !includedfile::has_included_file(class.stmts.as_deref().unwrap_or_default())
            {
                changed |= !plan.demote.is_empty() || !plan.remove.is_empty();
                apply_plan(arena, class, plan);
            }
            true
        });
        changed
    }
}

/// The constructor's statement index, the parameters to demote and those to
/// remove with their names.
struct Plan {
    constructor: usize,
    demote: Vec<usize>,
    remove: Vec<usize>,
    removed_names: HashSet<String>,
}

fn plan(class: &StmtClass<'_>) -> Option<Plan> {
    // an interface may declare the constructor, and an attribute may read it
    if class.attr_groups.as_ref().is_some_and(|groups| !groups.is_empty())
        || class
            .implements
            .as_ref()
            .is_some_and(|implements| !implements.is_empty())
    {
        return None;
    }
    let constructor_index = find_constructor(class)?;
    let Some(Node::StmtClassMethod(constructor)) = class.stmts.as_deref()?.get(constructor_index) else {
        return None;
    };
    let params = constructor.params.as_deref().unwrap_or_default();
    if params.is_empty() {
        return None;
    }
    let Some(body @ Node::StmtStmtList(_)) = constructor.stmt.as_ref() else {
        return None;
    };
    let (property_names, opaque) = collect_property_usage(class);
    if opaque {
        return None;
    }
    let variables = variable_usage(body);

    let mut demote = Vec::new();
    let mut remove = Vec::new();
    let mut trailing = true;
    for (index, param) in params.iter().enumerate().rev() {
        let Some(name) = unused_private_promotion(param, &property_names) else {
            trailing = false;
            continue;
        };
        if trailing && variables.as_ref().is_some_and(|names| !names.contains(name)) {
            remove.push(index);
            continue;
        }
        trailing = false;
        demote.push(index);
    }

    let mut removed_names: HashSet<String> = remove
        .iter()
        .map(|&index| parameter_name(&params[index]).to_string())
        .collect();
    if !paramremove::can_remove_param_tags(constructor, &removed_names) {
        demote.append(&mut remove);
        removed_names.clear();
    }
    Some(Plan {
        constructor: constructor_index,
        demote,
        remove,
        removed_names,
    })
}

fn apply_plan<'a>(arena: &'a Arena, class: &mut StmtClass<'a>, plan: Plan) {
    let Some(Node::StmtClassMethod(constructor)) =
        class.stmts.as_mut().and_then(|stmts| stmts.get_mut(plan.constructor))
    else {
        return;
    };
    for &index in &plan.demote {
        if let Some(Node::Parameter(parameter)) = constructor.params.as_mut().and_then(|params| params.get_mut(index)) {
            demote_parameter(arena, parameter);
        }
    }
    if !plan.remove.is_empty() {
        paramremove::remove_params(arena, constructor, &plan.remove);
        paramremove::remove_param_tags(arena, constructor, &plan.removed_names);
    }
}

/// The statement index of the class's last `__construct`, none for a class
/// using a trait, declaring property hooks or a magic accessor.
fn find_constructor(class: &StmtClass<'_>) -> Option<usize> {
    let mut constructor = None;
    for (index, statement) in class.stmts.iter().flatten().enumerate() {
        match statement {
            Node::StmtTraitUse(_) => return None,
            // a read in a property hook body stays unseen
            Node::StmtPropertyList(list) if list.hooks.is_some() => return None,
            Node::StmtClassMethod(method) => {
                let name = nodeutil::identifier_name(method.name.as_ref())
                    .unwrap_or_default()
                    .to_lowercase();
                if MAGIC_METHODS.contains(&name.as_str()) {
                    return None;
                }
                if name == "__construct" {
                    constructor = Some(index);
                }
            }
            _ => {}
        }
    }
    constructor
}

/// The variable name of a parameter that promotes a private property the
/// class never names.
fn unused_private_promotion<'a>(node: &Node<'a>, property_names: &HashSet<String>) -> Option<&'a str> {
    let Node::Parameter(parameter) = node else {
        return None;
    };
    if parameter.hooks.is_some() || !has_modifier_in(parameter.modifiers.as_deref(), "private") {
        return None;
    }
    let name = parameter_name(node);
    if name.is_empty()
        || property_names.contains(name.strip_prefix('$').unwrap_or(name))
        || !nodewalk::comment_text(node).is_empty()
    {
        return None;
    }
    Some(name)
}

fn parameter_name<'a>(node: &Node<'a>) -> &'a str {
    let Node::Parameter(parameter) = node else {
        return "";
    };
    let Some(Node::ExprVariable(variable)) = parameter.var.as_ref() else {
        return "";
    };
    nodeutil::identifier_name(variable.name.as_ref()).unwrap_or_default()
}

/// Drops the visibility and readonly modifiers, so the parameter no longer
/// declares a property. The first modifier's leading whitespace moves to the
/// token that now opens the parameter.
fn demote_parameter<'a>(arena: &'a Arena, parameter: &mut Parameter<'a>) {
    let leading = parameter
        .modifiers
        .as_deref()
        .and_then(|modifiers| modifiers.first())
        .and_then(nodewalk::leading_token);
    parameter.modifiers = None;
    if parameter.attr_groups.as_ref().is_some_and(|groups| !groups.is_empty()) {
        return;
    }
    let Some(leading) = leading else {
        return;
    };
    let trivia = leading.free_floating;
    let slot = if let Some(type_node) = parameter.r#type.as_mut() {
        Some(type_node)
    } else if parameter.ampersand_tkn.is_some() || parameter.variadic_tkn.is_some() {
        None
    } else {
        parameter.var.as_mut()
    };
    match slot {
        Some(node) => {
            if nodewalk::leading_token(node).is_some() {
                nodewalk::set_leading_trivia(arena, node, trivia);
            }
        }
        None => {
            let token = parameter.ampersand_tkn.as_mut().or(parameter.variadic_tkn.as_mut());
            if let Some(token) = token {
                *token = rustor_base::rule::internal::tokens::with_trivia(arena, token, trivia);
            }
        }
    }
}

/// Every property name the class body fetches or spells as a string, and
/// whether it may reach a property without naming it.
fn collect_property_usage(class: &StmtClass<'_>) -> (HashSet<String>, bool) {
    let mut names = HashSet::new();
    let mut opaque = false;
    for statement in class.stmts.iter().flatten() {
        nodewalk::inspect(statement, &mut |node| {
            let property = match node {
                Node::ExprPropertyFetch(fetch) => Some(fetch.prop.as_ref()),
                Node::ExprNullsafePropertyFetch(fetch) => Some(fetch.prop.as_ref()),
                Node::ScalarString(literal) => {
                    names.insert(methodusage::string_literal_value(literal.value.unwrap_or_default()));
                    None
                }
                Node::ScalarEncapsedStringPart(part) => {
                    names.insert(nodeutil::text(part.value).to_string());
                    None
                }
                Node::ExprCastArray(_) => {
                    opaque = true;
                    None
                }
                // a function handed `$this` itself may read every property
                Node::ExprFunctionCall(call) => {
                    if call.args.iter().flatten().any(|argument| {
                        matches!(argument, Node::Argument(argument) if argument.expr.as_ref().is_some_and(is_this_or_its_clone))
                    }) {
                        opaque = true;
                    }
                    None
                }
                Node::StmtForeach(foreach) => {
                    opaque |= foreach.expr.as_ref().is_some_and(is_this_or_its_clone);
                    None
                }
                // `$self = $this` lets the properties be read through the alias
                Node::ExprAssign(assign) => {
                    opaque |=
                        matches!(assign.var, Some(Node::ExprVariable(_))) && assign.expr.as_ref().is_some_and(is_this);
                    None
                }
                _ => None,
            };
            if let Some(property) = property {
                match nodeutil::identifier_name(property) {
                    Some(name) => {
                        names.insert(name.to_string());
                    }
                    None => opaque = true,
                }
            }
            true
        });
    }
    (names, opaque)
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

/// The variable names the constructor body reads, none when it may read a
/// parameter without naming it.
fn variable_usage<'a>(body: &Node<'a>) -> Option<HashSet<&'a str>> {
    let mut names = HashSet::new();
    let mut opaque = false;
    nodewalk::inspect(body, &mut |node| {
        match node {
            Node::ExprVariable(variable) => match nodeutil::identifier_name(variable.name.as_ref()) {
                Some(name) => {
                    names.insert(name);
                }
                None => opaque = true,
            },
            Node::ExprFunctionCall(call) => match call.function.as_ref() {
                Some(Node::Name(name)) if !name.parts.as_ref().is_none_or(|parts| parts.is_empty()) => {
                    if let Some(Node::NamePart(part)) = name.parts.as_deref().unwrap_or_default().last()
                        && SCOPE_READERS.contains(&nodeutil::text(part.value).to_lowercase().as_str())
                    {
                        opaque = true;
                    }
                }
                _ => opaque = true,
            },
            Node::ExprInclude(_)
            | Node::ExprIncludeOnce(_)
            | Node::ExprRequire(_)
            | Node::ExprRequireOnce(_)
            | Node::ExprEval(_) => opaque = true,
            _ => {}
        }
        true
    });
    (!opaque).then_some(names)
}

#[cfg(test)]
mod tests {
    use super::RemoveUnusedPromotedProperty;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveUnusedPromotedProperty, source, expected);
    }

    #[test]
    fn keeps_promoted_properties_of_a_class_that_includes_a_file() {
        for statement in [
            "require __DIR__ . '/template.php';",
            "return include 'template.php';",
            "echo (require_once 'template.php');",
        ] {
            let source = format!(
                "<?php\nclass SomeClass\n{{\n    public function __construct(private string $title)\n    {{\n    }}\n\n    public function render()\n    {{\n        {statement}\n    }}\n}}"
            );
            check(&source, &source);
        }
    }

    #[test]
    fn removes_a_promoted_property_of_a_class_that_assigns_an_included_file() {
        check(
            "<?php\nclass SomeClass\n{\n    public function __construct(private string $title)\n    {\n    }\n\n    public function run()\n    {\n        $config = include 'config.php';\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function __construct()\n    {\n    }\n\n    public function run()\n    {\n        $config = include 'config.php';\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_property_read_through_an_alias_or_a_clone() {
        for statement in [
            "$self = $this;",
            "foreach (clone $this as $value) {}",
            "array_walk(clone $this, $callback);",
        ] {
            let source = format!(
                "<?php\nclass SomeClass\n{{\n    public function __construct(private string $name)\n    {{\n    }}\n\n    public function run($callback)\n    {{\n        {statement}\n    }}\n}}"
            );
            check(&source, &source);
        }
    }

    #[test]
    fn drops_the_only_unused_promoted_property() {
        check(
            r#"<?php
class SomeClass
{
    public function __construct(private readonly stdClass $someUnusedDependency)
    {
    }
}"#,
            r#"<?php
class SomeClass
{
    public function __construct()
    {
    }
}"#,
        );
    }

    #[test]
    fn drops_a_trailing_unused_promoted_property_and_its_docblock_tag() {
        check(
            r#"<?php
class SomeClass
{
    /**
     * @param non-empty-string $unused
     */
    public function __construct(
        private $usedDependency,
        private $unused
    ) {
    }

    public function get()
    {
        return $this->usedDependency;
    }
}"#,
            r#"<?php
class SomeClass
{
    public function __construct(
        private $usedDependency
    ) {
    }

    public function get()
    {
        return $this->usedDependency;
    }
}"#,
        );
    }

    #[test]
    fn demotes_a_leading_unused_promoted_property_keeping_the_signature() {
        check(
            r#"<?php
class SomeClass
{
    public function __construct(
        private $unused,
        private $usedDependency
    ) {
    }

    public function get()
    {
        return $this->usedDependency;
    }
}"#,
            r#"<?php
class SomeClass
{
    public function __construct(
        $unused,
        private $usedDependency
    ) {
    }

    public function get()
    {
        return $this->usedDependency;
    }
}"#,
        );
    }

    #[test]
    fn demotes_a_promoted_property_whose_variable_the_constructor_reads() {
        check(
            r#"<?php
final class SomeClass
{
    public function __construct(
        private readonly string $usedDependency
    ) {
        echo $usedDependency;
    }
}"#,
            r#"<?php
final class SomeClass
{
    public function __construct(
        string $usedDependency
    ) {
        echo $usedDependency;
    }
}"#,
        );
    }

    #[test]
    fn skips_a_public_promoted_property() {
        check(
            "<?php\nclass SomeClass\n{\n    public function __construct(public readonly stdClass $unused)\n    {\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function __construct(public readonly stdClass $unused)\n    {\n    }\n}",
        );
    }

    #[test]
    fn skips_an_attributed_class() {
        check(
            "<?php\n#[\\Attribute]\nfinal class SomeClass\n{\n    public function __construct(private $unused)\n    {\n    }\n}",
            "<?php\n#[\\Attribute]\nfinal class SomeClass\n{\n    public function __construct(private $unused)\n    {\n    }\n}",
        );
    }

    #[test]
    fn skips_a_class_implementing_an_interface() {
        check(
            "<?php\nfinal class SomeClass implements SomeInterface\n{\n    public function __construct(private string $a)\n    {\n    }\n}",
            "<?php\nfinal class SomeClass implements SomeInterface\n{\n    public function __construct(private string $a)\n    {\n    }\n}",
        );
    }

    #[test]
    fn skips_a_class_reading_get_object_vars_this() {
        check(
            "<?php\nclass SomeClass\n{\n    public function __construct(private string $foo)\n    {\n    }\n\n    public function toArray(): array\n    {\n        return get_object_vars($this);\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function __construct(private string $foo)\n    {\n    }\n\n    public function toArray(): array\n    {\n        return get_object_vars($this);\n    }\n}",
        );
    }

    #[test]
    fn skips_a_property_read_in_a_property_hook() {
        check(
            "<?php\nfinal class SomeClass\n{\n    private int $sum {\n        get => $this->a;\n    }\n\n    public function __construct(private readonly int $a)\n    {\n    }\n}",
            "<?php\nfinal class SomeClass\n{\n    private int $sum {\n        get => $this->a;\n    }\n\n    public function __construct(private readonly int $a)\n    {\n    }\n}",
        );
    }

    #[test]
    fn skips_a_class_using_a_trait() {
        check(
            "<?php\nclass SomeClass\n{\n    use SomeTrait;\n\n    public function __construct(private $dependency)\n    {\n    }\n}",
            "<?php\nclass SomeClass\n{\n    use SomeTrait;\n\n    public function __construct(private $dependency)\n    {\n    }\n}",
        );
    }

    #[test]
    fn skips_a_class_with_a_magic_getter() {
        check(
            "<?php\nclass SomeClass\n{\n    public function __construct(private int $id)\n    {\n    }\n\n    public function __get(string $name)\n    {\n        return $this->{$name};\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function __construct(private int $id)\n    {\n    }\n\n    public function __get(string $name)\n    {\n        return $this->{$name};\n    }\n}",
        );
    }

    #[test]
    fn skips_a_class_with_a_dynamic_property_fetch() {
        check(
            "<?php\nclass SomeClass\n{\n    public function __construct(private int $id)\n    {\n    }\n\n    public function read(string $name)\n    {\n        return $this->$name;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function __construct(private int $id)\n    {\n    }\n\n    public function read(string $name)\n    {\n        return $this->$name;\n    }\n}",
        );
    }

    #[test]
    fn skips_a_property_named_in_a_string() {
        check(
            "<?php\nclass SomeClass\n{\n    public function __construct(private int $id)\n    {\n    }\n\n    public function has(): bool\n    {\n        return property_exists(self::class, 'id');\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function __construct(private int $id)\n    {\n    }\n\n    public function has(): bool\n    {\n        return property_exists(self::class, 'id');\n    }\n}",
        );
    }
}
