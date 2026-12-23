//! Adds a `void` return type to a private method that never returns a value
//! and is not a generator. Requires PHP 7.1+.

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::methodvoid::{is_private, type_methods};
use rustor_base::rule::internal::nodewalk::inspect;

/// Types private methods returning no value `void`.
#[derive(Default)]
pub struct AddPrivateMethodVoidReturnType {
    php_version: Option<Version>,
}

impl AddPrivateMethodVoidReturnType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddPrivateMethodVoidReturnType { php_version }
    }
}

impl Rule for AddPrivateMethodVoidReturnType {
    fn name(&self) -> &'static str {
        "add-private-method-void-return-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["private"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 1)))
        {
            return false;
        }
        let typed_before = typed_method_count(root);
        type_methods(context.arena, root, &|method| is_private(method));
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

    use super::AddPrivateMethodVoidReturnType;
    use rustor_base::testing::assert_rule;

    #[test]
    fn applies() {
        let cases = [
            // types a private method with no return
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
    private function record($message): void
    {
        $this->messages[] = $message;
    }
}"#,
            ),
            // types a private method with only a bare return
            (
                r#"<?php
class Logger
{
    private function record($message)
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
    private function record($message): void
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
    private function sort($items)
    {
        usort($items, function ($first, $second) {
            return $first <=> $second;
        });
    }
}"#,
                r#"<?php
class Logger
{
    private function sort($items): void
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
    private function count()
    {
        return 1;
    }
}"#,
                r#"<?php
class Logger
{
    private function count()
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
    private function fail($message)
    {
        throw new RuntimeException($message);
    }
}"#,
                r#"<?php
class Logger
{
    private function fail($message)
    {
        throw new RuntimeException($message);
    }
}"#,
            ),
            // types a lone throw of a final class, which the never rule narrows
            (
                r#"<?php
final class Logger
{
    private function fail($message)
    {
        throw new RuntimeException($message);
    }
}"#,
                r#"<?php
final class Logger
{
    private function fail($message): void
    {
        throw new RuntimeException($message);
    }
}"#,
            ),
            // types a method whose branches all throw
            (
                r#"<?php
class Logger
{
    private function fail($message)
    {
        if ($message === null) {
            throw new LogicException();
        } else {
            throw new RuntimeException($message);
        }
    }
}"#,
                r#"<?php
class Logger
{
    private function fail($message): void
    {
        if ($message === null) {
            throw new LogicException();
        } else {
            throw new RuntimeException($message);
        }
    }
}"#,
            ),
            // types a method that throws on one branch only
            (
                r#"<?php
class Logger
{
    private function record($message)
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
    private function record($message): void
    {
        if ($message === null) {
            throw new LogicException();
        }
        $this->messages[] = $message;
    }
}"#,
            ),
            // types a method that can leave through a bare return before a throw
            (
                r#"<?php
class Logger
{
    private function record($message)
    {
        if ($message === null) {
            return;
        }
        throw new RuntimeException($message);
    }
}"#,
                r#"<?php
class Logger
{
    private function record($message): void
    {
        if ($message === null) {
            return;
        }
        throw new RuntimeException($message);
    }
}"#,
            ),
            // leaves a generator untouched
            (
                r#"<?php
class Logger
{
    private function rows()
    {
        yield 1;
        yield 2;
    }
}"#,
                r#"<?php
class Logger
{
    private function rows()
    {
        yield 1;
        yield 2;
    }
}"#,
            ),
            // leaves a yield from generator untouched
            (
                r#"<?php
class Logger
{
    private function rows($source)
    {
        yield from $source;
    }
}"#,
                r#"<?php
class Logger
{
    private function rows($source)
    {
        yield from $source;
    }
}"#,
            ),
            // leaves the constructor untouched
            (
                r#"<?php
class Logger
{
    private function __construct()
    {
        $this->messages = [];
    }
}"#,
                r#"<?php
class Logger
{
    private function __construct()
    {
        $this->messages = [];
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
    private function record($message): int
    {
        $this->messages[] = $message;
    }
}"#,
                r#"<?php
class Logger
{
    private function record($message): int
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
    private function record($message)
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
    private function record($message): void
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
    private function record($message)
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
    private function record($message): void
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
    abstract private function record($message);
}"#,
                r#"<?php
abstract class Logger
{
    abstract private function record($message);
}"#,
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&AddPrivateMethodVoidReturnType::new(None), source, expected);
        }
    }

    #[test]
    fn skips_below_php71() {
        let source = r#"<?php
class Logger
{
    private function record($message)
    {
        $this->messages[] = $message;
    }
}"#;
        assert_rule(
            &AddPrivateMethodVoidReturnType::new(Some(Version::new(7, 0))),
            source,
            source,
        );
    }
}
