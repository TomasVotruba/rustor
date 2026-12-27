//! Ports Rector's AddParamTypeFromPropertyTypeRector: copies the native type
//! of a property onto the untyped parameter a method assigns to it with
//! `$this->property = $parameter`. Parameters assigned to several properties
//! take the union of their types. Requires PHP 7.4+.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClassMethod};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::methodparam::{add_type, may_accept};
use rustor_base::rule::internal::methodreturn::{file_registry, merge_types};
use rustor_base::rule::internal::nodeutil::{identifier_name, name_text, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::paramtypeguard;
use rustor_base::rule::internal::parentmethod::{self, method_address};

/// Types method parameters from the properties they are assigned to.
#[derive(Default)]
pub struct AddMethodPropertyParamType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl AddMethodPropertyParamType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddMethodPropertyParamType {
            php_version,
            class_registry: None,
        }
    }

    /// Reads parent classes from the project-wide registry.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        AddMethodPropertyParamType {
            php_version,
            class_registry: Some(class_registry),
        }
    }

    /// The types to add to the method's parameters, by position.
    fn method_types(
        &self,
        method: &StmtClassMethod<'_>,
        property_types: &HashMap<String, String>,
        has_parent_class_method: &dyn Fn() -> bool,
    ) -> Vec<(usize, String)> {
        let mut types = Vec::new();
        let Some(body @ Node::StmtStmtList(_)) = &method.stmt else {
            return types;
        };
        for (index, parameter) in method.params.iter().flatten().enumerate() {
            let Node::Parameter(parameter) = parameter else {
                continue;
            };
            if parameter.r#type.is_some() || parameter.variadic_tkn.is_some() || parameter.ampersand_tkn.is_some() {
                continue;
            }
            let Some(Node::ExprVariable(variable)) = &parameter.var else {
                continue;
            };
            let Some(name) = identifier_name(variable.name.as_ref()) else {
                continue;
            };
            if !paramtypeguard::is_legal(body, name) {
                continue;
            }
            let Some(type_name) = self.assigned_property_type(body, name, property_types) else {
                continue;
            };
            // a default of another type is a fatal error
            if parameter
                .default_value
                .as_ref()
                .is_some_and(|default| !may_accept(&type_name, default))
            {
                continue;
            }
            if has_parent_class_method() {
                return Vec::new();
            }
            types.push((index, type_name));
        }
        types
    }

    /// Joins the native types of every property the body assigns the
    /// parameter to; an untyped or unknown property is mixed, which no
    /// parameter type spells.
    fn assigned_property_type(
        &self,
        body: &Node<'_>,
        name: &str,
        property_types: &HashMap<String, String>,
    ) -> Option<String> {
        let mut type_names = Vec::new();
        let mut mixed = false;
        inspect(body, &mut |node| match node {
            Node::StmtClass(_) | Node::StmtFunction(_) => false,
            Node::ExprAssign(assign) => {
                let Some(property_name) = this_property_name(assign.var.as_ref()) else {
                    return true;
                };
                if !is_variable(assign.expr.as_ref(), name) {
                    return true;
                }
                match property_types.get(property_name) {
                    Some(type_name) => type_names.push(type_name.clone()),
                    None => mixed = true,
                }
                true
            }
            _ => true,
        });
        if mixed || type_names.is_empty() {
            return None;
        }
        merge_types(&type_names, self.php_version.as_ref())
    }
}

impl Rule for AddMethodPropertyParamType {
    fn name(&self) -> &'static str {
        "add-method-property-param-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 4)))
        {
            return false;
        }
        let file_wide;
        let class_registry = match self.class_registry.as_deref() {
            Some(class_registry) => class_registry,
            None => {
                file_wide = file_registry(root);
                &file_wide
            }
        };

        let mut decisions: HashMap<usize, Vec<(usize, String)>> = HashMap::new();
        inspect(root, &mut |owner| {
            let statements = match owner {
                Node::StmtClass(class) => class.stmts.as_deref(),
                Node::StmtTrait(trait_node) => trait_node.stmts.as_deref(),
                _ => return true,
            };
            let statements = statements.unwrap_or_default();
            let property_types = declared_property_types(statements);
            for statement in statements {
                let Node::StmtClassMethod(method) = statement else {
                    continue;
                };
                let has_parent_class_method =
                    || parentmethod::has_parent_class_method(method, Some(owner), class_registry);
                let types = self.method_types(method, &property_types, &has_parent_class_method);
                if !types.is_empty() {
                    decisions.insert(method_address(method), types);
                }
            }
            true
        });
        if decisions.is_empty() {
            return false;
        }

