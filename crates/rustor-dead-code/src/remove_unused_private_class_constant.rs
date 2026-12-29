//! Drops a private class constant nothing in its class or enum fetches - as a
//! fetch, inside a string or in a comment. Classes that may fetch a constant
//! by a computed name, through reflection or from a used trait are left alone.

use std::collections::HashSet;

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::single_name_part;
use rustor_base::rule::internal::nodeutil::has_modifier_in;
use rustor_base::rule::internal::{includedfile, nodeutil, nodewalk};

/// Methods that read constants by a name the walk cannot see, lowercased.
const REFLECTION_METHODS: &[&str] = &[
    "getconstants",
    "getconstant",
    "getreflectionconstants",
    "getreflectionconstant",
];

/// Removes a private class constant its class never fetches.
pub struct RemoveUnusedPrivateClassConstant;

impl Rule for RemoveUnusedPrivateClassConstant {
    fn name(&self) -> &'static str {
        "remove-unused-private-class-constant"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["private"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let eligible = match node {
                // an anonymous class is skipped, as Rector does, and a
                // MyCLabs-style enum base reads its constants through reflection
                Node::StmtClass(class) => class.name.is_some() && !extends_enum_base(class.extends.as_ref()),
                Node::StmtEnum(_) => true,
                _ => return true,
            };
            if !eligible {
                return true;
            }
            let Some(unused) = unused_constants(node) else {
                return true;
            };
            if unused.is_empty() {
                return true;
            }
            let statements = match node {
                Node::StmtClass(class) => &mut class.stmts,
                Node::StmtEnum(enumeration) => &mut enumeration.stmts,
                _ => return true,
            };
            if let Some(statements) = statements
                && !includedfile::has_included_file(statements)
            {
                changed = true;
                nodewalk::remove_statements(arena, statements, &mut |statement| {
                    unused.contains(&(std::ptr::from_ref(statement.attributes()) as usize))
                });
            }
            true
        });
        changed
    }
}

/// The addresses of the unused private constant statements of a class, or
/// none when the class may reach a constant by a name the walk cannot see.
fn unused_constants(class_node: &Node<'_>) -> Option<HashSet<usize>> {
    let statements = match class_node {
        Node::StmtClass(class) => class.stmts.as_deref(),
        Node::StmtEnum(enumeration) => enumeration.stmts.as_deref(),
        _ => None,
    }
    .unwrap_or_default();
    if statements
        .iter()
        .any(|statement| matches!(statement, Node::StmtTraitUse(_)))
    {
        return None;
    }

    let mut fetched_names = HashSet::new();
    let mut string_literals = Vec::new();
    let mut dynamic = false;
    nodewalk::inspect(class_node, &mut |node| {
        match node {
            Node::ExprClassConstFetch(fetch) => match nodeutil::identifier_name(fetch.r#const.as_ref()) {
                Some(name) => {
                    fetched_names.insert(name);
                }
                None => dynamic = true,
            },
            Node::ScalarString(literal) => string_literals.push(nodeutil::text(literal.value)),
            Node::ScalarEncapsedStringPart(part) => string_literals.push(nodeutil::text(part.value)),
            Node::ExprFunctionCall(call) => {
                if let Some(part) = single_name_part(call.function.as_ref())
                    && nodeutil::text(part.value).eq_ignore_ascii_case("constant")
                    && let Some(first) = call.args.as_deref().unwrap_or_default().first()
                {
                    match first {
                        Node::Argument(argument) if matches!(argument.expr, Some(Node::ScalarString(_))) => {}
                        _ => dynamic = true,
                    }
                }
            }
            Node::ExprMethodCall(call) => dynamic |= is_reflection(call.method.as_ref()),
            Node::ExprNullsafeMethodCall(call) => dynamic |= is_reflection(call.method.as_ref()),
            _ => {}
        }
        true
    });
    if dynamic {
        return None;
    }

    let comments = nodewalk::comment_text(class_node);
    let mut comment_words = HashSet::new();
    let mut comment_prefixes = Vec::new();
    for word in words(&comments) {
        match word.strip_suffix('*') {
            Some(prefix) => comment_prefixes.push(prefix),
            None => {
                comment_words.insert(word);
            }
        }
    }

    let mut unused = HashSet::new();
    for statement in statements {
        let Some(name) = private_constant_name(statement) else {
            continue;
        };
        if fetched_names.contains(name)
            || comment_words.contains(name)
            || comment_prefixes.iter().any(|prefix| name.starts_with(prefix))
            || string_literals.iter().any(|literal| literal.contains(name))
        {
            continue;
        }
        unused.insert(std::ptr::from_ref(statement.attributes()) as usize);
    }
    Some(unused)
}

