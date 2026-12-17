//! Adds a return type to a private method whose every return reads a natively
//! typed property declared in the same class (`$this->name`, `self::$name`,
//! `static::$name`), copying that property's type. Properties of different
//! types are joined into a union on PHP 8.0+. Requires PHP 7.4+.
//!
//! A lazy getter, `if ($this->x === null) { $this->x = new X(); } return
//! $this->x;` and nothing else, never returns null, so it drops the `?` off a
//! nullable property type - only in a final class that extends nothing, uses no
//! trait and declares no `__get`, and only for a property without hooks.
//! [`AddPrivateMethodPropertyReturnType::public_protected`] builds the sibling
//! typing public and protected methods, held back when they may be overridden.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass, StmtPropertyList, StmtReturn, StmtTrait};
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docclass;
use rustor_base::rule::internal::methodreturn;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect, token_text};

/// Types methods returning only typed properties of their own class.
#[derive(Default)]
pub struct AddPrivateMethodPropertyReturnType {
    php_version: Option<Version>,
    public_protected: bool,
    class_registry: Option<Arc<Registry>>,
}

impl AddPrivateMethodPropertyReturnType {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        AddPrivateMethodPropertyReturnType {
            php_version: Some(php_version),
            ..Self::default()
        }
    }

    /// Types public and protected methods, resolving subclasses against the
    /// registry. Without one only same-file subclasses are visible.
    pub fn public_protected(php_version: Option<Version>, class_registry: Option<Arc<Registry>>) -> Self {
        AddPrivateMethodPropertyReturnType {
            php_version,
            public_protected: true,
            class_registry,
        }
    }
}

impl Rule for AddPrivateMethodPropertyReturnType {
    fn name(&self) -> &'static str {
        if self.public_protected {
            "add-public-protected-method-property-return-type"
        } else {
            "add-private-method-property-return-type"
        }
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 4)))
        {
            return false;
        }

        let classes = collect_classes(root);
        let imports = docclass::collect(root);
        let php_version = self.php_version.as_ref();
        let resolve = |returns: &[&StmtReturn<'a>], body: &Node<'a>| -> Option<String> {
            // a generator's runtime return type is Generator, not what it returns
            if methodreturn::contains_yield(body) {
                return None;
            }
            let class = classes.get(&std::ptr::from_ref(body))?;
            let type_names = returns
                .iter()
                .map(|return_node| class.returned_property_type(return_node.expr.as_ref()))
                .collect::<Option<Vec<_>>>()?;
            let type_name = methodreturn::merge_types(&type_names, php_version)?;
            // mixed tells nothing a missing type does not
            if type_name.eq_ignore_ascii_case("mixed") {
                return None;
            }
            if let Some(non_nullable) = type_name.strip_prefix('?')
                && class.is_lazily_initialized(body, returns)
            {
                return Some(imports.qualify_type(non_nullable));
            }
            (!type_name.is_empty()).then(|| imports.qualify_type(&type_name))
        };
        let mut changed = false;
        let mut resolve = |returns: &[&StmtReturn<'a>], body: &Node<'a>| -> Option<String> {
            let type_name = resolve(returns, body);
            changed |= type_name.is_some();
            type_name
        };

        if !self.public_protected {
            methodreturn::type_methods(context.arena, root, &mut resolve);
            return changed;
        }
        let built;
        let class_registry = match &self.class_registry {
            Some(class_registry) => class_registry.as_ref(),
            None => {
                built = methodreturn::file_registry(root);
                &built
            }
        };
        let gate = methodreturn::public_protected_gate(root, class_registry);
        methodreturn::type_methods_matching(context.arena, root, &mut |method| gate(method), &mut resolve);
        changed
    }
}

/// One class declaration with the native type of each property it declares
/// itself, keyed by name without the `$`. An untyped property maps to "".
#[derive(Default)]
struct ClassInfo {
    instance_types: HashMap<String, String>,
    static_types: HashMap<String, String>,
    /// The instance properties declared without hooks, only for a class whose
    /// property reads yield exactly what was last assigned.
    plain_properties: HashSet<String>,
}