        inspect_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node
                && let Some(types) = decisions.get(&method_address(method))
            {
                for (index, type_name) in types {
                    if let Some(Node::Parameter(parameter)) =
                        method.params.as_mut().and_then(|params| params.get_mut(*index))
                    {
                        add_type(context.arena, parameter, type_name);
                    }
                }
            }
            true
        });
        true
    }
}

/// Each natively typed property, promoted ones included, mapped to its type as
/// a parameter type, class names fully qualified.
fn declared_property_types(statements: &[Node<'_>]) -> HashMap<String, String> {
    let mut types = HashMap::new();
    let mut add = |variable: Option<&Node<'_>>, type_node: Option<&Node<'_>>| {
        let (Some(Node::ExprVariable(variable)), Some(type_node)) = (variable, type_node) else {
            return;
        };
        let Some(name) = identifier_name(variable.name.as_ref()) else {
            return;
        };
        if let Some(type_text) = type_text(type_node) {
            types.insert(name.strip_prefix('$').unwrap_or(name).to_string(), type_text);
        }
    };
    for statement in statements {
        match statement {
            Node::StmtPropertyList(list) => {
                for property in list.props.iter().flatten() {
                    if let Node::StmtProperty(property) = property {
                        add(property.var.as_ref(), list.r#type.as_ref());
                    }
                }
            }
            Node::StmtClassMethod(method) => {
                for parameter in method.params.iter().flatten() {
                    if let Node::Parameter(parameter) = parameter
                        && !parameter.modifiers.as_deref().unwrap_or_default().is_empty()
                    {
                        add(parameter.var.as_ref(), parameter.r#type.as_ref());
                    }
                }
            }
            _ => {}
        }
    }
    types
}

/// A declared type with every class name fully qualified.
fn type_text(type_node: &Node<'_>) -> Option<String> {
    match type_node {
        Node::Identifier(identifier) => {
            let name = text(identifier.value);
            (!name.eq_ignore_ascii_case("mixed")).then(|| name.to_string())
        }
        Node::Nullable(nullable) => Some(format!("?{}", type_text(nullable.expr.as_ref()?)?)),
        Node::Union(union) => {
            let members = union
                .types
                .iter()
                .flatten()
                .map(type_text)
                .collect::<Option<Vec<_>>>()?;
            Some(members.join("|"))
        }
        Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_) => {
            let name = name_text(type_node);
            match name.to_lowercase().as_str() {
                "self" | "static" | "parent" | "mixed" => return None,
                "int" | "float" | "string" | "bool" | "array" | "iterable" | "object" | "callable" | "false"
                | "true" | "null"
                    if !matches!(type_node, Node::NameFullyQualified(_)) =>
                {
                    return Some(name);
                }
                _ => {}
            }
            let resolved = resolved_name(type_node)?;
            Some(format!("\\{}", resolved.strip_prefix('\\').unwrap_or(resolved)))
        }
        _ => None,
    }
}

/// The name of a `$this->name` fetch.
fn this_property_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprPropertyFetch(fetch)) = node else {
        return None;
    };
    if !is_variable(fetch.var.as_ref(), "$this") {
        return None;
    }
    identifier_name(fetch.prop.as_ref())
}

