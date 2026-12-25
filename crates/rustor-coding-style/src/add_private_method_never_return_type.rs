//! Adds a `never` return type to a private method whose every path throws or
//! exits and whose body holds no `return`. Requires PHP 8.1+.
//!
//! The public-protected mode types public and protected methods instead, held
//! back when a scanned override does not declare `never`, when subclasses
//! cannot be proven, in an abstract class or a trait, when a lone `throw` in an extensible class may be a placeholder
//! a child replaces, and, as Rector's
//! ClassMethodReturnTypeOverrideGuard, when a parent or interface may declare
//! the method, unless a collected parent, or every scanned interface, declares it without a native return type. The
//! function mode types functions, which cannot be overridden, replacing a `void` too.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass, StmtClassMethod};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::methodnever::{body_statements, never_returns, type_functions, type_methods};
use rustor_base::rule::internal::methodreturn::{file_registry, is_trait_locked};
use rustor_base::rule::internal::methodvoid::is_private;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect;
use rustor_base::rule::internal::parentmethod::has_parent_class_method;
use rustor_base::rule::internal::propertyinit::has_modifier;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Mode {
    #[default]
    Private,
    PublicProtected,
    Function,
}

/// Types methods or functions that always throw `never`.
#[derive(Default)]
pub struct AddPrivateMethodNeverReturnType {
    php_version: Option<Version>,
    mode: Mode,
    class_registry: Option<Arc<Registry>>,
}

impl AddPrivateMethodNeverReturnType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddPrivateMethodNeverReturnType {
            php_version,
            ..Self::default()
        }
    }

    /// Types public and protected methods; only same-file subclasses are
    /// visible.
    pub fn public_protected(php_version: Option<Version>) -> Self {
        AddPrivateMethodNeverReturnType {
            php_version,
            mode: Mode::PublicProtected,
            class_registry: None,
        }
    }

    /// Like [`Self::public_protected`], resolving subclasses against
    /// project-wide data, so an override declared in another file is checked.
    pub fn public_protected_with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        AddPrivateMethodNeverReturnType {
            php_version,
            mode: Mode::PublicProtected,
            class_registry: Some(class_registry),
        }
    }

    /// Types functions instead of methods.
    pub fn function(php_version: Option<Version>) -> Self {
        AddPrivateMethodNeverReturnType {
            php_version,
            mode: Mode::Function,
            class_registry: None,
        }
    }
}

impl Rule for AddPrivateMethodNeverReturnType {
    fn name(&self) -> &'static str {
        match self.mode {
            Mode::Private => "add-private-method-never-return-type",
            Mode::PublicProtected => "add-public-protected-method-never-return-type",
            Mode::Function => "add-function-never-return-type",
        }
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 1)))
        {
            return false;
        }
        let may_change = has_never_returning_body(root, self.mode == Mode::Function);
        match self.mode {
            Mode::Function => type_functions(context.arena, root),
            Mode::Private => type_methods(context.arena, root, &|method| is_private(method)),
            Mode::PublicProtected => {
                let file_wide;
                let class_registry = match self.class_registry.as_deref() {
                    Some(class_registry) => class_registry,
                    None => {
                        file_wide = file_registry(root);
                        &file_wide
                    }
                };
                let owners = method_owners(root, class_registry);
                type_methods(context.arena, root, &|method| {
                    public_protected_gate(method, &owners, class_registry)
                });
            }
        }
        may_change
    }
}

/// Whether a function, or a method unless functions, throws on every path: the
/// precondition of typing anything `never`.
fn has_never_returning_body(root: &Node<'_>, functions: bool) -> bool {
    let mut found = false;
    inspect(root, &mut |node| {
        found |= match node {
            Node::StmtFunction(function) if functions => never_returns(function.stmts.as_deref().unwrap_or_default()),
            Node::StmtClassMethod(method) if !functions => method
                .stmt
                .as_ref()
                .is_some_and(|body| never_returns(body_statements(body))),
            _ => false,
        };
        !found
    });
    found
}

/// What the gate needs of a method's class.
struct Owner {
    is_abstract: bool,
    is_anonymous: bool,
    /// Whether a class outside the scanned files may override the method.
    is_extensible: bool,
    class_fqn: Option<String>,
    /// Whether a parent or interface contract guards the method's return type.
    parent_guarded: bool,
}