impl ClassInfo {
    /// Whether a method body is exactly the lazy getter of a plain property:
    /// `if ($this->name === null) { $this->name = new X(); } return
    /// $this->name;` or `$this->name ??= new X(); return $this->name;`.
    fn is_lazily_initialized<'a>(&self, body: &Node<'a>, returns: &[&StmtReturn<'a>]) -> bool {
        let Node::StmtStmtList(body) = body else {
            return false;
        };
        let [guard, Node::StmtReturn(last)] = body.stmts.as_deref().unwrap_or_default() else {
            return false;
        };
        let [return_node] = returns else {
            return false;
        };
        if !std::ptr::eq(&**last, *return_node) {
            return false;
        }
        let Some(name) = self.plain_property_name(return_node.expr.as_ref()) else {
            return false;
        };

        match guard {
            Node::StmtExpression(guard) => match &guard.expr {
                Some(Node::ExprAssignCoalesce(coalesce)) => {
                    self.is_property_named(coalesce.var.as_ref(), name) && is_new(coalesce.expr.as_ref())
                }
                _ => false,
            },
            Node::StmtIf(guard) => {
                if guard.else_if.as_ref().is_some_and(|else_if| !else_if.is_empty())
                    || guard.r#else.is_some()
                    || !self.is_null_check(guard.cond.as_ref(), name)
                {
                    return false;
                }
                let statement = match &guard.stmt {
                    Some(Node::StmtStmtList(list)) => match list.stmts.as_deref().unwrap_or_default() {
                        [statement] => statement,
                        _ => return false,
                    },
                    Some(statement) => statement,
                    None => return false,
                };
                let Node::StmtExpression(expression) = statement else {
                    return false;
                };
                match &expression.expr {
                    Some(Node::ExprAssign(assign)) => {
                        self.is_property_named(assign.var.as_ref(), name) && is_new(assign.expr.as_ref())
                    }
                    _ => false,
                }
            }
            _ => false,
        }
    }

    /// Whether a condition is `$this->name === null`, either way round.
    fn is_null_check(&self, condition: Option<&Node<'_>>, name: &str) -> bool {
        let Some(Node::ExprBinaryIdentical(identical)) = condition else {
            return false;
        };
        (self.is_property_named(identical.left.as_ref(), name) && is_null_constant(identical.right.as_ref()))
            || (self.is_property_named(identical.right.as_ref(), name) && is_null_constant(identical.left.as_ref()))
    }

    fn is_property_named(&self, expr: Option<&Node<'_>>, name: &str) -> bool {
        self.plain_property_name(expr) == Some(name)
    }

    /// The name of a `$this->name` fetch of a plain property.
    fn plain_property_name<'a>(&self, expr: Option<&Node<'a>>) -> Option<&'a str> {
        let Some(Node::ExprPropertyFetch(fetch)) = expr else {
            return None;
        };
        if !is_this_variable(fetch.var.as_ref()) {
            return None;
        }
        identifier_name(fetch.prop.as_ref()).filter(|name| self.plain_properties.contains(*name))
    }

    /// The declared type of a `$this->name` or `self::$name`/`static::$name`
    /// fetch of a property this class declares itself.
    fn returned_property_type(&self, expr: Option<&Node<'_>>) -> Option<String> {
        let type_name = match expr? {
            Node::ExprPropertyFetch(node) => {
                if !is_this_variable(node.var.as_ref()) {
                    return None;
                }
                self.instance_types.get(identifier_name(node.prop.as_ref())?)?
            }
            Node::ExprStaticPropertyFetch(node) => {
                if !is_self_or_static(node.class.as_ref()) {
                    return None;
                }
                self.static_types.get(variable_name(node.prop.as_ref())?)?
            }
            _ => return None,
        };
        (!type_name.is_empty()).then(|| type_name.clone())
    }

    fn add_property_list(&mut self, node: &StmtPropertyList<'_>) {
        let type_name = node
            .r#type
            .as_ref()
            .and_then(methodreturn::type_text)
            .unwrap_or_default();
        let target = if has_class_modifier(node.modifiers.as_deref(), "static") {
            &mut self.static_types
        } else {
            &mut self.instance_types
        };
        for property in node.props.iter().flatten() {
            if let Node::StmtProperty(property) = property
                && let Some(name) = variable_name(property.var.as_ref())
            {
                target.insert(name.to_string(), type_name.clone());
            }
        }
    }

    /// Records the constructor parameters that declare a property: those
    /// carrying a visibility or readonly modifier.
    fn add_promoted_properties(&mut self, method: &php_parser::ast::StmtClassMethod<'_>) {
        if !identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("__construct")) {
            return;
        }
        for parameter in method.params.iter().flatten() {
            let Node::Parameter(parameter) = parameter else {
                continue;
            };
            if parameter
                .modifiers
                .as_ref()
                .is_none_or(|modifiers| modifiers.is_empty())
            {
                continue;
            }
            let Some(name) = variable_name(parameter.var.as_ref()) else {
                continue;
            };
            let type_name = parameter
                .r#type
                .as_ref()
                .and_then(methodreturn::type_text)
                .unwrap_or_default();
            self.instance_types.insert(name.to_string(), type_name);
        }
    }
}

