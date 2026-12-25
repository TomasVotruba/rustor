//! Adds a `void` return type to a public method that never returns a value and
//! is not a generator. Requires PHP 7.1+.
//!
//! A method is held back when a subclass overrides it returning a value, when
//! its subclasses cannot be proven, and when it is an empty hook of an
//! extendable class or a trait.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass, StmtClassMethod};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::attributes_resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::methodreturn::file_registry;
use rustor_base::rule::internal::methodvoid::{
    is_overridable_hook, is_public, override_keeps_void, type_methods, unresolved_trait_may_declare,
};
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name};
use rustor_base::rule::internal::nodewalk::{inspect, token_comments};

/// Types public methods returning no value `void`.
#[derive(Default)]
pub struct AddPublicMethodVoidReturnType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl AddPublicMethodVoidReturnType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddPublicMethodVoidReturnType {
            php_version,
            class_registry: None,
        }
    }

    /// Resolves subclasses against project-wide data, so an override declared
    /// in another file blocks the change.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        AddPublicMethodVoidReturnType {
            php_version,
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for AddPublicMethodVoidReturnType {
    fn name(&self) -> &'static str {
        "add-public-method-void-return-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 1)))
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
        let overridden = overridden_methods(root, class_registry);
        let typed_before = typed_method_count(root);
        type_methods(context.arena, root, &|method| {
            is_public(method) && !overridden.contains(&std::ptr::from_ref(method))
        });
        typed_method_count(root) != typed_before
    }
}

/// How many methods declare a return type, to tell whether typing added one.
fn typed_method_count(root: &Node<'_>) -> usize {
    let mut count = 0;
    inspect(root, &mut |node| {
        if let Node::StmtClassMethod(method) = node
            && method.return_type.is_some()
        {
            count += 1;
        }
        true
    });
    count
}

/// The public methods a subclass overrides returning a value, those whose
/// subclasses cannot be proven, and the empty ones of a trait, a hook the
/// using class may override returning a value.
fn overridden_methods<'a>(root: &Node<'a>, class_registry: &Registry) -> HashSet<*const StmtClassMethod<'a>> {
    let mut overridden = HashSet::new();
    inspect(root, &mut |node| {
        match node {
            Node::StmtTrait(node) => {
                for statement in node.stmts.iter().flatten() {
                    if let Node::StmtClassMethod(method) = statement
                        && is_public(method)
                        && !has_modifier(method, "final")
                        && is_empty_body(method)
                    {
                        overridden.insert(std::ptr::from_ref(&**method));
                    }
                }
            }
            // an anonymous class cannot be extended
            Node::StmtClass(class) if class.name.is_some() => collect_class(class, class_registry, &mut overridden),
            _ => {}
        }
        true
    });
    overridden
}

fn collect_class<'a>(
    class: &StmtClass<'a>,
    class_registry: &Registry,
    overridden: &mut HashSet<*const StmtClassMethod<'a>>,
) {
    let class_fqn = attributes_resolved_name(&class.attributes);
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        if !is_public(method) {
            continue;
        }
        if !override_safe(class, method, class_fqn, class_registry) {
            overridden.insert(std::ptr::from_ref(&**method));
        }
    }
}