fn method_owners<'a>(root: &Node<'a>, class_registry: &Registry) -> HashMap<*const StmtClassMethod<'a>, Owner> {
    let mut owners = HashMap::new();
    inspect(root, &mut |node| {
        if let Node::StmtTrait(declaration) = node {
            let trait_fqn = attributes_resolved_name(&declaration.attributes);
            for statement in declaration.stmts.iter().flatten() {
                if let Node::StmtClassMethod(method) = statement {
                    let owner = Owner {
                        is_abstract: false,
                        // nothing extends a trait either
                        is_anonymous: true,
                        is_extensible: true,
                        class_fqn: None,
                        parent_guarded: is_trait_locked(method, trait_fqn, class_registry),
                    };
                    owners.insert(std::ptr::from_ref(&**method), owner);
                }
            }
        }
        if let Node::StmtClass(class) = node {
            for statement in class.stmts.iter().flatten() {
                if let Node::StmtClassMethod(method) = statement {
                    let owner = Owner {
                        is_abstract: has_modifier(class.modifiers.as_deref(), "abstract"),
                        is_anonymous: class.name.is_none(),
                        is_extensible: class.name.is_some() && !has_modifier(class.modifiers.as_deref(), "final"),
                        class_fqn: attributes_resolved_name(&class.attributes).map(str::to_string),
                        parent_guarded: is_parent_guarded(method, node, class, class_registry),
                    };
                    owners.insert(std::ptr::from_ref(&**method), owner);
                }
            }
        }
        true
    });
    owners
}