/// The class around each method body, keyed by the body's address.
fn collect_classes<'a>(root: &Node<'a>) -> HashMap<*const Node<'a>, Arc<ClassInfo>> {
    let mut classes = HashMap::new();
    inspect(root, &mut |node| {
        let (info, statements) = match node {
            Node::StmtClass(class) => (class_info(class), &class.stmts),
            Node::StmtTrait(declaration) => (trait_info(declaration), &declaration.stmts),
            _ => return true,
        };
        let info = Arc::new(info);
        for statement in statements.iter().flatten() {
            if let Node::StmtClassMethod(method) = statement
                && let Some(body) = &method.stmt
            {
                classes.insert(std::ptr::from_ref(body), Arc::clone(&info));
            }
        }
        true
    });
    classes
}

/// The static properties of a trait. Rector takes `$this` for mixed there, so instance ones stay out.
fn trait_info(declaration: &StmtTrait<'_>) -> ClassInfo {
    let mut info = ClassInfo::default();
    for statement in declaration.stmts.iter().flatten() {
        if let Node::StmtPropertyList(member) = statement {
            info.add_property_list(member);
        }
    }
    info.instance_types.clear();
    info
}

fn class_info(class: &StmtClass<'_>) -> ClassInfo {
    let mut info = ClassInfo::default();
    for statement in class.stmts.iter().flatten() {
        match statement {
            Node::StmtPropertyList(member) => info.add_property_list(member),
            Node::StmtClassMethod(member) => info.add_promoted_properties(member),
            _ => {}
        }
    }
    if reads_plainly(class) {
        info.plain_properties = plain_properties(class);
    }
    info
}

/// Whether a class guarantees a property read yields what was last assigned:
/// it cannot be extended, inherits nothing, uses no trait and declares no
/// `__get`.
fn reads_plainly(class: &StmtClass<'_>) -> bool {
    if class.extends.is_some() || (class.name.is_some() && !has_class_modifier(class.modifiers.as_deref(), "final")) {
        return false;
    }
    class.stmts.iter().flatten().all(|statement| match statement {
        Node::StmtTraitUse(_) => false,
        Node::StmtClassMethod(member) => {
            !identifier_name(member.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("__get"))
        }
        _ => true,
    })
}

/// The instance properties a class declares without hooks, which could compute
/// a read rather than return the stored value.
fn plain_properties(class: &StmtClass<'_>) -> HashSet<String> {
    let mut properties = HashSet::new();
    for statement in class.stmts.iter().flatten() {
        let Node::StmtPropertyList(list) = statement else {
            continue;
        };
        if list.hooks.is_some() || has_class_modifier(list.modifiers.as_deref(), "static") {
            continue;
        }
        for property in list.props.iter().flatten() {
            if let Node::StmtProperty(property) = property
                && let Some(name) = variable_name(property.var.as_ref())
            {
                properties.insert(name.to_string());
            }
        }
    }
    properties
}

fn has_class_modifier(modifiers: Option<&[Node<'_>]>, name: &str) -> bool {
    modifiers.unwrap_or_default().iter().any(|modifier| match modifier {
        Node::Identifier(identifier) => text(identifier.value).eq_ignore_ascii_case(name),
        _ => false,
    })
}

fn is_new(expr: Option<&Node<'_>>) -> bool {
    matches!(expr, Some(Node::ExprNew(_)))
}

fn is_null_constant(expr: Option<&Node<'_>>) -> bool {
    let Some(Node::ExprConstFetch(constant)) = expr else {
        return false;
    };
    constant.r#const.as_ref().is_some_and(|name| {
        let name = token_text(name);
        name.strip_prefix('\\').unwrap_or(&name).eq_ignore_ascii_case("null")
    })
}

