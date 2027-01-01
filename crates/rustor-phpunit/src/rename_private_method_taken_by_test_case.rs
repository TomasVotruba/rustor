//! Renames a private method of a test case whose name PHPUnit's TestCase takes since PHPUnit 10, e.g. `status()` to
//! `statusOf()`: redeclaring it is a fatal error.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, Node, StmtClass};
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classmember::{methods, methods_mut};
use rustor_base::rule::internal::localcallee::{self, is_this};
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name, name_text, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::phpunit::{TestClasses, array_items, array_items_mut, call_name, rename_call};
use rustor_base::rule::internal::tokens;

/// The public and protected methods TestCase has in PHPUnit 10.5 to 12.5 and had not in 9.6.
const TEST_CASE_METHODS: &[&str] = &[
    "createConfiguredStub",
    "createMockForIntersectionOfInterfaces",
    "createStubForIntersectionOfInterfaces",
    "dataSetAsString",
    "dataSetAsStringWithData",
    "dependencyInput",
    "expectErrorLog",
    "expectsOutput",
    "expectUserDeprecationMessage",
    "expectUserDeprecationMessageMatches",
    "getStubBuilder",
    "groups",
    "hasDependencyInput",
    "hasUnexpectedOutput",
    "invokeTestMethod",
    "name",
    "nameWithDataSet",
    "numberOfAssertionsPerformed",
    "output",
    "provideAdditionalInformation",
    "providedData",
    "registerFailureType",
    "registerMockObjectsFromTestArgumentsRecursively",
    "result",
    "setBackupGlobalsExcludeList",
    "setBackupStaticProperties",
    "setBackupStaticPropertiesExcludeList",
    "setData",
    "size",
    "status",
    "transformException",
    "valueObjectForEvents",
    "wasPrepared",
];

const SUFFIX: &str = "Of";

/// The new names of a class by the lowercased old ones.
type Renames = HashMap<String, String>;

/// Has no counterpart in Rector. A call from a trait the class uses is not seen.
#[derive(Default)]
pub struct RenamePrivateMethodTakenByTestCase {
    class_registry: Option<Arc<Registry>>,
}

impl RenamePrivateMethodTakenByTestCase {
    /// Resolves the test case ancestry and the taken names against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }

    fn renames(&self, class: &StmtClass<'_>) -> Renames {
        methods(class)
            .into_iter()
            .filter(|method| has_modifier(method, "private"))
            .filter_map(|method| identifier_name(method.name.as_ref()))
            .filter(|name| TEST_CASE_METHODS.iter().any(|taken| taken.eq_ignore_ascii_case(name)))
            .map(|name| (name.to_ascii_lowercase(), format!("{name}{SUFFIX}")))
            .filter(|(old_name, new_name)| !self.is_used_elsewhere(class, old_name, new_name))
            .collect()
    }

    /// Whether a used trait asks for the method, or the class, a used trait, a parent or a child has the new name.
    fn is_used_elsewhere(&self, class: &StmtClass<'_>, old_name: &str, new_name: &str) -> bool {
        if localcallee::method(class, new_name).is_some() {
            return true;
        }
        let (Some(registry), Some(class_fqn)) = (&self.class_registry, attributes_resolved_name(&class.attributes))
        else {
            return false;
        };
        registry.used_trait_declares_method(class_fqn, old_name)
            || registry.used_trait_declares_method(class_fqn, new_name)
            || registry.overrides_inherited_method(class_fqn, new_name)
            || registry.descendant_declares_method(class_fqn, new_name).0
    }
}

impl Rule for RenamePrivateMethodTakenByTestCase {
    fn name(&self) -> &'static str {
        "rename-private-method-taken-by-test-case"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["private"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let mut renames_by_class = HashMap::new();
        inspect(root, &mut |node| {
            if let Node::StmtClass(class) = node
                && test_classes.is_test_case(class)
            {
                let renames = self.renames(class);
                if !renames.is_empty() {
                    renames_by_class.insert(&**class as *const StmtClass<'_> as usize, renames);
                }
            }
            true
        });
        if renames_by_class.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node
                && let Some(renames) = renames_by_class.get(&(&**class as *const StmtClass<'_> as usize))
            {
                rename_in_class(context.arena, class, renames);
            }
            true
        });
        true
    }
}

fn rename_in_class<'a>(arena: &'a Arena, class: &mut StmtClass<'a>, renames: &Renames) {
    let class_fqn = attributes_resolved_name(&class.attributes);
    for method in methods_mut(class) {
        if let Some(Node::Identifier(name)) = &mut method.name
            && let Some(new_name) = renames.get(&text(name.value).to_ascii_lowercase())
        {
            let value: &'a str = arena.alloc_str(new_name);
            name.value = Some(value.as_bytes());
            name.identifier_tkn = name.identifier_tkn.map(|token| tokens::with_value(arena, token, value));
        }
    }
    for statement in class.stmts.iter_mut().flatten() {
        rename_uses(arena, statement, class_fqn, renames);
    }
}

