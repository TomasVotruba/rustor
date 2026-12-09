//! Rewrites `static::` into `self::` for a constant, static property or static
//! method. Nothing can extend a final class, so late static binding always
//! lands on it: there a member the class declares static converts, and so does
//! one it does not declare at all when a parent or a trait may supply it. A
//! non-final class converts a member it declares final and - when the scanned
//! project proves nothing extends the class - a private one. Rector's
//! treatClassesAsFinal() makes every non-abstract class final here.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, Node, StmtClass};
use php_parser::visitor::nsresolver::attributes_resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token};

/// Replaces `static::` with `self::` on members of a final class.
#[derive(Default)]
pub struct ConvertStaticToSelf {
    class_registry: Option<Arc<Registry>>,
    treat_classes_as_final: bool,
}

impl ConvertStaticToSelf {
    pub fn new() -> Self {
        Self::default()
    }

    /// Also converts the private members of a non-final class the registry
    /// proves nothing extends.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        ConvertStaticToSelf {
            class_registry: Some(class_registry),
            treat_classes_as_final: false,
        }
    }

    /// Treats every non-abstract class as final, like Rector's
    /// treatClassesAsFinal().
    pub fn treat_classes_as_final(&mut self) {
        self.treat_classes_as_final = true;
    }

    fn treats_as_final(&self, class: &StmtClass<'_>) -> bool {
        self.treat_classes_as_final && !has_modifier(class.modifiers.as_deref(), "abstract")
    }

    /// Whether the class is named, known once to the registry, and extended
    /// by no scanned class.
    fn proved_not_extended(&self, class: &StmtClass<'_>) -> bool {
        let Some(class_registry) = &self.class_registry else {
            return false;
        };
        if class.name.is_none() || has_modifier(class.modifiers.as_deref(), "abstract") {
            return false;
        }
        attributes_resolved_name(&class.attributes)
            .is_some_and(|class_name| class_registry.is_unique(class_name) && !class_registry.is_extended(class_name))
    }
}

impl Rule for ConvertStaticToSelf {
    fn name(&self) -> &'static str {
        "convert-static-to-self"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            let mut declared = collect_members(class, self.treats_as_final(class));
            declared.converts_private = self.proved_not_extended(class);
            for statement in class.stmts.iter_mut().flatten() {
                changed |= rewrite_accesses(arena, statement, &declared);
            }
            true
        });
        changed
    }
}

/// How a class declares one of its members.
#[derive(Clone, Copy)]
struct Member {
    is_static: bool,
    is_final: bool,
    is_private: bool,
}

/// What a class declares: constants by exact name, properties by name and
/// methods by lowercased name, and whether `static::` on a member it does not
/// declare may convert.
#[derive(Default)]
struct Members {
    constants: HashMap<String, Member>,
    properties: HashMap<String, Member>,
    methods: HashMap<String, Member>,
    is_final_class: bool,
    converts_unknown: bool,
    /// Set for a class nothing extends.
    converts_private: bool,
}

impl Members {
    /// Whether `static::` on the named member may become `self::`.
    fn converts(&self, by_name: &HashMap<String, Member>, name: &str) -> bool {
        let Some(found) = by_name.get(name) else {
            return self.converts_unknown;
        };
        found.is_static && (self.is_final_class || found.is_final || (found.is_private && self.converts_private))
    }
}