fn is_this_variable(node: Option<&Node<'_>>) -> bool {
    let Some(Node::ExprVariable(variable)) = node else {
        return false;
    };
    identifier_name(variable.name.as_ref()) == Some("$this")
}

fn is_self_or_static(node: Option<&Node<'_>>) -> bool {
    // `self` parses as a Name, `static` as an Identifier
    if let Some(name) = identifier_name(node) {
        return name.eq_ignore_ascii_case("static");
    }
    let Some(Node::Name(name)) = node else {
        return false;
    };
    matches!(name.parts.as_deref(), Some([Node::NamePart(part)]) if text(part.value).eq_ignore_ascii_case("self"))
}

/// A variable's name without the leading `$`.
fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = node else {
        return None;
    };
    identifier_name(variable.name.as_ref()).map(|name| name.strip_prefix('$').unwrap_or(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    /// A class with the given members and a private get() method.
    fn getter(members: &str, return_type: &str, body: &str) -> String {
        format!(
            "<?php\nclass Person\n{{\n    {members}\n\n    private function get($x){return_type}\n    {{\n        {body}\n    }}\n}}"
        )
    }

    fn lazy_getter(class_declaration: &str, members: &str, return_type: &str, body: &str) -> String {
        lazy_getter_extends(class_declaration, members, return_type, body, "")
    }

    fn lazy_getter_extends(
        class_declaration: &str,
        members: &str,
        return_type: &str,
        body: &str,
        extends: &str,
    ) -> String {
        format!(
            "<?php\n{class_declaration} Person{extends}\n{{\n    {members}\n\n    private function get(){return_type}\n    {{\n        {body}\n    }}\n}}"
        )
    }

    /// A class whose given method returns a typed property, followed by any
    /// other declarations.
    fn public_getter(method: &str, others: &str) -> String {
        format!(
            "<?php\nclass Person\n{{\n    private int $age = 100;\n\n    {method}\n    {{\n        return $this->age;\n    }}\n}}\n{others}"
        )
    }

    #[test]
    fn types_from_a_typed_property() {
        assert_rule(
            &AddPrivateMethodPropertyReturnType::new(),
            &getter("private int $age = 100;", "", "return $this->age;"),
            &getter("private int $age = 100;", ": int", "return $this->age;"),
        );
    }

    #[test]
    fn copies_a_nullable_class_type_as_written() {
        assert_rule(
            &AddPrivateMethodPropertyReturnType::new(),
            &getter("private ?\\App\\Money $price = null;", "", "return $this->price;"),
            &getter(
                "private ?\\App\\Money $price = null;",
                ": ?\\App\\Money",
                "return $this->price;",
            ),
        );
    }

    #[test]
    fn copies_a_union_type() {
        assert_rule(
            &AddPrivateMethodPropertyReturnType::new(),
            &getter("private int|string $id;", "", "return $this->id;"),
            &getter("private int|string $id;", ": int|string", "return $this->id;"),
        );
    }

    #[test]
    fn copies_a_dnf_type() {
        assert_rule(
            &AddPrivateMethodPropertyReturnType::new(),
            &getter(
                "private (Countable&Traversable)|null $items;",
                "",
                "return $this->items;",
            ),
            &getter(
                "private (Countable&Traversable)|null $items;",
                r": (\Countable&\Traversable)|null",
                "return $this->items;",
            ),
        );
    }

    #[test]
    fn types_from_a_static_property_via_self() {
        assert_rule(
            &AddPrivateMethodPropertyReturnType::new(),
            &getter("private static array $cache = [];", "", "return self::$cache;"),
            &getter("private static array $cache = [];", ": array", "return self::$cache;"),
        );
    }

    #[test]
    fn types_from_a_static_property_via_static() {
        assert_rule(
            &AddPrivateMethodPropertyReturnType::new(),
            &getter("private static array $cache = [];", "", "return static::$cache;"),
            &getter("private static array $cache = [];", ": array", "return static::$cache;"),
        );
    }

    #[test]
    fn types_from_a_promoted_constructor_property() {
        assert_rule(
            &AddPrivateMethodPropertyReturnType::new(),
            &getter(
                "public function __construct(private string $name) {}",
                "",
                "return $this->name;",
            ),
            &getter(
                "public function __construct(private string $name) {}",
                ": string",
                "return $this->name;",
            ),
        );
    }

    #[test]
    fn types_when_every_return_reads_a_property_of_the_same_type() {
        assert_rule(
            &AddPrivateMethodPropertyReturnType::new(),
            &getter(
                "private string $first; private string $last;",
                "",
                "if ($this->first) { return $this->first; } return $this->last;",
            ),
            &getter(
                "private string $first; private string $last;",
                ": string",
                "if ($this->first) { return $this->first; } return $this->last;",
            ),
        );
    }

    #[test]
    fn joins_properties_of_different_types_into_a_union() {
        assert_rule(
            &AddPrivateMethodPropertyReturnType::new(),
            &getter(
                "private string $first; private ?int $last;",
                "",
                "if ($this->first) { return $this->first; } return $this->last;",
            ),
            &getter(
                "private string $first; private ?int $last;",
                ": string|int|null",
                "if ($this->first) { return $this->first; } return $this->last;",
            ),
        );
    }

    #[test]
    fn leaves_properties_of_a_type_php_rejects_in_a_union_untouched() {
        assert_rule(
            &AddPrivateMethodPropertyReturnType::new(),
            &getter(
                "private string $first; private mixed $last;",
                "",
                "if ($this->first) { return $this->first; } return $this->last;",
            ),
            &getter(
                "private string $first; private mixed $last;",
                "",
                "if ($this->first) { return $this->first; } return $this->last;",
            ),
        );
    }

    #[test]
    fn leaves_an_untyped_property_untouched() {
        assert_rule(
            &AddPrivateMethodPropertyReturnType::new(),
            &getter("private $age;", "", "return $this->age;"),
            &getter("private $age;", "", "return $this->age;"),
        );
    }

    #[test]
    fn leaves_a_mixed_property_untouched() {
        assert_rule(
            &AddPrivateMethodPropertyReturnType::new(),
            &getter("private mixed $value;", "", "return $this->value;"),
            &getter("private mixed $value;", "", "return $this->value;"),
        );
    }

    #[test]
    fn leaves_an_undeclared_possibly_inherited_property_untouched() {
        assert_rule(
            &AddPrivateMethodPropertyReturnType::new(),
            &getter("", "", "return $this->age;"),
            &getter("", "", "return $this->age;"),
        );
    }

    #[test]
    fn leaves_a_static_fetch_of_an_instance_property_untouched() {
        assert_rule(
            &AddPrivateMethodPropertyReturnType::new(),
            &getter("private int $age;", "", "return self::$age;"),
            &getter("private int $age;", "", "return self::$age;"),
        );
    }

    #[test]
    fn leaves_a_property_of_another_object_untouched() {
        assert_rule(
            &AddPrivateMethodPropertyReturnType::new(),
            &getter("private int $age;", "", "return $other->age;"),
            &getter("private int $age;", "", "return $other->age;"),
        );
    }

    #[test]
    fn leaves_a_mixed_return_untouched() {
        assert_rule(
            &AddPrivateMethodPropertyReturnType::new(),
            &getter("private int $age;", "", "if ($x) { return 5; } return $this->age;"),
            &getter("private int $age;", "", "if ($x) { return 5; } return $this->age;"),
        );
    }

    #[test]
    fn drops_null_from_a_property_the_getter_lazily_initializes() {
        assert_rule(
            &AddPrivateMethodPropertyReturnType::new(),
            &lazy_getter(
                "final class",
                "private ?Money $price = null;",
                "",
                "if ($this->price === null) {\n            $this->price = new Money();\n        }\n        return $this->price;",
            ),
            &lazy_getter(
                "final class",
                "private ?Money $price = null;",
                r": \Money",
                "if ($this->price === null) {\n            $this->price = new Money();\n        }\n        return $this->price;",
            ),
        );
    }

    #[test]
    fn drops_null_from_a_property_the_getter_lazily_initializes_by_null_coalescing() {
        assert_rule(
            &AddPrivateMethodPropertyReturnType::new(),
            &lazy_getter(
                "final class",
                "private ?Money $price = null;",
                "",
                "$this->price ??= new Money();\n        return $this->price;",
            ),
            &lazy_getter(
                "final class",
                "private ?Money $price = null;",
                r": \Money",
                "$this->price ??= new Money();\n        return $this->price;",
            ),
        );
    }

    #[test]
    fn keeps_null_when_the_class_can_be_extended() {
        assert_rule(
            &AddPrivateMethodPropertyReturnType::new(),
            &lazy_getter(
                "class",
                "private ?Money $price = null;",
                "",
                "if ($this->price === null) {\n            $this->price = new Money();\n        }\n        return $this->price;",
            ),
            &lazy_getter(
                "class",
                "private ?Money $price = null;",
                r": ?\Money",
                "if ($this->price === null) {\n            $this->price = new Money();\n        }\n        return $this->price;",
            ),
        );
    }

    #[test]
    fn keeps_null_when_the_class_has_a_parent() {
        assert_rule(
            &AddPrivateMethodPropertyReturnType::new(),
            &lazy_getter_extends(
                "final class",
                "private ?Money $price = null;",
                "",
                "if ($this->price === null) {\n            $this->price = new Money();\n        }\n        return $this->price;",
                " extends Model",
            ),
            &lazy_getter_extends(
                "final class",
                "private ?Money $price = null;",
                r": ?\Money",
                "if ($this->price === null) {\n            $this->price = new Money();\n        }\n        return $this->price;",
                " extends Model",
            ),
        );
    }

    #[test]
    fn keeps_null_when_the_class_declares_get() {
        assert_rule(
            &AddPrivateMethodPropertyReturnType::new(),
            &lazy_getter(
                "final class",
                "private ?Money $price = null;\n    public function __get($name) { return null; }",
                "",
                "if ($this->price === null) {\n            $this->price = new Money();\n        }\n        return $this->price;",
            ),
            &lazy_getter(
                "final class",
                "private ?Money $price = null;\n    public function __get($name) { return null; }",
                r": ?\Money",
                "if ($this->price === null) {\n            $this->price = new Money();\n        }\n        return $this->price;",
            ),
        );
    }

    #[test]
    fn keeps_null_when_the_class_uses_a_trait() {
        assert_rule(
            &AddPrivateMethodPropertyReturnType::new(),
            &lazy_getter(
                "final class",
                "use MagicGetter;\n    private ?Money $price = null;",
                "",
                "if ($this->price === null) {\n            $this->price = new Money();\n        }\n        return $this->price;",
            ),
            &lazy_getter(
                "final class",
                "use MagicGetter;\n    private ?Money $price = null;",
                r": ?\Money",
                "if ($this->price === null) {\n            $this->price = new Money();\n        }\n        return $this->price;",
            ),
        );
    }

    #[test]
    fn keeps_null_when_the_guard_assigns_something_other_than_a_new_object() {
        assert_rule(
            &AddPrivateMethodPropertyReturnType::new(),
            &lazy_getter(
                "final class",
                "private ?Money $price = null;",
                "",
                "if ($this->price === null) {\n            $this->price = $this->load();\n        }\n        return $this->price;",
            ),
            &lazy_getter(
                "final class",
                "private ?Money $price = null;",
                r": ?\Money",
                "if ($this->price === null) {\n            $this->price = $this->load();\n        }\n        return $this->price;",
            ),
        );
    }

    #[test]
    fn keeps_null_when_the_guard_does_more_than_assign() {
        assert_rule(
            &AddPrivateMethodPropertyReturnType::new(),
            &lazy_getter(
                "final class",
                "private ?Money $price = null;",
                "",
                "if ($this->price === null) {\n            $this->price = new Money();\n            $this->reset();\n        }\n        return $this->price;",
            ),
            &lazy_getter(
                "final class",
                "private ?Money $price = null;",
                r": ?\Money",
                "if ($this->price === null) {\n            $this->price = new Money();\n            $this->reset();\n        }\n        return $this->price;",
            ),
        );
    }

    #[test]
    fn keeps_null_when_the_guard_checks_another_property() {
        assert_rule(
            &AddPrivateMethodPropertyReturnType::new(),
            &lazy_getter(
                "final class",
                "private ?Money $price = null;\n    private ?Money $cost = null;",
                "",
                "if ($this->cost === null) {\n            $this->price = new Money();\n        }\n        return $this->price;",
            ),
            &lazy_getter(
                "final class",
                "private ?Money $price = null;\n    private ?Money $cost = null;",
                r": ?\Money",
                "if ($this->cost === null) {\n            $this->price = new Money();\n        }\n        return $this->price;",
            ),
        );
    }

    #[test]
    fn keeps_null_when_the_property_has_hooks() {
        assert_rule(
            &AddPrivateMethodPropertyReturnType::new(),
            &lazy_getter(
                "final class",
                "private ?Money $price = null { get => null; }",
                "",
                "if ($this->price === null) {\n            $this->price = new Money();\n        }\n        return $this->price;",
            ),
            &lazy_getter(
                "final class",
                "private ?Money $price = null { get => null; }",
                r": ?\Money",
                "if ($this->price === null) {\n            $this->price = new Money();\n        }\n        return $this->price;",
            ),
        );
    }

    #[test]
    fn leaves_untyped_when_a_path_falls_through() {
        assert_rule(
            &AddPrivateMethodPropertyReturnType::new(),
            &getter("private int $age;", "", "if ($x) { return $this->age; }"),
            &getter("private int $age;", "", "if ($x) { return $this->age; }"),
        );
    }

    #[test]
    fn leaves_a_public_method_untouched() {
        assert_rule(
            &AddPrivateMethodPropertyReturnType::new(),
            r#"<?php
class Person
{
    private int $age;

    public function get()
    {
        return $this->age;
    }
}"#,
            r#"<?php
class Person
{
    private int $age;

    public function get()
    {
        return $this->age;
    }
}"#,
        );
    }

    #[test]
    fn reads_the_anonymous_class_s_own_properties() {
        assert_rule(
            &AddPrivateMethodPropertyReturnType::new(),
            r#"<?php
class Person
{
    private int $age;

    public function build()
    {
        return new class {
            private string $age;

            private function get()
            {
                return $this->age;
            }
        };
    }
}"#,
            r#"<?php
class Person
{
    private int $age;

    public function build()
    {
        return new class {
            private string $age;

            private function get(): string
            {
                return $this->age;
            }
        };
    }
}"#,
        );
    }

    #[test]
    fn public_protected_types_a_public_method() {
        assert_rule(
            &AddPrivateMethodPropertyReturnType::public_protected(None, None),
            &public_getter("public function get()", ""),
            &public_getter("public function get(): int", ""),
        );
    }

    #[test]
    fn public_protected_types_a_protected_method() {
        assert_rule(
            &AddPrivateMethodPropertyReturnType::public_protected(None, None),
            &public_getter("protected function get()", ""),
            &public_getter("protected function get(): int", ""),
        );
    }

    #[test]
    fn public_protected_leaves_a_private_method_to_the_private_rule() {
        assert_rule(
            &AddPrivateMethodPropertyReturnType::public_protected(None, None),
            &public_getter("private function get()", ""),
            &public_getter("private function get()", ""),
        );
    }

    #[test]
    fn public_protected_leaves_a_method_a_subclass_overrides_untouched() {
        assert_rule(
            &AddPrivateMethodPropertyReturnType::public_protected(None, None),
            &public_getter(
                "public function get()",
                "class Child extends Person { public function get() { return 'x'; } }",
            ),
            &public_getter(
                "public function get()",
                "class Child extends Person { public function get() { return 'x'; } }",
            ),
        );
    }

    #[test]
    fn skips_below_php74() {
        let source = getter("private int $age;", "", "return $this->age;");
        assert_rule(
            &AddPrivateMethodPropertyReturnType::with_version(Version::new(7, 3)),
            &source,
            &source,
        );
    }

    #[test]
    fn skips_union_below_php80() {
        let source = getter(
            "private string $first; private int $last;",
            "",
            "if ($this->first) { return $this->first; } return $this->last;",
        );
        assert_rule(
            &AddPrivateMethodPropertyReturnType::with_version(Version::new(7, 4)),
            &source,
            &source,
        );
    }

    #[test]
    fn types_only_a_static_property_read_in_a_trait() {
        assert_rule(
            &AddPrivateMethodPropertyReturnType::public_protected(None, None),
            "<?php\ntrait Counts\n{\n    private static int $all = 0;\n    private int $own = 0;\n    public function all()\n    {\n        return self::$all;\n    }\n    public function own()\n    {\n        return $this->own;\n    }\n}",
            "<?php\ntrait Counts\n{\n    private static int $all = 0;\n    private int $own = 0;\n    public function all(): int\n    {\n        return self::$all;\n    }\n    public function own()\n    {\n        return $this->own;\n    }\n}",
        );
    }
}