/// Renames the calls and array callables under node. A nested anonymous class is another `$this`, its constructor
/// arguments are not.
fn rename_uses<'a>(arena: &'a Arena, node: &mut Node<'a>, class_fqn: Option<&str>, renames: &Renames) {
    inspect_mut(node, &mut |node| {
        match node {
            Node::StmtClass(class) => {
                for argument in class.args.iter_mut().flatten() {
                    rename_uses(arena, argument, class_fqn, renames);
                }
                return false;
            }
            Node::ExprArray(array) => {
                if let [object, _] = array_items(array)
                    && item_value(object).is_some_and(|object| is_own_object(object, class_fqn))
                    && let [_, Node::ExprArrayItem(method)] = array_items_mut(array)
                    && method.key.is_none()
                {
                    rename_string(arena, method.val.as_mut(), renames);
                }
            }
            _ => {
                if is_own_call(node, class_fqn)
                    && let Some(new_name) = call_name(node).and_then(|name| renames.get(&name.to_ascii_lowercase()))
                {
                    rename_call(arena, node, new_name);
                }
            }
        }
        true
    });
}

/// The value of an array item without a key.
fn item_value<'t, 'a>(item: &'t Node<'a>) -> Option<&'t Node<'a>> {
    match item {
        Node::ExprArrayItem(item) if item.key.is_none() => item.val.as_ref(),
        _ => None,
    }
}

fn is_own_call(node: &Node<'_>, class_fqn: Option<&str>) -> bool {
    match node {
        Node::ExprMethodCall(call) => is_this(call.var.as_ref()),
        Node::ExprNullsafeMethodCall(call) => is_this(call.var.as_ref()),
        Node::ExprStaticCall(call) => is_own_class(call.class.as_ref(), class_fqn),
        _ => false,
    }
}