/// The identifiers of comment text, each with a trailing `*` when one follows,
/// catching a commented-out fetch or a `@return self::TYPE_*` docblock type.
fn words(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut words = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if !(bytes[index].is_ascii_alphabetic() || bytes[index] == b'_') {
            index += 1;
            continue;
        }
        let start = index;
        while index < bytes.len() && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'_') {
            index += 1;
        }
        if index < bytes.len() && bytes[index] == b'*' {
            index += 1;
        }
        words.push(&text[start..index]);
    }
    words
}

fn is_reflection(method: Option<&Node<'_>>) -> bool {
    nodeutil::identifier_name(method).is_some_and(|name| REFLECTION_METHODS.contains(&name.to_lowercase().as_str()))
}

/// The name of a private constant declared on its own; a grouped `private
/// const A = 1, B = 2;` is skipped, as Rector does.
fn private_constant_name<'a>(statement: &Node<'a>) -> Option<&'a str> {
    let Node::StmtClassConstList(list) = statement else {
        return None;
    };
    let is_private = has_modifier_in(list.modifiers.as_deref(), "private");
    if !is_private {
        return None;
    }
    match list.consts.as_deref() {
        Some([Node::StmtConstant(constant)]) => nodeutil::identifier_name(constant.name.as_ref()),
        _ => None,
    }
}

/// Whether the parent class name ends with "Enum".
fn extends_enum_base(extends: Option<&Node<'_>>) -> bool {
    let Some(Node::Name(name)) = extends else {
        return false;
    };
    matches!(name.parts.as_deref().unwrap_or_default().last(), Some(Node::NamePart(part))
        if nodeutil::text(part.value).ends_with("Enum"))
}

