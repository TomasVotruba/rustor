//! Demotes a private promoted property its class never reads to a plain
//! parameter, keeping the constructor signature intact for its callers.
//! Classes that may reach properties without naming them - a dynamic fetch,
//! `get_object_vars($this)`, an array cast, magic accessors, a trait - are
//! left alone.

use std::collections::HashSet;

use php_parser::ast::{Arena, Node, Parameter, StmtClass};

use rustor_base::methodusage;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::{nodeutil, nodewalk};

/// Methods that reach or expose properties by a name the walk cannot see.
const MAGIC_METHODS: &[&str] = &["__get", "__isset", "__unset", "__sleep", "__serialize"];

/// Demotes private promoted properties nothing in the class reads.
pub struct RemoveUnusedPromotedProperty;

impl Rule for RemoveUnusedPromotedProperty {
    fn name(&self) -> &'static str {
        "remove-unused-promoted-property"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node
                && let Some(plan) = plan(class)
            {
                changed |= !plan.demote.is_empty();
                apply_plan(arena, class, plan);
            }
            true
        });
        changed
    }
}

/// The constructor's statement index and the parameters to demote.
struct Plan {
    constructor: usize,
    demote: Vec<usize>,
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
    let Some(Node::StmtStmtList(_)) = constructor.stmt.as_ref() else {
        return None;
    };
    let (property_names, opaque) = collect_property_usage(class);
    if opaque {
        return None;
    }

    // removing a parameter would break callers, so it only loses its property
    let demote = params
        .iter()
        .enumerate()
        .filter(|(_, param)| unused_private_promotion(param, &property_names).is_some())
        .map(|(index, _)| index)
        .collect();
    Some(Plan {
        constructor: constructor_index,
        demote,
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
    if parameter.hooks.is_some() || !has_modifier(parameter, "private") {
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

fn has_modifier(parameter: &Parameter<'_>, name: &str) -> bool {
    parameter.modifiers.iter().flatten().any(|modifier| {
        matches!(modifier, Node::Identifier(identifier) if nodeutil::text(identifier.value).eq_ignore_ascii_case(name))
    })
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
                        matches!(argument, Node::Argument(argument) if argument.expr.as_ref().is_some_and(is_this))
                    }) {
                        opaque = true;
                    }
                    None
                }
                Node::StmtForeach(foreach) => {
                    if foreach.expr.as_ref().is_some_and(is_this) {
                        opaque = true;
                    }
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

#[cfg(test)]
mod tests {
    use super::RemoveUnusedPromotedProperty;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveUnusedPromotedProperty, source, expected);
    }

    #[test]
    fn demotes_the_only_unused_promoted_property() {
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
    public function __construct(stdClass $someUnusedDependency)
    {
    }
}"#,
        );
    }

    #[test]
    fn demotes_a_trailing_unused_promoted_property_keeping_its_docblock_tag() {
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
    /**
     * @param non-empty-string $unused
     */
    public function __construct(
        private $usedDependency,
        $unused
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
    fn demotes_a_trailing_unused_promoted_property_keeping_order_and_trailing_comma() {
        check(
            "<?php\nclass TokenManager\n{\n\tpublic function __construct(\n\t\tprivate Helper $helper,\n\t\tprivate PermissionManager $permissionManager,\n\t\tprivate LoggerInterface $logger,\n\t) {\n\t}\n\n\tpublic function get()\n\t{\n\t\treturn $this->helper;\n\t}\n}",
            "<?php\nclass TokenManager\n{\n\tpublic function __construct(\n\t\tprivate Helper $helper,\n\t\tPermissionManager $permissionManager,\n\t\tLoggerInterface $logger,\n\t) {\n\t}\n\n\tpublic function get()\n\t{\n\t\treturn $this->helper;\n\t}\n}",
        );
    }

    #[test]
    fn demotes_an_unused_promoted_property_between_used_ones() {
        check(
            "<?php\nclass SomeClass\n{\n    public function __construct(private A $a, private readonly B $b, private C $c)\n    {\n    }\n\n    public function get()\n    {\n        return [$this->a, $this->c];\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function __construct(private A $a, B $b, private C $c)\n    {\n    }\n\n    public function get()\n    {\n        return [$this->a, $this->c];\n    }\n}",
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