fn member(modifiers: Option<&[Node<'_>]>, is_static: bool) -> Member {
    Member {
        is_static,
        is_final: has_modifier(modifiers, "final"),
        is_private: has_modifier(modifiers, "private"),
    }
}

fn collect_members(class: &StmtClass<'_>, treated_as_final: bool) -> Members {
    let mut declared = Members {
        is_final_class: treated_as_final || has_modifier(class.modifiers.as_deref(), "final"),
        ..Default::default()
    };
    for statement in class.stmts.iter().flatten() {
        match statement {
            Node::StmtTraitUse(_) => declared.converts_unknown = declared.is_final_class,
            Node::StmtClassConstList(list) => {
                let flags = member(list.modifiers.as_deref(), true);
                for constant in list.consts.iter().flatten() {
                    if let Node::StmtConstant(constant) = constant
                        && let Some(name) = identifier_name(constant.name.as_ref())
                    {
                        declared.constants.insert(name.to_string(), flags);
                    }
                }
            }
            Node::StmtPropertyList(list) => {
                let modifiers = list.modifiers.as_deref();
                let flags = member(modifiers, has_modifier(modifiers, "static"));
                for property in list.props.iter().flatten() {
                    if let Node::StmtProperty(property) = property
                        && let Some(name) = variable_name(property.var.as_ref())
                    {
                        declared.properties.insert(name.to_string(), flags);
                    }
                }
            }
            Node::StmtClassMethod(method) => {
                if let Some(name) = identifier_name(method.name.as_ref()) {
                    let modifiers = method.modifiers.as_deref();
                    declared.methods.insert(
                        name.to_lowercase(),
                        member(modifiers, has_modifier(modifiers, "static")),
                    );
                }
            }
            _ => {}
        }
    }
    if class.extends.is_some() {
        declared.converts_unknown = declared.is_final_class;
    }
    declared
}

/// Swaps `static` for `self` on every access to a declared member. A nested
/// anonymous class is its own scope, so only its arguments are visited.
fn rewrite_accesses<'a>(arena: &'a Arena, node: &mut Node<'a>, declared: &Members) -> bool {
    let mut changed = false;
    inspect_mut(node, &mut |child| {
        let (class, converts) = match child {
            Node::StmtClass(nested) => {
                for argument in nested.args.iter_mut().flatten() {
                    changed |= rewrite_accesses(arena, argument, declared);
                }
                return false;
            }
            Node::ExprClassConstFetch(fetch) => {
                let converts = identifier_name(fetch.r#const.as_ref())
                    .is_some_and(|name| declared.converts(&declared.constants, name));
                (&mut fetch.class, converts)
            }
            Node::ExprStaticPropertyFetch(fetch) => {
                let converts = variable_name(fetch.prop.as_ref())
                    .is_some_and(|name| declared.converts(&declared.properties, name));
                (&mut fetch.class, converts)
            }
            Node::ExprStaticCall(call) => {
                let converts = identifier_name(call.call.as_ref())
                    .is_some_and(|name| declared.converts(&declared.methods, &name.to_lowercase()));
                (&mut call.class, converts)
            }
            _ => return true,
        };
        if converts && is_static(class.as_ref()) {
            let trivia = class
                .as_ref()
                .and_then(leading_token)
                .and_then(|leading| leading.free_floating);
            *class = Some(classscope::keyword(arena, "self", trivia));
            changed = true;
        }
        true
    });
    changed
}

/// The name of a plain `$name` variable.
fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    match node {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()),
        _ => None,
    }
}

fn is_static(class: Option<&Node<'_>>) -> bool {
    matches!(class, Some(Node::Identifier(identifier)) if text(identifier.value).eq_ignore_ascii_case("static"))
}