/// Whether no subclass, scanned or not, can clash with a `void` on the method.
/// An override that is `void` already, or gets it in the same run, is safe.
fn override_safe(
    class: &StmtClass<'_>,
    method: &StmtClassMethod<'_>,
    class_fqn: Option<&str>,
    class_registry: &Registry,
) -> bool {
    // an empty method of an extendable class is a hook for subclasses
    if is_overridable_hook(class, method) {
        return false;
    }
    let (Some(class_fqn), Some(method_name)) = (class_fqn, identifier_name(method.name.as_ref())) else {
        return false;
    };
    if unresolved_trait_may_declare(class_registry, class_fqn, method_name) {
        return false;
    }
    class_registry
        .descendant_overrides(class_fqn, method_name)
        .is_some_and(|overrides| {
            overrides
                .iter()
                .all(|r#override| override_keeps_void(r#override, class_registry, |visibility| visibility == "public"))
        })
}

/// A body holding a comment is not empty, as Rector reads it.
fn is_empty_body(method: &StmtClassMethod<'_>) -> bool {
    matches!(&method.stmt, Some(Node::StmtStmtList(body)) if body.stmts.as_ref().is_none_or(|stmts| stmts.is_empty())
        && token_comments(body.close_curly_bracket_tkn).is_empty())
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::AddPublicMethodVoidReturnType;
    use rustor_base::testing::assert_rule;

    #[test]
    fn applies() {
        let cases = [
            // types a public method with no return
            (
                r#"<?php
class Logger
{
    public function record($message)
    {
        $this->messages[] = $message;
    }
}"#,
                r#"<?php
class Logger
{
    public function record($message): void
    {
        $this->messages[] = $message;
    }
}"#,
            ),
            // leaves a method of a class using an unscanned trait untouched
            (
                r#"<?php
final class Loader
{
    use VendorLoaderTrait;

    public function load($resource)
    {
    }
}"#,
                r#"<?php
final class Loader
{
    use VendorLoaderTrait;

    public function load($resource)
    {
    }
}"#,
            ),
            // types a method of a class using a trait in view
            (
                r#"<?php
trait LoaderTrait
{
}

final class Loader
{
    use LoaderTrait;

    public function load($resource)
    {
    }
}"#,
                r#"<?php
trait LoaderTrait
{
}

final class Loader
{
    use LoaderTrait;

    public function load($resource): void
    {
    }
}"#,
            ),
            // types a method with no visibility modifier
            (
                r#"<?php
class Logger
{
    function record($message)
    {
        $this->messages[] = $message;
    }
}"#,
                r#"<?php
class Logger
{
    function record($message): void
    {
        $this->messages[] = $message;
    }
}"#,
            ),
            // types a public static method
            (
                r#"<?php
class Logger
{
    public static function record($message)
    {
        self::$messages[] = $message;
    }
}"#,
                r#"<?php
class Logger
{
    public static function record($message): void
    {
        self::$messages[] = $message;
    }
}"#,
            ),
            // types a public method with only a bare return
            (
                r#"<?php
class Logger
{
    public function record($message)
    {
        if ($message === null) {
            return;
        }
        $this->messages[] = $message;
    }
}"#,
                r#"<?php
class Logger
{
    public function record($message): void
    {
        if ($message === null) {
            return;
        }
        $this->messages[] = $message;
    }
}"#,
            ),
            // types when a value return lives only in a nested closure
            (
                r#"<?php
class Logger
{
    public function sort($items)
    {
        usort($items, function ($first, $second) {
            return $first <=> $second;
        });
    }
}"#,
                r#"<?php
class Logger
{
    public function sort($items): void
    {
        usort($items, function ($first, $second) {
            return $first <=> $second;
        });
    }
}"#,
            ),
            // leaves a method returning a value untouched
            (
                r#"<?php
class Logger
{
    public function count()
    {
        return 1;
    }
}"#,
                r#"<?php
class Logger
{
    public function count()
    {
        return 1;
    }
}"#,
            ),
            // leaves a method that always throws untouched
            (
                r#"<?php
class Logger
{
    public function fail($message)
    {
        throw new RuntimeException($message);
    }
}"#,
                r#"<?php
class Logger
{
    public function fail($message)
    {
        throw new RuntimeException($message);
    }
}"#,
            ),
            // types a final method that always throws, which no subclass can override
            (
                r#"<?php
class Logger
{
    final public function fail($message)
    {
        throw new RuntimeException($message);
    }
}"#,
                r#"<?php
class Logger
{
    final public function fail($message): void
    {
        throw new RuntimeException($message);
    }
}"#,
            ),
            // types a method that always throws in a final class
            (
                r#"<?php
final class Logger
{
    public function fail($message)
    {
        throw new RuntimeException($message);
    }
}"#,
                r#"<?php
final class Logger
{
    public function fail($message): void
    {
        throw new RuntimeException($message);
    }
}"#,
            ),
            // leaves an always-throwing anonymous class method to the never rule
            (
                r#"<?php
$logger = new class {
    public function fail($message)
    {
        throw new RuntimeException($message);
    }
};"#,
                r#"<?php
$logger = new class {
    public function fail($message)
    {
        throw new RuntimeException($message);
    }
};"#,
            ),
            // types a method that always exits
            (
                r#"<?php
class Logger
{
    public function stop()
    {
        exit(1);
    }
}"#,
                r#"<?php
class Logger
{
    public function stop(): void
    {
        exit(1);
    }
}"#,
            ),
            // types a method that throws on one branch only
            (
                r#"<?php
class Logger
{
    public function record($message)
    {
        if ($message === null) {
            throw new LogicException();
        }
        $this->messages[] = $message;
    }
}"#,
                r#"<?php
class Logger
{
    public function record($message): void
    {
        if ($message === null) {
            throw new LogicException();
        }
        $this->messages[] = $message;
    }
}"#,
            ),
            // leaves a generator untouched
            (
                r#"<?php
class Logger
{
    public function rows($source)
    {
        yield from $source;
    }
}"#,
                r#"<?php
class Logger
{
    public function rows($source)
    {
        yield from $source;
    }
}"#,
            ),
            // adds void when only a nested closure yields
            (
                r#"<?php
final class Logger
{
    public function register()
    {
        $this->rows = function () {
            yield 1;
        };
        $this->more = fn () => yield 2;
    }
}"#,
                r#"<?php
final class Logger
{
    public function register(): void
    {
        $this->rows = function () {
            yield 1;
        };
        $this->more = fn () => yield 2;
    }
}"#,
            ),
            // leaves a generator yielding beside a nested closure untouched
            (
                r#"<?php
final class Logger
{
    public function rows()
    {
        $map = function ($row) {
            return $row;
        };
        yield $map(1);
    }
}"#,
                r#"<?php
final class Logger
{
    public function rows()
    {
        $map = function ($row) {
            return $row;
        };
        yield $map(1);
    }
}"#,
            ),
            // leaves the constructor untouched
            (
                r#"<?php
class Logger
{
    public function __construct()
    {
        $this->messages = [];
    }
}"#,
                r#"<?php
class Logger
{
    public function __construct()
    {
        $this->messages = [];
    }
}"#,
            ),
            // leaves an interface method untouched
            (
                r#"<?php
interface Logger
{
    public function record($message);
}"#,
                r#"<?php
interface Logger
{
    public function record($message);
}"#,
            ),
            // leaves a private method untouched
            (
                r#"<?php
class Logger
{
    private function record($message)
    {
        $this->messages[] = $message;
    }
}"#,
                r#"<?php
class Logger
{
    private function record($message)
    {
        $this->messages[] = $message;
    }
}"#,
            ),
            // leaves a protected method untouched
            (
                r#"<?php
class Logger
{
    protected function record($message)
    {
        $this->messages[] = $message;
    }
}"#,
                r#"<?php
class Logger
{
    protected function record($message)
    {
        $this->messages[] = $message;
    }
}"#,
            ),
            // leaves a method that already declares a return type untouched
            (
                r#"<?php
class Logger
{
    public function record($message): int
    {
        $this->messages[] = $message;
    }
}"#,
                r#"<?php
class Logger
{
    public function record($message): int
    {
        $this->messages[] = $message;
    }
}"#,
            ),
            // types a method documented as @return void
            (
                r#"<?php
class Logger
{
    /**
     * @return void
     */
    public function record($message)
    {
        $this->messages[] = $message;
    }
}"#,
                r#"<?php
class Logger
{
    /**
     * @return void
     */
    public function record($message): void
    {
        $this->messages[] = $message;
    }
}"#,
            ),
            // types a method documented to return something else
            (
                r#"<?php
class Logger
{
    /**
     * @return string
     */
    public function record($message)
    {
        $this->messages[] = $message;
    }
}"#,
                r#"<?php
class Logger
{
    /**
     * @return string
     */
    public function record($message): void
    {
        $this->messages[] = $message;
    }
}"#,
            ),
            // types a method with a @phpstan-return docblock
            (
                r#"<?php
class Logger
{
    /** @phpstan-return void */
    public function record($message)
    {
        $this->messages[] = $message;
    }
}"#,
                r#"<?php
class Logger
{
    /** @phpstan-return void */
    public function record($message): void
    {
        $this->messages[] = $message;
    }
}"#,
            ),
            // leaves an abstract method untouched
            (
                r#"<?php
abstract class Logger
{
    abstract public function record($message);
}"#,
                r#"<?php
abstract class Logger
{
    abstract public function record($message);
}"#,
            ),
            // keeps a method a subclass overrides returning a value, where void would be a fatal error
            (
                r#"<?php
class CommonController
{
    public function setListFilters($name = null)
    {
        $this->session->set($name);
    }
}

class StandardController extends CommonController
{
    public function setListFilters($name = null)
    {
        return parent::setListFilters($name);
    }
}"#,
                r#"<?php
class CommonController
{
    public function setListFilters($name = null)
    {
        $this->session->set($name);
    }
}

class StandardController extends CommonController
{
    public function setListFilters($name = null)
    {
        return parent::setListFilters($name);
    }
}"#,
            ),
            // types a method a subclass overrides without returning a value, typing the override too
            (
                r#"<?php
class CommonController
{
    public function setListFilters($name = null)
    {
        $this->session->set($name);
    }
}

class StandardController extends CommonController
{
    public function setListFilters($name = null)
    {
        parent::setListFilters($name);
    }
}"#,
                r#"<?php
class CommonController
{
    public function setListFilters($name = null): void
    {
        $this->session->set($name);
    }
}

class StandardController extends CommonController
{
    public function setListFilters($name = null): void
    {
        parent::setListFilters($name);
    }
}"#,
            ),
            // types a method and its override, whatever its @return tag says
            (
                r#"<?php
class Session
{
    public function regenerate($destroy = false)
    {
        $this->regenerated = $destroy;
    }
}

class MockSession extends Session
{
    /**
     * @return bool
     */
    public function regenerate($destroy = false)
    {
        $this->didRegenerate = true;
    }
}"#,
                r#"<?php
class Session
{
    public function regenerate($destroy = false): void
    {
        $this->regenerated = $destroy;
    }
}

class MockSession extends Session
{
    /**
     * @return bool
     */
    public function regenerate($destroy = false): void
    {
        $this->didRegenerate = true;
    }
}"#,
            ),
            // types a method a subclass overrides with `void` already
            (
                r#"<?php
class Session
{
    public function regenerate($destroy = false)
    {
        $this->regenerated = $destroy;
    }
}

class MockSession extends Session
{
    public function regenerate($destroy = false): void
    {
        $this->didRegenerate = true;
    }
}"#,
                r#"<?php
class Session
{
    public function regenerate($destroy = false): void
    {
        $this->regenerated = $destroy;
    }
}

class MockSession extends Session
{
    public function regenerate($destroy = false): void
    {
        $this->didRegenerate = true;
    }
}"#,
            ),
            // types a method an anonymous subclass leaves alone, as Rector does
            (
                r#"<?php
class Logger
{
    public function record($message)
    {
        $this->messages[] = $message;
    }
}

$logger = new class extends Logger {};"#,
                r#"<?php
class Logger
{
    public function record($message): void
    {
        $this->messages[] = $message;
    }
}

$logger = new class extends Logger {};"#,
            ),
            // types a trait method, as Rector does
            (
                r#"<?php
trait LoggerTrait
{
    public function record($message)
    {
        $this->messages[] = $message;
    }

    public function flush()
    {
    }
}"#,
                r#"<?php
trait LoggerTrait
{
    public function record($message): void
    {
        $this->messages[] = $message;
    }

    public function flush()
    {
    }
}"#,
            ),
            // types a trait method holding only a comment
            (
                r#"<?php
trait LoggerTrait
{
    public function flush()
    {
        //
    }
}"#,
                r#"<?php
trait LoggerTrait
{
    public function flush(): void
    {
        //
    }
}"#,
            ),
            // leaves an empty public method of an extendable class alone, a hook for subclasses
            (
                r#"<?php
class Importer
{
    public function beforeImport()
    {
    }
}"#,
                r#"<?php
class Importer
{
    public function beforeImport()
    {
    }
}"#,
            ),
            // types a public method of an extendable class holding only a comment
            (
                r#"<?php
class DatabaseSeeder
{
    public function run()
    {
        // User::factory(10)->create();
    }
}"#,
                r#"<?php
class DatabaseSeeder
{
    public function run(): void
    {
        // User::factory(10)->create();
    }
}"#,
            ),
            // types an empty final public method of an extendable class, which no subclass can override
            (
                r#"<?php
class Importer
{
    final public function beforeImport()
    {
    }
}"#,
                r#"<?php
class Importer
{
    final public function beforeImport(): void
    {
    }
}"#,
            ),
            // types an empty public method of a final class
            (
                r#"<?php
final class Importer
{
    public function beforeImport()
    {
    }
}"#,
                r#"<?php
final class Importer
{
    public function beforeImport(): void
    {
    }
}"#,
            ),
            // still types an empty PHPUnit test method, which no subclass overrides
            (
                r#"<?php
use PHPUnit\Framework\TestCase;

class ImporterTest extends TestCase
{
    public function testImport()
    {
    }
}"#,
                r#"<?php
use PHPUnit\Framework\TestCase;

class ImporterTest extends TestCase
{
    public function testImport(): void
    {
    }
}"#,
            ),
            // types an override in a class using an unscanned trait along with its parent, the trait binds to the parent
            (
                r#"<?php
class MailableTestCase
{
    public function defineEnvironment($app)
    {
        $app->boot();
    }
}

class MailableTest extends MailableTestCase
{
    use RefreshDatabase;

    public function defineEnvironment($app)
    {
        parent::defineEnvironment($app);
    }
}"#,
                r#"<?php
class MailableTestCase
{
    public function defineEnvironment($app): void
    {
        $app->boot();
    }
}

class MailableTest extends MailableTestCase
{
    use RefreshDatabase;

    public function defineEnvironment($app): void
    {
        parent::defineEnvironment($app);
    }
}"#,
            ),
            // keeps a method of a class using an unscanned trait, which may declare it abstract
            (
                r#"<?php
class Mailer
{
    use SendsMail;

    public function send($message)
    {
        $this->queue[] = $message;
    }
}"#,
                r#"<?php
class Mailer
{
    use SendsMail;

    public function send($message)
    {
        $this->queue[] = $message;
    }
}"#,
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&AddPublicMethodVoidReturnType::new(None), source, expected);
        }
    }

    #[test]
    fn skips_below_php71() {
        let source = r#"<?php
class Logger
{
    public function record($message)
    {
        $this->messages[] = $message;
    }
}"#;
        assert_rule(
            &AddPublicMethodVoidReturnType::new(Some(Version::new(7, 0))),
            source,
            source,
        );
    }

    #[test]
    fn leaves_methods_rector_does() {
        for source in [
            "<?php\nabstract class Logger { public function add() { echo 1; } }",
            "<?php\nclass Logger { public function __set($name, $value) { echo 1; } }",
            "<?php\nclass Logger { public function fail() { throw new Exception(); } }",
        ] {
            assert_rule(&AddPublicMethodVoidReturnType::new(None), source, source);
        }
    }

    #[test]
    fn types_a_final_method_of_an_abstract_class() {
        assert_rule(
            &AddPublicMethodVoidReturnType::new(None),
            "<?php\nabstract class Logger { final public function add() { echo 1; } }",
            "<?php\nabstract class Logger { final public function add(): void { echo 1; } }",
        );
    }
}