#[cfg(test)]
mod tests {
    use super::RemoveUnusedPrivateClassConstant;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveUnusedPrivateClassConstant, source, expected);
    }

    #[test]
    fn keeps_constants_of_a_class_that_includes_a_file() {
        for statement in [
            "require __DIR__ . '/template.php';",
            "return include 'template.php';",
            "echo (require_once 'template.php');",
        ] {
            let source = format!(
                "<?php\nclass SomeClass\n{{\n    private const TITLE = 'title';\n\n    public function render()\n    {{\n        {statement}\n    }}\n}}"
            );
            check(&source, &source);
        }
    }

    #[test]
    fn removes_a_constant_of_a_class_that_assigns_an_included_file() {
        check(
            "<?php\nclass SomeClass\n{\n    private const TITLE = 'title';\n\n    public function run()\n    {\n        $config = include 'config.php';\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run()\n    {\n        $config = include 'config.php';\n    }\n}",
        );
    }

    #[test]
    fn removes_a_private_constant_nothing_fetches() {
        check(
            "<?php\nclass SomeClass\n{\n    private const SOME_CONST = 'dead';\n\n    public function run()\n    {\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run()\n    {\n    }\n}",
        );
    }

    #[test]
    fn removes_an_unused_private_constant_from_an_enum() {
        check(
            "<?php\nenum Suit\n{\n    case Hearts;\n\n    private const UNUSED = 1;\n}",
            "<?php\nenum Suit\n{\n    case Hearts;\n}",
        );
    }

    #[test]
    fn removes_a_constant_only_another_unused_constant_fetched_keeping_that_one() {
        check(
            "<?php\nclass SomeClass\n{\n    private const FIRST = 1;\n\n    private const SECOND = self::FIRST;\n}",
            "<?php\nclass SomeClass\n{\n    private const FIRST = 1;\n}",
        );
    }

    #[test]
    fn keeps_a_constant_fetched_through_self() {
        check(
            "<?php\nclass SomeClass\n{\n    private const USED = 1;\n\n    public function run()\n    {\n        return self::USED;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    private const USED = 1;\n\n    public function run()\n    {\n        return self::USED;\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_constant_fetched_through_static_or_the_class_name() {
        check(
            "<?php\nclass SomeClass\n{\n    private const FIRST = 1;\n    private const SECOND = 2;\n\n    public function run()\n    {\n        return static::FIRST + SomeClass::SECOND;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    private const FIRST = 1;\n    private const SECOND = 2;\n\n    public function run()\n    {\n        return static::FIRST + SomeClass::SECOND;\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_constant_named_in_a_constant_string() {
        check(
            "<?php\nclass SomeClass\n{\n    private const USED = 1;\n\n    public function run()\n    {\n        return constant('self::USED');\n    }\n}",
            "<?php\nclass SomeClass\n{\n    private const USED = 1;\n\n    public function run()\n    {\n        return constant('self::USED');\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_constant_named_in_a_docblock_type() {
        check(
            "<?php\nclass SomeClass\n{\n    private const TYPE_A = 'a';\n\n    /**\n     * @return self::TYPE_*\n     */\n    public function run()\n    {\n    }\n}",
            "<?php\nclass SomeClass\n{\n    private const TYPE_A = 'a';\n\n    /**\n     * @return self::TYPE_*\n     */\n    public function run()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_constant_read_by_a_fully_qualified_constant_call() {
        let source = "<?php\nclass SomeClass\n{\n    private const UNUSED = 1;\n\n    public function run($name)\n    {\n        return \\constant('self::' . $name);\n    }\n}";
        assert_rule(&RemoveUnusedPrivateClassConstant, source, source);
    }

    #[test]
    fn keeps_every_constant_when_one_is_fetched_by_a_computed_name() {
        check(
            "<?php\nclass SomeClass\n{\n    private const UNUSED = 1;\n\n    public function run($name)\n    {\n        return constant(self::class . '::' . $name);\n    }\n}",
            "<?php\nclass SomeClass\n{\n    private const UNUSED = 1;\n\n    public function run($name)\n    {\n        return constant(self::class . '::' . $name);\n    }\n}",
        );
    }

    #[test]
    fn keeps_every_constant_when_the_class_reflects_its_constants() {
        check(
            "<?php\nclass SomeClass\n{\n    private const UNUSED = 1;\n\n    public function run()\n    {\n        return (new \\ReflectionClass($this))->getConstants();\n    }\n}",
            "<?php\nclass SomeClass\n{\n    private const UNUSED = 1;\n\n    public function run()\n    {\n        return (new \\ReflectionClass($this))->getConstants();\n    }\n}",
        );
    }

    #[test]
    fn keeps_every_constant_of_a_class_using_a_trait() {
        check(
            "<?php\nclass SomeClass\n{\n    use SomeTrait;\n\n    private const UNUSED = 1;\n}",
            "<?php\nclass SomeClass\n{\n    use SomeTrait;\n\n    private const UNUSED = 1;\n}",
        );
    }

    #[test]
    fn keeps_every_constant_of_a_class_extending_an_enum_base() {
        check(
            "<?php\nclass Status extends Enum\n{\n    private const ACTIVE = 'active';\n}",
            "<?php\nclass Status extends Enum\n{\n    private const ACTIVE = 'active';\n}",
        );
    }

    #[test]
    fn keeps_grouped_private_constants() {
        check(
            "<?php\nclass SomeClass\n{\n    private const FIRST = 1, SECOND = 2;\n}",
            "<?php\nclass SomeClass\n{\n    private const FIRST = 1, SECOND = 2;\n}",
        );
    }

    #[test]
    fn keeps_a_public_constant() {
        check(
            "<?php\nclass SomeClass\n{\n    public const UNUSED = 1;\n}",
            "<?php\nclass SomeClass\n{\n    public const UNUSED = 1;\n}",
        );
    }
}