fn has_modifier(modifiers: Option<&[Node<'_>]>, name: &str) -> bool {
    modifiers.unwrap_or_default().iter().any(|modifier| {
        matches!(modifier, Node::Identifier(identifier) if text(identifier.value).eq_ignore_ascii_case(name))
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::ConvertStaticToSelf;
    use rustor_base::classresolver::Registry;
    use rustor_base::testing::{assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        assert_rule(&ConvertStaticToSelf::new(), source, expected);
    }

    fn check_with_registry(source: &str, expected: &str) {
        let mut registry = Registry::new();
        with_root(source, |_, root| registry.collect(root));
        assert_rule(
            &ConvertStaticToSelf::with_registry(Arc::new(registry)),
            source,
            expected,
        );
    }

    #[test]
    fn replaces_static_access_to_declared_members_in_a_final_class() {
        check(
            "<?php\nfinal class Foo\n{\n    public const SUCCESS = 1;\n    private static $items = [];\n    public static function run() {}\n    public function execute()\n    {\n        static::run();\n        static::$items;\n        return static::SUCCESS;\n    }\n}",
            "<?php\nfinal class Foo\n{\n    public const SUCCESS = 1;\n    private static $items = [];\n    public static function run() {}\n    public function execute()\n    {\n        self::run();\n        self::$items;\n        return self::SUCCESS;\n    }\n}",
        );
    }

    #[test]
    fn matches_a_method_name_in_any_case() {
        check(
            "<?php\nfinal class Foo\n{\n    public static function Run() {}\n    public function execute()\n    {\n        static::run();\n    }\n}",
            "<?php\nfinal class Foo\n{\n    public static function Run() {}\n    public function execute()\n    {\n        self::run();\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_non_final_class() {
        let source = "<?php\nclass Foo\n{\n    private const BAR = 1;\n    public function execute()\n    {\n        return static::BAR;\n    }\n}";
        check(source, source);
    }

    #[test]
    fn replaces_members_a_final_class_may_inherit_from_its_parent() {
        check(
            "<?php\nfinal class Foo extends Bar\n{\n    public function execute()\n    {\n        static::run();\n        static::$items;\n        return static::SUCCESS;\n    }\n}",
            "<?php\nfinal class Foo extends Bar\n{\n    public function execute()\n    {\n        self::run();\n        self::$items;\n        return self::SUCCESS;\n    }\n}",
        );
    }

    #[test]
    fn replaces_members_a_final_class_may_take_from_a_trait() {
        check(
            "<?php\nfinal class Foo\n{\n    use Bar;\n    public function execute()\n    {\n        return static::run();\n    }\n}",
            "<?php\nfinal class Foo\n{\n    use Bar;\n    public function execute()\n    {\n        return self::run();\n    }\n}",
        );
    }

    #[test]
    fn keeps_unknown_members_of_a_final_class_with_no_parent_or_trait() {
        let source = "<?php\nfinal class Foo\n{\n    public function execute()\n    {\n        static::run();\n        static::$items;\n        return static::SUCCESS;\n    }\n}";
        check(source, source);
    }

    #[test]
    fn replaces_final_static_members_of_a_non_final_class() {
        check(
            "<?php\nclass Foo\n{\n    final public const BAR = 1;\n    final public static function run() {}\n    public function execute()\n    {\n        static::run();\n        return static::BAR;\n    }\n}",
            "<?php\nclass Foo\n{\n    final public const BAR = 1;\n    final public static function run() {}\n    public function execute()\n    {\n        self::run();\n        return self::BAR;\n    }\n}",
        );
    }

    #[test]
    fn keeps_non_final_inherited_and_non_static_final_members_of_a_non_final_class() {
        let source = "<?php\nclass Foo extends Bar\n{\n    public static function first() {}\n    private static function second() {}\n    final public function third() {}\n    public function execute()\n    {\n        static::first();\n        static::second();\n        static::third();\n        return static::SUCCESS;\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_non_static_members() {
        let source = "<?php\nfinal class Foo\n{\n    private $items = [];\n    private function run() {}\n    public function execute()\n    {\n        static::run();\n        static::$items;\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_dynamic_member_names_and_static_class() {
        let source = "<?php\nfinal class Foo\n{\n    public static function run() {}\n    public function execute($name)\n    {\n        static::{$name}();\n        static::$$name;\n        return static::class;\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_accesses_inside_a_nested_anonymous_class() {
        let source = "<?php\nfinal class Foo\n{\n    public const BAR = 1;\n    public function execute()\n    {\n        return new class {\n            public const BAR = 2;\n            public function get() { return static::BAR; }\n        };\n    }\n}";
        check(source, source);
    }

    #[test]
    fn converts_private_members_of_a_class_nothing_extends() {
        check_with_registry(
            "<?php\nclass Foo\n{\n    private const BAR = 1;\n    private static $items;\n    private static function run() {}\n    public const BAZ = 2;\n    public function execute()\n    {\n        static::BAR;\n        static::$items;\n        static::run();\n        static::BAZ;\n    }\n}",
            "<?php\nclass Foo\n{\n    private const BAR = 1;\n    private static $items;\n    private static function run() {}\n    public const BAZ = 2;\n    public function execute()\n    {\n        self::BAR;\n        self::$items;\n        self::run();\n        static::BAZ;\n    }\n}",
        );
    }

    #[test]
    fn keeps_private_members_of_a_class_another_one_extends() {
        let source = "<?php\nclass Foo\n{\n    private const BAR = 1;\n    public function execute()\n    {\n        static::BAR;\n    }\n}\nclass Child extends Foo\n{\n}";
        check_with_registry(source, source);
    }

    #[test]
    fn treats_classes_as_final() {
        let mut rule = ConvertStaticToSelf::new();
        rule.treat_classes_as_final();
        assert_rule(
            &rule,
            "<?php\nclass Foo\n{\n    public static function run()\n    {\n        return static::make();\n    }\n\n    public static function make()\n    {\n    }\n}",
            "<?php\nclass Foo\n{\n    public static function run()\n    {\n        return self::make();\n    }\n\n    public static function make()\n    {\n    }\n}",
        );
    }
}