/// Accepts a public or protected, non-magic method of a concrete class whose
/// every scanned override already declares `never`.
fn public_protected_gate<'a>(
    method: &StmtClassMethod<'a>,
    owners: &HashMap<*const StmtClassMethod<'a>, Owner>,
    class_registry: &Registry,
) -> bool {
    if is_private(method) {
        return false;
    }
    // PHP fixes the return types of magic methods
    let Some(method_name) = identifier_name(method.name.as_ref()).filter(|name| !name.starts_with("__")) else {
        return false;
    };
    // an enum method is no class member and stays out
    let Some(owner) = owners
        .get(&std::ptr::from_ref(method))
        .filter(|owner| !owner.is_abstract)
    else {
        return false;
    };
    if owner.parent_guarded {
        return false;
    }
    if owner.is_extensible && !has_modifier(method.modifiers.as_deref(), "final") && is_lone_throw(method) {
        return false;
    }
    // an anonymous class cannot be extended
    if owner.is_anonymous {
        return true;
    }
    let Some(class_fqn) = &owner.class_fqn else {
        return false;
    };
    // Rector leaves a class an anonymous class extends alone
    if class_registry.is_extended_anonymously(class_fqn) {
        return false;
    }
    class_registry
        .descendant_overrides(class_fqn, method_name)
        .is_some_and(|overrides| {
            overrides
                .iter()
                .all(|r#override| r#override.method.return_type.text == "never")
        })
}

/// Whether a parent or interface may declare the method, unless the nearest collected parent declares it without a
/// native return type, which leaves the child free to narrow it.
fn is_parent_guarded(
    method: &StmtClassMethod<'_>,
    owner: &Node<'_>,
    class: &StmtClass<'_>,
    registry: &Registry,
) -> bool {
    if !has_parent_class_method(method, Some(owner), registry) {
        return false;
    }
    let method_name = identifier_name(method.name.as_ref());
    // an interface declares public methods only
    let is_public = !has_modifier(method.modifiers.as_deref(), "protected");
    if is_public && let Some(implements) = class.implements.as_deref().filter(|implements| !implements.is_empty()) {
        // an interface declaring the method without a native return type leaves the class free to narrow it
        let names: Option<Vec<&str>> = implements.iter().map(resolved_name).collect();
        return class.extends.is_some()
            || names
                .zip(method_name)
                .is_none_or(|(names, method_name)| registry.interfaces_may_type_method(&names, method_name));
    }
    let parent = class.extends.as_ref().and_then(resolved_name);
    let (Some(parent), Some(method_name)) = (parent, method_name) else {
        return true;
    };
    registry
        .inherited_override(parent, method_name)
        .is_none_or(|parent_method| !parent_method.method.return_type.text.is_empty())
}

/// Whether the body is a single `throw`, often a placeholder a child replaces with a real return.
fn is_lone_throw(method: &StmtClassMethod<'_>) -> bool {
    let [statement] = method.stmt.as_ref().map(body_statements).unwrap_or_default() else {
        return false;
    };
    match statement {
        Node::StmtThrow(_) => true,
        Node::StmtExpression(statement) => matches!(statement.expr, Some(Node::ExprThrow(_))),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::version::Version;
    use rustor_base::classresolver::Registry;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::with_root;

    use super::AddPrivateMethodNeverReturnType;
    use rustor_base::testing::assert_rule;

    #[test]
    fn applies() {
        let cases = [
            // types a private method that always throws
            (
                r#"<?php
class Importer
{
    private function fail($message)
    {
        throw new RuntimeException($message);
    }
}"#,
                r#"<?php
class Importer
{
    private function fail($message): never
    {
        throw new RuntimeException($message);
    }
}"#,
            ),
            // leaves a method with a branch to the void rule
            (
                r#"<?php
class Importer
{
    private function fail($message)
    {
        if ($message === null) {
            throw new InvalidArgumentException();
        } else {
            throw new RuntimeException($message);
        }
    }
}"#,
                r#"<?php
class Importer
{
    private function fail($message)
    {
        if ($message === null) {
            throw new InvalidArgumentException();
        } else {
            throw new RuntimeException($message);
        }
    }
}"#,
            ),
            // types a method whose last statement throws
            (
                r#"<?php
class Importer
{
    private function fail($message)
    {
        $this->logger->error($message);
        throw new RuntimeException($message);
    }
}"#,
                r#"<?php
class Importer
{
    private function fail($message): never
    {
        $this->logger->error($message);
        throw new RuntimeException($message);
    }
}"#,
            ),
            // types a private method that always exits
            (
                r#"<?php
class Importer
{
    private function stop()
    {
        echo 'done';
        exit;
    }
}"#,
                r#"<?php
class Importer
{
    private function stop(): never
    {
        echo 'done';
        exit;
    }
}"#,
            ),
            // narrows void to never in a final class
            (
                r#"<?php
final class Importer
{
    private function fail(): void
    {
        throw new RuntimeException();
    }
}"#,
                r#"<?php
final class Importer
{
    private function fail(): never
    {
        throw new RuntimeException();
    }
}"#,
            ),
            // keeps void in a class that is not final
            (
                r#"<?php
class Importer
{
    private function fail(): void
    {
        throw new RuntimeException();
    }
}"#,
                r#"<?php
class Importer
{
    private function fail(): void
    {
        throw new RuntimeException();
    }
}"#,
            ),
            // types a method whose nested class yields and returns
            (
                r#"<?php
class Importer
{
    private function fail()
    {
        new class {
            public function items()
            {
                yield 1;
                return;
            }
        };
        throw new RuntimeException();
    }
}"#,
                r#"<?php
class Importer
{
    private function fail(): never
    {
        new class {
            public function items()
            {
                yield 1;
                return;
            }
        };
        throw new RuntimeException();
    }
}"#,
            ),
            // leaves a generator untouched
            (
                r#"<?php
class Importer
{
    private function fail()
    {
        yield 1;
        throw new RuntimeException();
    }
}"#,
                r#"<?php
class Importer
{
    private function fail()
    {
        yield 1;
        throw new RuntimeException();
    }
}"#,
            ),
            // leaves a branch that can fall through untouched
            (
                r#"<?php
class Importer
{
    private function fail($message)
    {
        if ($message === null) {
            throw new RuntimeException($message);
        }
    }
}"#,
                r#"<?php
class Importer
{
    private function fail($message)
    {
        if ($message === null) {
            throw new RuntimeException($message);
        }
    }
}"#,
            ),
            // leaves a method holding a return untouched
            (
                r#"<?php
class Importer
{
    private function fail($message)
    {
        if ($message === null) {
            return;
        }
        throw new RuntimeException($message);
    }
}"#,
                r#"<?php
class Importer
{
    private function fail($message)
    {
        if ($message === null) {
            return;
        }
        throw new RuntimeException($message);
    }
}"#,
            ),
            // leaves a throw inside a loop untouched
            (
                r#"<?php
class Importer
{
    private function fail($messages)
    {
        foreach ($messages as $message) {
            throw new RuntimeException($message);
        }
    }
}"#,
                r#"<?php
class Importer
{
    private function fail($messages)
    {
        foreach ($messages as $message) {
            throw new RuntimeException($message);
        }
    }
}"#,
            ),
            // leaves a protected method untouched
            (
                r#"<?php
class Importer
{
    protected function fail($message)
    {
        throw new RuntimeException($message);
    }
}"#,
                r#"<?php
class Importer
{
    protected function fail($message)
    {
        throw new RuntimeException($message);
    }
}"#,
            ),
            // leaves a public method untouched
            (
                r#"<?php
class Importer
{
    public function fail($message)
    {
        throw new RuntimeException($message);
    }
}"#,
                r#"<?php
class Importer
{
    public function fail($message)
    {
        throw new RuntimeException($message);
    }
}"#,
            ),
            // leaves an already-typed method untouched
            (
                r#"<?php
class Importer
{
    private function fail($message): void
    {
        throw new RuntimeException($message);
    }
}"#,
                r#"<?php
class Importer
{
    private function fail($message): void
    {
        throw new RuntimeException($message);
    }
}"#,
            ),
            // types a method whatever its @return tag says
            (
                r#"<?php
class Importer
{
    /** @return void */
    private function fail($message)
    {
        throw new RuntimeException($message);
    }
}"#,
                r#"<?php
class Importer
{
    /** @return void */
    private function fail($message): never
    {
        throw new RuntimeException($message);
    }
}"#,
            ),
            // leaves the constructor untouched
            (
                r#"<?php
class Importer
{
    private function __construct()
    {
        throw new RuntimeException('no');
    }
}"#,
                r#"<?php
class Importer
{
    private function __construct()
    {
        throw new RuntimeException('no');
    }
}"#,
            ),
            // leaves an abstract method untouched
            (
                r#"<?php
abstract class Importer
{
    abstract private function fail($message);
}"#,
                r#"<?php
abstract class Importer
{
    abstract private function fail($message);
}"#,
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&AddPrivateMethodNeverReturnType::new(None), source, expected);
        }
    }

    #[test]
    fn applies_public_protected() {
        let cases = [
            // types a public method of a final class that always throws
            (
                r#"<?php
final class Importer
{
    public function run()
    {
        throw new InvalidException();
    }
}"#,
                r#"<?php
final class Importer
{
    public function run(): never
    {
        throw new InvalidException();
    }
}"#,
            ),
            // types a protected method that always exits
            (
                r#"<?php
final class Importer
{
    protected function stop()
    {
        die;
    }
}"#,
                r#"<?php
final class Importer
{
    protected function stop(): never
    {
        die;
    }
}"#,
            ),
            // types a protected method of a class implementing an unscanned interface, which declares public ones only
            (
                r#"<?php
new class implements Runnable {
    protected function stop($code)
    {
        $this->log($code);
        throw new Exception();
    }
};"#,
                r#"<?php
new class implements Runnable {
    protected function stop($code): never
    {
        $this->log($code);
        throw new Exception();
    }
};"#,
            ),
            // keeps a method of an anonymous class implementing an unscanned interface, that may declare it
            (
                r#"<?php
new class implements Runnable {
    public function run()
    {
        throw new Exception();
    }
};"#,
                r#"<?php
new class implements Runnable {
    public function run()
    {
        throw new Exception();
    }
};"#,
            ),
            // types a method of a class no subclass extends
            (
                r#"<?php
class Importer
{
    public function run()
    {
        $this->stop();
        throw new Exception();
    }
}"#,
                r#"<?php
class Importer
{
    public function run(): never
    {
        $this->stop();
        throw new Exception();
    }
}"#,
            ),
            // keeps a lone throw a child class may replace
            (
                r#"<?php
class Importer
{
    public function run()
    {
        throw new Exception('implement in child');
    }
}"#,
                r#"<?php
class Importer
{
    public function run()
    {
        throw new Exception('implement in child');
    }
}"#,
            ),
            // types a lone throw of a final method
            (
                r#"<?php
class Importer
{
    final public function run()
    {
        throw new Exception();
    }
}"#,
                r#"<?php
class Importer
{
    final public function run(): never
    {
        throw new Exception();
    }
}"#,
            ),
            // types a method every override of which declares never
            (
                r#"<?php
class Importer
{
    public function run()
    {
        $this->stop();
        throw new Exception();
    }
}

class CsvImporter extends Importer
{
    public function run(): never
    {
        $this->stop();
        throw new Exception();
    }
}"#,
                r#"<?php
class Importer
{
    public function run(): never
    {
        $this->stop();
        throw new Exception();
    }
}

class CsvImporter extends Importer
{
    public function run(): never
    {
        $this->stop();
        throw new Exception();
    }
}"#,
            ),
            // narrows void to never in a final class
            (
                r#"<?php
final class Importer
{
    public function run(): void
    {
        throw new Exception();
    }
}"#,
                r#"<?php
final class Importer
{
    public function run(): never
    {
        throw new Exception();
    }
}"#,
            ),
            // leaves a method an override returns a value from untouched
            (
                r#"<?php
class Importer
{
    public function run()
    {
        throw new Exception();
    }
}

class CsvImporter extends Importer
{
    public function run()
    {
        return 1;
    }
}"#,
                r#"<?php
class Importer
{
    public function run()
    {
        throw new Exception();
    }
}

class CsvImporter extends Importer
{
    public function run()
    {
        return 1;
    }
}"#,
            ),
            // holds back a parent whose override is still untyped
            (
                r#"<?php
class Importer
{
    public function run()
    {
        $this->stop();
        throw new Exception();
    }
}

class CsvImporter extends Importer
{
    public function run()
    {
        $this->stop();
        throw new Exception();
    }
}"#,
                r#"<?php
class Importer
{
    public function run()
    {
        $this->stop();
        throw new Exception();
    }
}

class CsvImporter extends Importer
{
    public function run(): never
    {
        $this->stop();
        throw new Exception();
    }
}"#,
            ),
            // keeps void on an override of a class outside the project
            (
                r#"<?php
final class FakeFileSystem extends \Symfony\Component\Filesystem\Filesystem
{
    public function dumpFile(string $filename, $content = ''): void
    {
        throw new DomainException('Unexpected call.');
    }
}"#,
                r#"<?php
final class FakeFileSystem extends \Symfony\Component\Filesystem\Filesystem
{
    public function dumpFile(string $filename, $content = ''): void
    {
        throw new DomainException('Unexpected call.');
    }
}"#,
            ),
            // keeps an override of a parent with a native return type
            (
                r#"<?php
class Importer
{
    public function run(): void
    {
    }
}

final class CsvImporter extends Importer
{
    public function run(): void
    {
        throw new Exception();
    }
}"#,
                r#"<?php
class Importer
{
    public function run(): void
    {
    }
}

final class CsvImporter extends Importer
{
    public function run(): void
    {
        throw new Exception();
    }
}"#,
            ),
            // keeps an implementation of an interface method
            (
                r#"<?php
final class CsvImporter implements Importer
{
    public function run()
    {
        throw new Exception();
    }
}"#,
                r#"<?php
final class CsvImporter implements Importer
{
    public function run()
    {
        throw new Exception();
    }
}"#,
            ),
            // leaves a method whose class an anonymous class extends untouched
            (
                r#"<?php
class Importer
{
    public function run()
    {
        throw new Exception();
    }
}

$importer = new class extends Importer {
};"#,
                r#"<?php
class Importer
{
    public function run()
    {
        throw new Exception();
    }
}

$importer = new class extends Importer {
};"#,
            ),
            // leaves a method of an abstract class untouched
            (
                r#"<?php
abstract class Importer
{
    public function run()
    {
        throw new Exception('implement in child');
    }
}"#,
                r#"<?php
abstract class Importer
{
    public function run()
    {
        throw new Exception('implement in child');
    }
}"#,
            ),
            // types a trait method
            (
                r#"<?php
trait Importer
{
    public function run()
    {
        $this->stop();
        throw new Exception();
    }
}"#,
                r#"<?php
trait Importer
{
    public function run(): never
    {
        $this->stop();
        throw new Exception();
    }
}"#,
            ),
            // leaves a magic method untouched
            (
                r#"<?php
final class Importer
{
    public function __toString()
    {
        throw new Exception();
    }
}"#,
                r#"<?php
final class Importer
{
    public function __toString()
    {
        throw new Exception();
    }
}"#,
            ),
            // leaves a private method to its sibling
            (
                r#"<?php
final class Importer
{
    private function run()
    {
        throw new Exception();
    }
}"#,
                r#"<?php
final class Importer
{
    private function run()
    {
        throw new Exception();
    }
}"#,
            ),
            // keeps void in a class that is not final
            (
                r#"<?php
class Importer
{
    public function run(): void
    {
        throw new Exception();
    }
}"#,
                r#"<?php
class Importer
{
    public function run(): void
    {
        throw new Exception();
    }
}"#,
            ),
            // keeps void on a test method
            (
                r#"<?php
final class ImporterTest extends TestCase
{
    public function testRun(): void
    {
        $this->expectException(Exception::class);
        throw new Exception();
    }
}"#,
                r#"<?php
final class ImporterTest extends TestCase
{
    public function testRun(): void
    {
        $this->expectException(Exception::class);
        throw new Exception();
    }
}"#,
            ),
            // leaves a conditional throw untouched
            (
                r#"<?php
final class Importer
{
    public function run($value)
    {
        if ($value) {
            throw new Exception();
        }
    }
}"#,
                r#"<?php
final class Importer
{
    public function run($value)
    {
        if ($value) {
            throw new Exception();
        }
    }
}"#,
            ),
        ];
        for (source, expected) in cases {
            assert_rule(
                &AddPrivateMethodNeverReturnType::public_protected(None),
                source,
                expected,
            );
        }
    }

    #[test]
    fn applies_function() {
        let cases = [
            // types a function that always throws
            (
                r#"<?php
function fail()
{
    throw new Exception('no');
}"#,
                r#"<?php
function fail(): never
{
    throw new Exception('no');
}"#,
            ),
            // types a function declared inside a method
            (
                r#"<?php
final class Runner
{
    public function run()
    {
        function fail()
        {
            exit(1);
        }
    }
}"#,
                r#"<?php
final class Runner
{
    public function run()
    {
        function fail(): never
        {
            exit(1);
        }
    }
}"#,
            ),
            // leaves a function that may return untouched
            (
                r#"<?php
function check($flag)
{
    if ($flag) {
        throw new Exception('no');
    }
}"#,
                r#"<?php
function check($flag)
{
    if ($flag) {
        throw new Exception('no');
    }
}"#,
            ),
            // types a function whatever its @return tag says
            (
                r#"<?php
/** @return void */
function fail()
{
    throw new Exception('no');
}"#,
                r#"<?php
/** @return void */
function fail(): never
{
    throw new Exception('no');
}"#,
            ),
            // replaces void on a function
            (
                r#"<?php
function fail(): void
{
    throw new Exception('no');
}"#,
                r#"<?php
function fail(): never
{
    throw new Exception('no');
}"#,
            ),
            // keeps void on a method in a class that is not final
            (
                r#"<?php
class Importer
{
    public function run(): void
    {
        throw new Exception();
    }
}

function fail(): void
{
    throw new Exception('no');
}"#,
                r#"<?php
class Importer
{
    public function run(): void
    {
        throw new Exception();
    }
}

function fail(): never
{
    throw new Exception('no');
}"#,
            ),
            // leaves a function typed other than void untouched
            (
                r#"<?php
function fail(): int
{
    throw new Exception('no');
}"#,
                r#"<?php
function fail(): int
{
    throw new Exception('no');
}"#,
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&AddPrivateMethodNeverReturnType::function(None), source, expected);
        }
    }

    #[test]
    fn types_a_method_its_scanned_interface_leaves_untyped() {
        let interfaces = "<?php\ninterface Runnable\n{\n    public function run();\n}\ninterface Typed\n{\n    public function run(): int;\n}";
        let check = |source: &str, expected: &str| {
            let mut registry = Registry::new();
            let mut signatures = Collector::new();
            for collected in [interfaces, source] {
                with_root(collected, |_, root| {
                    registry.collect(root);
                    signatures.collect(root);
                });
            }
            registry.set_signatures(Arc::new(signatures));
            assert_rule(
                &AddPrivateMethodNeverReturnType::public_protected_with_registry(None, Arc::new(registry)),
                source,
                expected,
            );
        };
        let body = "\n    public function run()\n    {\n        throw new Exception();\n    }\n};";
        let typed = "\n    public function run(): never\n    {\n        throw new Exception();\n    }\n};";
        check(
            &format!("<?php\nnew class implements Runnable {{{body}"),
            &format!("<?php\nnew class implements Runnable {{{typed}"),
        );
        // a native return type of the interface holds
        let source = format!("<?php\nnew class implements Typed {{{body}");
        check(&source, &source);
        let source = format!("<?php\nnew class implements Unknown {{{body}");
        check(&source, &source);
    }

    #[test]
    fn skips_older_php() {
        let source = r#"<?php
class Importer
{
    private function fail($message)
    {
        throw new RuntimeException($message);
    }
}"#;
        assert_rule(
            &AddPrivateMethodNeverReturnType::new(Some(Version::new(8, 0))),
            source,
            source,
        );
    }
}