fn is_variable(node: Option<&Node<'_>>, name: &str) -> bool {
    matches!(node, Some(Node::ExprVariable(variable)) if identifier_name(variable.name.as_ref()) == Some(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&AddMethodPropertyParamType::default(), source, expected);
    }

    fn class(class_keyword: &str, properties: &str, signature: &str, body: &str, declaration: &[&str]) -> String {
        let extra = declaration.first().copied().unwrap_or_default();
        format!(
            "<?php\n{class_keyword} SomeClass{extra}\n{{\n    {properties}\n\n    {signature}\n    {{\n        {body}\n    }}\n}}"
        )
    }

    #[test]
    fn types_a_private_setter_from_a_scalar_property() {
        check(
            &class(
                "class",
                "private int $number;",
                "private function setNumber($number)",
                "$this->number = $number;",
                &[],
            ),
            &class(
                "class",
                "private int $number;",
                "private function setNumber(int $number)",
                "$this->number = $number;",
                &[],
            ),
        );
    }

    #[test]
    fn types_a_public_setter_from_a_nullable_property() {
        check(
            &class(
                "class",
                "public ?array $items;",
                "public function setItems($items): void",
                "$this->items = $items;",
                &[],
            ),
            &class(
                "class",
                "public ?array $items;",
                "public function setItems(?array $items): void",
                "$this->items = $items;",
                &[],
            ),
        );
    }

    #[test]
    fn types_a_constructor_from_a_class_property_fully_qualified() {
        check(
            &class(
                "final class",
                "private Logger $logger;",
                "public function __construct($logger)",
                "$this->logger = $logger;",
                &[],
            ),
            &class(
                "final class",
                "private Logger $logger;",
                "public function __construct(\\Logger $logger)",
                "$this->logger = $logger;",
                &[],
            ),
        );
    }

    #[test]
    fn types_a_parameter_used_elsewhere_and_assigned_after_other_code() {
        check(
            &class(
                "class",
                "private string $name;",
                "public function set($name)",
                "if ($this->locked) {\n            return;\n        }\n        $this->name = $name;\n        return $name;",
                &[],
            ),
            &class(
                "class",
                "private string $name;",
                "public function set(string $name)",
                "if ($this->locked) {\n            return;\n        }\n        $this->name = $name;\n        return $name;",
                &[],
            ),
        );
    }

    #[test]
    fn leaves_a_method_of_a_class_with_an_unknown_parent_untouched() {
        let source = &class(
            "final class",
            "private array $items;",
            "public function setItems($items)",
            "$this->items = $items;",
            &[" extends Base"],
        );
        check(source, source);
    }

    #[test]
    fn leaves_a_parameter_checked_in_an_if_condition_untouched() {
        let source = &class(
            "class",
            "private int $number;",
            "private function setNumber($number)",
            "if ($number !== null) {\n            $this->number = $number;\n        }",
            &[],
        );
        check(source, source);
    }

    #[test]
    fn leaves_a_reassigned_parameter_untouched() {
        let source = &class(
            "class",
            "private array $items;",
            "private function setItems($items)",
            "$items = $items ?: [];\n        $this->items = $items;",
            &[],
        );
        check(source, source);
    }

    #[test]
    fn leaves_an_untyped_property_untouched() {
        let source = &class(
            "class",
            "private $number;",
            "private function setNumber($number)",
            "$this->number = $number;",
            &[],
        );
        check(source, source);
    }

    #[test]
    fn skips_below_php74() {
        let source = class(
            "class",
            "private int $number;",
            "private function setNumber($number)",
            "$this->number = $number;",
            &[],
        );
        assert_rule(
            &AddMethodPropertyParamType::new(Some(Version::new(7, 3))),
            &source,
            &source,
        );
    }

    #[test]
    fn skips_a_default_the_property_type_does_not_accept() {
        for (property_type, default) in [
            ("array", "false"),
            ("string", "8080"),
            ("string", "-1"),
            ("string", "null"),
            ("\\DateTime", "null"),
            ("int", "1.5"),
        ] {
            let source = &class(
                "class",
                &format!("private {property_type} $value;"),
                &format!("private function setValue($value = {default})"),
                "$this->value = $value;",
                &[],
            );
            check(source, source);
        }
    }

    #[test]
    fn adds_the_type_accepting_the_default() {
        for (property_type, default) in [
            ("array", "[]"),
            ("float", "0"),
            ("?string", "null"),
            ("bool", "FALSE"),
            ("int|string", "-1"),
        ] {
            let with_signature = |signature: &str| {
                class(
                    "class",
                    &format!("private {property_type} $value;"),
                    signature,
                    "$this->value = $value;",
                    &[],
                )
            };
            check(
                &with_signature(&format!("private function setValue($value = {default})")),
                &with_signature(&format!(
                    "private function setValue({property_type} $value = {default})"
                )),
            );
        }
    }
}