/// Whether the first item of an array callable is the test case: `$this`, `self::class`, `__CLASS__`, ...
fn is_own_object(node: &Node<'_>, class_fqn: Option<&str>) -> bool {
    match node {
        Node::ScalarMagicConstant(constant) => text(constant.value).eq_ignore_ascii_case("__CLASS__"),
        Node::ExprClassConstFetch(fetch) => {
            identifier_name(fetch.r#const.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("class"))
                && is_own_class(fetch.class.as_ref(), class_fqn)
        }
        _ => is_this(Some(node)),
    }
}

/// Whether the class is `self`, `static` or the class by its name; `parent` is not.
fn is_own_class(class: Option<&Node<'_>>, class_fqn: Option<&str>) -> bool {
    let Some(class) = class else {
        return false;
    };
    let name = match class {
        Node::Identifier(name) => text(name.value).to_string(),
        _ => name_text(class),
    };
    name.eq_ignore_ascii_case("self")
        || name.eq_ignore_ascii_case("static")
        || class_fqn
            .is_some_and(|class_fqn| resolved_name(class).is_some_and(|name| name.eq_ignore_ascii_case(class_fqn)))
}

fn rename_string<'a>(arena: &'a Arena, node: Option<&mut Node<'a>>, renames: &Renames) {
    let Some(Node::ScalarString(string)) = node else {
        return;
    };
    let literal = text(string.value);
    let (Some(quote), Some(name)) = (literal.get(..1), literal.get(1..literal.len().saturating_sub(1))) else {
        return;
    };
    if let Some(new_name) = renames.get(&name.to_ascii_lowercase()) {
        let value: &'a str = arena.alloc_str(&format!("{quote}{new_name}{quote}"));
        string.value = Some(value.as_bytes());
        string.string_tkn = string.string_tkn.map(|token| tokens::with_value(arena, token, value));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, registry};

    fn test_case(body: &str) -> String {
        format!(
            "<?php\nnamespace App\\Tests;\n\nuse PHPUnit\\Framework\\TestCase;\n\nfinal class SomeTest extends TestCase\n{{\n{body}}}\n"
        )
    }

    fn assert_changed(source: &str, expected: &str) {
        assert_rule(&RenamePrivateMethodTakenByTestCase::default(), source, expected);
    }

    #[test]
    fn renames_methods_and_their_calls() {
        assert_changed(
            &test_case(
                r#"    public function test()
    {
        self::assertSame('active', self::status(1), 'status');
        self::assertSame([], $this->groups(['by' => 'name']));
        array_map(static fn (int $id) => static::status($id), [1]);
        array_map(self::status(...), [SomeTest::STATUS() => SomeTest::status(2)]);
        $this->reports()->groups([]);
        parent::status();
        Other::status(1);
    }

    private static function status(int $id): string
    {
    }

    /** The groups */
    private function groups(array $params): array
    {
        return $this->controller->groups($params);
    }
"#,
            ),
            &test_case(
                r#"    public function test()
    {
        self::assertSame('active', self::statusOf(1), 'status');
        self::assertSame([], $this->groupsOf(['by' => 'name']));
        array_map(static fn (int $id) => static::statusOf($id), [1]);
        array_map(self::statusOf(...), [SomeTest::statusOf() => SomeTest::statusOf(2)]);
        $this->reports()->groups([]);
        parent::status();
        Other::status(1);
    }

    private static function statusOf(int $id): string
    {
    }

    /** The groups */
    private function groupsOf(array $params): array
    {
        return $this->controller->groups($params);
    }
"#,
            ),
        );
    }

    #[test]
    fn renames_array_callables() {
        assert_changed(
            &test_case(
                r#"    public function test()
    {
        array_map([$this, 'name'], [1]);
        array_map([self::class, "name"], [1]);
        array_map([__CLASS__, 'name',], [1]);
        array_map([$other, 'name'], [1]);
        $row = ['id', 'name'];
        $map = ['a' => $this, 'b' => 'name'];
    }

    private function name(int $id): string
    {
    }
"#,
            ),
            &test_case(
                r#"    public function test()
    {
        array_map([$this, 'nameOf'], [1]);
        array_map([self::class, "nameOf"], [1]);
        array_map([__CLASS__, 'nameOf',], [1]);
        array_map([$other, 'name'], [1]);
        $row = ['id', 'name'];
        $map = ['a' => $this, 'b' => 'name'];
    }

    private function nameOf(int $id): string
    {
    }
"#,
            ),
        );
    }

    #[test]
    fn keeps_calls_of_a_nested_class() {
        assert_changed(
            &test_case(
                r#"    public function test()
    {
        new class($this->output()) {
            public function run()
            {
                return $this->output();
            }

            private function output()
            {
            }
        };
    }

    private function output()
    {
    }
"#,
            ),
            &test_case(
                r#"    public function test()
    {
        new class($this->outputOf()) {
            public function run()
            {
                return $this->output();
            }

            private function output()
            {
            }
        };
    }

    private function outputOf()
    {
    }
"#,
            ),
        );
    }

    #[test]
    fn skips() {
        let sources = [
            // a child may call or override it
            test_case("    protected function status()\n    {\n    }\n\n    public function name()\n    {\n    }\n"),
            // the new name is taken
            test_case("    private function status()\n    {\n    }\n\n    private function statusOf()\n    {\n    }\n"),
            // private in TestCase, or there before PHPUnit 10
            test_case(
                "    private function runTestMethod()\n    {\n    }\n\n    private function row()\n    {\n    }\n",
            ),
            "<?php\nfinal class Report\n{\n    private function status()\n    {\n    }\n}\n".to_string(),
        ];
        for source in sources {
            assert_changed(&source, &source);
        }
    }

    #[test]
    fn skips_names_the_hierarchy_has() {
        let base = "<?php\nnamespace App;\nabstract class Base extends \\PHPUnit\\Framework\\TestCase\n{\n    protected function statusOf()\n    {\n    }\n}\n";
        let new_name = "<?php\nnamespace App;\ntrait Helper\n{\n    private function statusOf()\n    {\n    }\n}\n";
        let old_name = "<?php\nnamespace App;\ntrait Helper\n{\n    abstract private function status();\n}\n";
        let child = "<?php\nnamespace App;\nclass ChildTest extends SomeTest\n{\n    public function statusOf()\n    {\n    }\n}\n";
        let unrelated = "<?php\nnamespace App;\ntrait Helper\n{\n    private function rows()\n    {\n    }\n}\n";
        let of = |parent: &str, body: &str| {
            format!(
                "<?php\nnamespace App;\nclass SomeTest extends {parent}\n{{\n{body}    private function status()\n    {{\n    }}\n}}\n"
            )
        };
        let test_case = "\\PHPUnit\\Framework\\TestCase";
        let cases = [
            (base, of("Base", ""), false),
            (new_name, of(test_case, "    use Helper;\n\n"), false),
            (old_name, of(test_case, "    use Helper;\n\n"), false),
            (child, of(test_case, ""), false),
            (unrelated, of(test_case, "    use Helper;\n\n"), true),
        ];
        for (other, source, renamed) in cases {
            let rule = RenamePrivateMethodTakenByTestCase::default()
                .with_class_registry(Arc::new(registry(&[other, &source])));
            let expected = if renamed {
                source.replace("status()", "statusOf()")
            } else {
                source.clone()
            };
            assert_rule(&rule, &source, &expected);
        }
    }
}
