//! Adds a `void` return type to a protected method that never returns a value
//! and is not a generator. As in Rector, only to a final method or one of a
//! final class. Requires PHP 7.1+.

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::methodvoid::{is_protected, type_methods};
use rustor_base::rule::internal::nodewalk::inspect;

/// Types protected methods returning no value `void`.
#[derive(Default)]
pub struct AddProtectedMethodVoidReturnType {
    php_version: Option<Version>,
}

impl AddProtectedMethodVoidReturnType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddProtectedMethodVoidReturnType { php_version }
    }
}

impl Rule for AddProtectedMethodVoidReturnType {
    fn name(&self) -> &'static str {
        "add-protected-method-void-return-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["protected"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 1)))
        {
            return false;
        }
        let typed_before = typed_method_count(root);
        type_methods(context.arena, root, &|method| is_protected(method));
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

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::AddProtectedMethodVoidReturnType;
    use rustor_base::testing::assert_rule;

    #[test]
    fn applies() {
        let cases = [
            // types a protected method with no return
            (
                r#"<?php
class Logger
{
    final protected function record($message)
    {
        $this->messages[] = $message;
    }
}"#,
                r#"<?php
class Logger
{
    final protected function record($message): void
    {
        $this->messages[] = $message;
    }
}"#,
            ),
            // types a protected static method
            (
                r#"<?php
class Logger
{
    final protected static function record($message)
    {
        self::$messages[] = $message;
    }
}"#,
                r#"<?php
class Logger
{
    final protected static function record($message): void
    {
        self::$messages[] = $message;
    }
}"#,
            ),
            // types a protected method with only a bare return
            (
                r#"<?php
class Logger
{
    final protected function record($message)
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
    final protected function record($message): void
    {
        if ($message === null) {
            return;
        }
        $this->messages[] = $message;
    }
}"#,
            ),
            // leaves a method returning a value untouched
            (
                r#"<?php
class Logger
{
    protected function count()
    {
        return 1;
    }
}"#,
                r#"<?php
class Logger
{
    protected function count()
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
    protected function fail($message)
    {
        throw new RuntimeException($message);
    }
}"#,
                r#"<?php
class Logger
{
    protected function fail($message)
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
    protected function fail($message)
    {
        throw new RuntimeException($message);
    }
}"#,
                r#"<?php
final class Logger
{
    protected function fail($message): void
    {
        throw new RuntimeException($message);
    }
}"#,
            ),
            // types a method that throws on one branch only
            (
                r#"<?php
class Logger
{
    final protected function record($message)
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
    final protected function record($message): void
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
    protected function rows()
    {
        yield 1;
    }
}"#,
                r#"<?php
class Logger
{
    protected function rows()
    {
        yield 1;
    }
}"#,
            ),
            // leaves the constructor untouched
            (
                r#"<?php
class Logger
{
    protected function __construct()
    {
        $this->messages = [];
    }
}"#,
                r#"<?php
class Logger
{
    protected function __construct()
    {
        $this->messages = [];
    }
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
            // leaves a public method untouched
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
    public function record($message)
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
    protected function record($message): int
    {
        $this->messages[] = $message;
    }
}"#,
                r#"<?php
class Logger
{
    protected function record($message): int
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
    final protected function record($message)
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
    final protected function record($message): void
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
    final protected function record($message)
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
    final protected function record($message): void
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
    abstract protected function record($message);
}"#,
                r#"<?php
abstract class Logger
{
    abstract protected function record($message);
}"#,
            ),
            // keeps a method a subclass overrides, where void would be a fatal error
            (
                r#"<?php
class CommonController
{
    protected function setListFilters($name = null)
    {
        $this->session->set($name);
    }
}

class StandardController extends CommonController
{
    protected function setListFilters($name = null)
    {
        return parent::setListFilters($name);
    }
}"#,
                r#"<?php
class CommonController
{
    protected function setListFilters($name = null)
    {
        $this->session->set($name);
    }
}

class StandardController extends CommonController
{
    protected function setListFilters($name = null)
    {
        return parent::setListFilters($name);
    }
}"#,
            ),
            // leaves a method a subclass overrides without returning a value
            (
                r#"<?php
class CommonController
{
    protected function setListFilters($name = null)
    {
        $this->session->set($name);
    }
}

class StandardController extends CommonController
{
    protected function setListFilters($name = null)
    {
        parent::setListFilters($name);
    }
}"#,
                r#"<?php
class CommonController
{
    protected function setListFilters($name = null)
    {
        $this->session->set($name);
    }
}

class StandardController extends CommonController
{
    protected function setListFilters($name = null)
    {
        parent::setListFilters($name);
    }
}"#,
            ),
            // leaves a method a subclass may override
            (
                r#"<?php
class Logger
{
    protected function record($message)
    {
        $this->messages[] = $message;
    }
}

class FileLogger extends Logger
{
    protected function flush()
    {
        $this->messages = [];
    }
}"#,
                r#"<?php
class Logger
{
    protected function record($message)
    {
        $this->messages[] = $message;
    }
}

class FileLogger extends Logger
{
    protected function flush()
    {
        $this->messages = [];
    }
}"#,
            ),
            // keeps a method whose class an anonymous class extends
            (
                r#"<?php
class Logger
{
    protected function record($message)
    {
        $this->messages[] = $message;
    }
}

$logger = new class extends Logger {};"#,
                r#"<?php
class Logger
{
    protected function record($message)
    {
        $this->messages[] = $message;
    }
}

$logger = new class extends Logger {};"#,
            ),
            // keeps a Command execute() method, whose parent fixes an int return
            (
                r#"<?php
class ImportCommand extends Command
{
    protected function execute($input, $output)
    {
        $this->doWork();
    }
}"#,
                r#"<?php
class ImportCommand extends Command
{
    protected function execute($input, $output)
    {
        $this->doWork();
    }
}"#,
            ),
            // keeps a Command execute() method extending a fully qualified Command
            (
                r#"<?php
class ImportCommand extends \Symfony\Component\Console\Command\Command
{
    protected function execute($input, $output)
    {
        $this->doWork();
    }
}"#,
                r#"<?php
class ImportCommand extends \Symfony\Component\Console\Command\Command
{
    protected function execute($input, $output)
    {
        $this->doWork();
    }
}"#,
            ),
            // types an execute() method on a class that does not extend Command
            (
                r#"<?php
class Runner
{
    final protected function execute($input)
    {
        $this->doWork();
    }
}"#,
                r#"<?php
class Runner
{
    final protected function execute($input): void
    {
        $this->doWork();
    }
}"#,
            ),
            // keeps a trait method, whose composing classes cannot be enumerated
            (
                r#"<?php
trait LoggerTrait
{
    protected function record($message)
    {
        $this->messages[] = $message;
    }
}"#,
                r#"<?php
trait LoggerTrait
{
    protected function record($message)
    {
        $this->messages[] = $message;
    }
}"#,
            ),
            // leaves an empty protected method of an extendable class alone, a hook for subclasses
            (
                r#"<?php
class Importer
{
    protected function beforeImport()
    {
    }
}"#,
                r#"<?php
class Importer
{
    protected function beforeImport()
    {
    }
}"#,
            ),
            // types an empty final protected method of an extendable class, which no subclass can override
            (
                r#"<?php
class Importer
{
    final protected function beforeImport()
    {
    }
}"#,
                r#"<?php
class Importer
{
    final protected function beforeImport(): void
    {
    }
}"#,
            ),
            // types an empty protected method of a final class
            (
                r#"<?php
final class Importer
{
    protected function beforeImport()
    {
    }
}"#,
                r#"<?php
final class Importer
{
    protected function beforeImport(): void
    {
    }
}"#,
            ),
            // leaves a method and its override with a `@return` tag
            (
                r#"<?php
class Session
{
    protected function regenerate($destroy = false)
    {
        $this->regenerated = $destroy;
    }
}

class MockSession extends Session
{
    /**
     * @return bool
     */
    protected function regenerate($destroy = false)
    {
        $this->didRegenerate = true;
    }
}"#,
                r#"<?php
class Session
{
    protected function regenerate($destroy = false)
    {
        $this->regenerated = $destroy;
    }
}

class MockSession extends Session
{
    /**
     * @return bool
     */
    protected function regenerate($destroy = false)
    {
        $this->didRegenerate = true;
    }
}"#,
            ),
            // leaves a method a subclass overrides with `void` already
            (
                r#"<?php
class Session
{
    protected function regenerate($destroy = false)
    {
        $this->regenerated = $destroy;
    }
}

class MockSession extends Session
{
    protected function regenerate($destroy = false): void
    {
        $this->didRegenerate = true;
    }
}"#,
                r#"<?php
class Session
{
    protected function regenerate($destroy = false)
    {
        $this->regenerated = $destroy;
    }
}

class MockSession extends Session
{
    protected function regenerate($destroy = false): void
    {
        $this->didRegenerate = true;
    }
}"#,
            ),
            // leaves an override in a class using an unscanned trait
            (
                r#"<?php
class MailableTestCase
{
    protected function defineEnvironment($app)
    {
        $app->boot();
    }
}

class MailableTest extends MailableTestCase
{
    use RefreshDatabase;

    protected function defineEnvironment($app)
    {
        parent::defineEnvironment($app);
    }
}"#,
                r#"<?php
class MailableTestCase
{
    protected function defineEnvironment($app)
    {
        $app->boot();
    }
}

class MailableTest extends MailableTestCase
{
    use RefreshDatabase;

    protected function defineEnvironment($app)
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

    protected function send($message)
    {
        $this->queue[] = $message;
    }
}"#,
                r#"<?php
class Mailer
{
    use SendsMail;

    protected function send($message)
    {
        $this->queue[] = $message;
    }
}"#,
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&AddProtectedMethodVoidReturnType::new(None), source, expected);
        }
    }

    #[test]
    fn skips_below_php71() {
        let source = r#"<?php
class Logger
{
    protected function record($message)
    {
        $this->messages[] = $message;
    }
}"#;
        assert_rule(
            &AddProtectedMethodVoidReturnType::new(Some(Version::new(7, 0))),
            source,
            source,
        );
    }

    #[test]
    fn types_a_final_protected_method_of_a_trait() {
        assert_rule(
            &AddProtectedMethodVoidReturnType::default(),
            "<?php\ntrait Logs\n{\n    final protected function log()\n    {\n        echo 1;\n    }\n}",
            "<?php\ntrait Logs\n{\n    final protected function log(): void\n    {\n        echo 1;\n    }\n}",
        );
    }
}
