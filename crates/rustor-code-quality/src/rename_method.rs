//! Renames configured methods, a port of Rector's RenameMethodRector. A call is
//! renamed only when its receiver is proven to be the configured class or a
//! subtype; a declaration in such a class, interface, trait or enum is renamed
//! alongside.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{ExprArrayDimFetch, IntoNode, Node, ScalarLnumber, ScalarString};
use php_parser::token::TokenId;
use php_parser::visitor::nsresolver::resolved_name;
use serde_json::Value;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope::Kind;
use rustor_base::rule::internal::enumcollector::EnumCollector;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect_mut, replace};
use rustor_base::rule::internal::scope::{self, Scope};
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::types::Types;

const METHOD_CALL_RENAME_CLASS: &str = "Rector\\Renaming\\ValueObject\\MethodCallRename";
const METHOD_CALL_RENAME_WITH_ARRAY_KEY_CLASS: &str = "Rector\\Renaming\\ValueObject\\MethodCallRenameWithArrayKey";

struct MethodRename {
    class: String,
    old_method: String,
    new_method: String,
    /// The key the renamed call's result is fetched with, none for none.
    array_key: Option<Value>,
}

/// Renames the configured methods.
#[derive(Default)]
pub struct RenameMethod {
    class_registry: Option<Arc<Registry>>,
    enums: Option<Arc<EnumCollector>>,
    renames: Vec<MethodRename>,
    /// Maps a lowercased class the rename-class configuration renames to its new
    /// name: like Rector, a receiver of the old class also matches a rename
    /// configured for the new one.
    renamed_classes: HashMap<String, String>,
}

impl RenameMethod {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves class hierarchies declared in other files and reads
    /// `Enum::CASE` receivers as instances of the enums declared across the
    /// project.
    pub fn with_enums(class_registry: Arc<Registry>, enums: Arc<EnumCollector>) -> Self {
        RenameMethod {
            class_registry: Some(class_registry),
            enums: Some(enums),
            ..Self::default()
        }
    }

    /// Hands the rule the rename-class configuration of the run, old class to
    /// new class.
    pub fn set_renamed_classes(&mut self, new_by_old: &HashMap<String, String>) {
        self.renamed_classes = new_by_old
            .iter()
            .map(|(old_class, new_class)| {
                (
                    old_class.strip_prefix('\\').unwrap_or(old_class).to_lowercase(),
                    new_class.strip_prefix('\\').unwrap_or(new_class).to_string(),
                )
            })
            .collect();
    }

    /// Reads MethodCallRename and MethodCallRenameWithArrayKey objects.
    pub fn configure(&mut self, configuration: &str) -> Result<(), String> {
        let items: Option<Vec<Value>> =
            serde_json::from_str(configuration.trim()).map_err(|error| error.to_string())?;
        let mut renames = Vec::new();
        for item in items.unwrap_or_default() {
            let class = string_field(&item, "@class")?;
            let type_name = string_field(&item, "class")?;
            let mut rename = MethodRename {
                class: type_name.strip_prefix('\\').unwrap_or(type_name).to_string(),
                old_method: string_field(&item, "oldMethod")?.to_string(),
                new_method: string_field(&item, "newMethod")?.to_string(),
                array_key: None,
            };
            match class {
                METHOD_CALL_RENAME_CLASS => {}
                METHOD_CALL_RENAME_WITH_ARRAY_KEY_CLASS => {
                    let array_key = field(&item, "arrayKey");
                    if array_key.is_none_or(|array_key| !is_supported_array_key(array_key)) {
                        return Err(format!(
                            "unsupported array key {}",
                            array_key.map(Value::to_string).unwrap_or_default()
                        ));
                    }
                    rename.array_key = array_key.cloned();
                }
                _ => return Err(format!("unsupported configuration {class:?}")),
            }
            if rename.class.is_empty() || rename.old_method.is_empty() || rename.new_method.is_empty() {
                return Err(format!("incomplete method rename {item}"));
            }
            renames.push(rename);
        }
        self.renames = renames;
        Ok(())
    }

    /// The classes a call's object is an instance of; an `Enum::CASE` fetch on
    /// a project enum is an instance of that enum.
    fn receiver_types<'t, 'a>(
        &self,
        resolver: &Types<'_>,
        receiver: &Node<'_>,
        scope: &Scope<'t, 'a>,
    ) -> Option<Vec<String>> {
        if let Some(types) = resolver.object_types(receiver, scope) {
            return Some(types);
        }
        let Node::ExprClassConstFetch(fetch) = receiver else {
            return None;
        };
        let enums = self.enums.as_deref()?;
        let case_name = identifier_name(fetch.r#const.as_ref())?;
        if case_name.eq_ignore_ascii_case("class") {
            return None;
        }
        let class_name = resolved_name(fetch.class.as_ref()?)?;
        let class_name = class_name.strip_prefix('\\').unwrap_or(class_name);
        enums.scalar_type(class_name)?;
        Some(vec![class_name.to_string()])
    }

    /// The rename a call matches: its name, a receiver proven a subtype of the
    /// configured class, and - for a subtype that already has both methods - no
    /// override the rename would bypass.
    fn call_rename(&self, resolver: &Types<'_>, name: &str, receiver_types: &[String]) -> Option<&MethodRename> {
        self.renames.iter().find(|rename| {
            name.eq_ignore_ascii_case(&rename.old_method)
                && (resolver.all_subtypes(receiver_types, &rename.class)
                    || resolver.all_subtypes(&self.renamed_types(receiver_types), &rename.class))
                && !(receiver_types.len() == 1 && self.declares_both(&receiver_types[0], rename))
        })
    }

    /// Replaces each class the rename-class configuration renames with its new
    /// name.
    fn renamed_types(&self, class_names: &[String]) -> Vec<String> {
        class_names
            .iter()
            .map(|class_name| {
                let key = class_name.strip_prefix('\\').unwrap_or(class_name).to_lowercase();
                self.renamed_classes
                    .get(&key)
                    .cloned()
                    .unwrap_or_else(|| class_name.clone())
            })
            .collect()
    }

    /// Whether a subtype of the configured class has both the old and the new
    /// method, so the old call means its own method.
    fn declares_both(&self, class_name: &str, rename: &MethodRename) -> bool {
        let Some(registry) = self.class_registry.as_deref() else {
            return false;
        };
        if class_name.eq_ignore_ascii_case(&rename.class) {
            return false;
        }
        registry.inherits_visible_method(class_name, &rename.old_method).0
            && registry.inherits_visible_method(class_name, &rename.new_method).0
    }

    /// Renames the methods a class-like declares when it is the configured class
    /// or a subtype, unless it already declares the new name.
    fn rename_declarations<'t, 'a>(
        &self,
        resolver: &Types<'_>,
        scope: &Scope<'t, 'a>,
        renamed: &mut HashMap<usize, String>,
    ) {
        let statements = class_like_statements(scope.class_like);
        for statement in statements {
            let Node::StmtClassMethod(method) = statement else {
                continue;
            };
            let Some(Node::Identifier(identifier)) = method.name.as_ref() else {
                continue;
            };
            let name = identifier_name(method.name.as_ref()).unwrap_or_default();
            if let Some(rename) = self.renames.iter().find(|rename| {
                name.eq_ignore_ascii_case(&rename.old_method)
                    && self.declaration_matches(resolver, scope, rename)
                    && !declares_method(statements, &rename.new_method)
            }) {
                renamed.insert(
                    std::ptr::from_ref(&**identifier) as *const () as usize,
                    rename.new_method.clone(),
                );
            }
        }
    }

    /// A trait matches only when it is the configured one; an interface only
    /// when the configured interface extends nothing that could still declare
    /// the old method.
    fn declaration_matches<'t, 'a>(&self, resolver: &Types<'_>, scope: &Scope<'t, 'a>, rename: &MethodRename) -> bool {
        match scope.kind {
            Kind::Trait => scope.class_name.eq_ignore_ascii_case(&rename.class),
            Kind::Interface => {
                let Some(registry) = self.class_registry.as_deref() else {
                    return false;
                };
                resolver.is_subtype(&scope.class_name, &rename.class)
                    && registry.is_interface(&rename.class)
                    && registry.interfaces_of(&rename.class).is_empty()
            }
            _ => resolver.is_subtype(&scope.class_name, &rename.class),
        }
    }
}

/// A JSON object field, its key matched case-insensitively as Go's decoder
/// does.
fn field<'v>(item: &'v Value, name: &str) -> Option<&'v Value> {
    item.as_object()?
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value)
}

/// A string field of a JSON object; a missing field reads as empty.
fn string_field<'v>(item: &'v Value, name: &str) -> Result<&'v str, String> {
    if !item.is_object() {
        return Err("expected a list of method rename objects".to_string());
    }
    match field(item, name) {
        None | Some(Value::Null) => Ok(""),
        Some(Value::String(value)) => Ok(value),
        Some(_) => Err(format!("{name} is not a string")),
    }
}

/// Whether an array key is a string, null included as Go reads it, or a
/// non-negative integer.
fn is_supported_array_key(array_key: &Value) -> bool {
    match array_key {
        Value::Null | Value::String(_) => true,
        Value::Number(number) => number.as_i64().is_some_and(|number| number >= 0),
        _ => false,
    }
}

fn class_like_statements<'t, 'a>(class_like: Option<&'t Node<'a>>) -> &'t [Node<'a>] {
    match class_like {
        Some(Node::StmtClass(typed)) => typed.stmts.as_deref().unwrap_or_default(),
        Some(Node::StmtTrait(typed)) => typed.stmts.as_deref().unwrap_or_default(),
        Some(Node::StmtInterface(typed)) => typed.stmts.as_deref().unwrap_or_default(),
        Some(Node::StmtEnum(typed)) => typed.stmts.as_deref().unwrap_or_default(),
        _ => &[],
    }
}

fn declares_method(statements: &[Node<'_>], method_name: &str) -> bool {
    statements.iter().any(|statement| {
        matches!(statement, Node::StmtClassMethod(method)
            if identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case(method_name)))
    })
}

/// The address of a method, nullsafe method or static call.
fn call_address(node: &Node<'_>) -> Option<usize> {
    match node {
        Node::ExprMethodCall(call) => Some(std::ptr::from_ref(&**call) as *const () as usize),
        Node::ExprNullsafeMethodCall(call) => Some(std::ptr::from_ref(&**call) as *const () as usize),
        Node::ExprStaticCall(call) => Some(std::ptr::from_ref(&**call) as *const () as usize),
        _ => None,
    }
}

impl Rule for RenameMethod {
    fn name(&self) -> &'static str {
        "rename-method"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self.renames.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut renamed: HashMap<usize, String> = HashMap::new();
        let mut keyed_calls: HashMap<usize, &Value> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = context.object_types(tree, self.class_registry.as_deref());
            scope::walk(tree, &mut |node, scope| {
                let (method_name, receiver_types) = match node {
                    Node::ExprMethodCall(call) => (
                        call.method.as_ref(),
                        call.var
                            .as_ref()
                            .and_then(|var| self.receiver_types(&resolver, var, scope)),
                    ),
                    Node::ExprNullsafeMethodCall(call) => (
                        call.method.as_ref(),
                        call.var
                            .as_ref()
                            .and_then(|var| self.receiver_types(&resolver, var, scope)),
                    ),
                    Node::ExprStaticCall(call) => (
                        call.call.as_ref(),
                        call.class.as_ref().and_then(|class| resolver.class_types(class, scope)),
                    ),
                    Node::StmtClass(_) | Node::StmtTrait(_) | Node::StmtInterface(_) | Node::StmtEnum(_) => {
                        self.rename_declarations(&resolver, scope, &mut renamed);
                        return;
                    }
                    _ => return,
                };
                let (Some(receiver_types), Some(Node::Identifier(identifier))) = (receiver_types, method_name) else {
                    return;
                };
                let name = identifier_name(method_name).unwrap_or_default();
                if let Some(rename) = self.call_rename(&resolver, name, &receiver_types) {
                    renamed.insert(
                        std::ptr::from_ref(&**identifier) as *const () as usize,
                        rename.new_method.clone(),
                    );
                    if let (Some(array_key), Some(address)) = (rename.array_key.as_ref(), call_address(node)) {
                        keyed_calls.insert(address, array_key);
                    }
                }
            });
        }
        if renamed.is_empty() {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::Identifier(identifier) = node
                && let Some(new_name) = renamed.get(&(std::ptr::from_ref(&**identifier) as *const () as usize))
            {
                if let Some(token) = identifier.identifier_tkn {
                    identifier.identifier_tkn = Some(tokens::with_value(arena, token, new_name));
                }
                identifier.value = Some(arena.alloc_str(new_name).as_bytes());
                changed = true;
            }
            true
        });
        if keyed_calls.is_empty() {
            return changed;
        }
        replace(root, &mut |node| {
            let array_key = keyed_calls.remove(&call_address(node)?)?;
            changed = true;
            let call = std::mem::replace(node, ScalarLnumber::default().node(arena));
            Some(
                ExprArrayDimFetch {
                    var: Some(call),
                    open_bracket_tkn: Some(tokens::char_token(arena, b'[')),
                    dim: Some(array_key_node(arena, array_key)),
                    close_bracket_tkn: Some(tokens::char_token(arena, b']')),
                    ..Default::default()
                }
                .node(arena),
            )
        });
        changed
    }
}

/// The literal for a string or integer array key.
fn array_key_node<'a>(arena: &'a php_parser::ast::Arena, array_key: &Value) -> Node<'a> {
    if let Some(number) = array_key.as_i64() {
        let token = tokens::token(arena, TokenId::T_LNUMBER, &number.to_string());
        return ScalarLnumber {
            number_tkn: Some(token),
            value: token.value,
            ..Default::default()
        }
        .node(arena);
    }
    let text = array_key.as_str().unwrap_or_default();
    let quoted = format!("'{}'", text.replace('\\', "\\\\").replace('\'', "\\'"));
    let token = tokens::token(arena, TokenId::T_CONSTANT_ENCAPSED_STRING, &quoted);
    ScalarString {
        string_tkn: Some(token),
        value: token.value,
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;

    use super::RenameMethod;
    use rustor_base::classresolver::Registry;
    use rustor_base::rule::internal::enumcollector::EnumCollector;
    use rustor_base::testing::{assert_rule, with_root};

    /// Stands in for the Source directory of Rector's fixtures, declared in
    /// another file and known through the registry.
    const SOURCES: &str = r"<?php
namespace Source;
abstract class AbstractType {}
final class CustomType { public function notify(): int { return 5; } }
interface FooInterface { public function old(): void; }
final class Foo implements FooInterface { public function old(): void {} public function new(): void {} }
interface NewInterface { public function some_new(); }
final class AClass implements NewInterface { public function some_old() {} public function some_new() {} }
interface DifferentInterface { public function renameMe(); }
interface SubscriberInterface { public function old(): int; }
class SomeSubscriber implements SubscriberInterface { public function old(): int { return 5; } }
final class Something {}
trait SomeTrait { public function _test() {} }
interface ChildInterface extends DifferentInterface {}
enum SomeEnumWithMethod: string { case FIRST = 'first'; public function oldEnumMethod() {} }
";

    const CONFIGURATION: &str = r#"[
	{"@class": "Rector\\Renaming\\ValueObject\\MethodCallRename", "class": "Source\\AbstractType", "oldMethod": "setDefaultOptions", "newMethod": "configureOptions"},
	{"@class": "Rector\\Renaming\\ValueObject\\MethodCallRename", "class": "Nette\\Utils\\Html", "oldMethod": "add", "newMethod": "addHtml"},
	{"@class": "Rector\\Renaming\\ValueObject\\MethodCallRename", "class": "Fixture\\CustomType", "oldMethod": "notify", "newMethod": "__invoke"},
	{"@class": "Rector\\Renaming\\ValueObject\\MethodCallRename", "class": "Source\\SomeSubscriber", "oldMethod": "old", "newMethod": "new"},
	{"@class": "Rector\\Renaming\\ValueObject\\MethodCallRename", "class": "Source\\Foo", "oldMethod": "old", "newMethod": "new"},
	{"@class": "Rector\\Renaming\\ValueObject\\MethodCallRename", "class": "Source\\NewInterface", "oldMethod": "some_old", "newMethod": "some_new"},
	{"@class": "Rector\\Renaming\\ValueObject\\MethodCallRename", "class": "Source\\DifferentInterface", "oldMethod": "renameMe", "newMethod": "toNewVersion"},
	{"@class": "Rector\\Renaming\\ValueObject\\MethodCallRename", "class": "Source\\ChildInterface", "oldMethod": "inherited", "newMethod": "renamed"},
	{"@class": "Rector\\Renaming\\ValueObject\\MethodCallRename", "class": "ReflectionFunctionAbstract", "oldMethod": "getTentativeReturnType", "newMethod": "getReturnType"},
	{"@class": "Rector\\Renaming\\ValueObject\\MethodCallRenameWithArrayKey", "class": "Nette\\Utils\\Html", "oldMethod": "addToArray", "newMethod": "addToHtmlArray", "arrayKey": "hey"},
	{"@class": "Rector\\Renaming\\ValueObject\\MethodCallRename", "class": "Symfony\\Component\\Workflow\\DefinitionBuilder", "oldMethod": "reset", "newMethod": "clear"},
	{"@class": "Rector\\Renaming\\ValueObject\\MethodCallRename", "class": "Source\\SomeEnumWithMethod", "oldMethod": "oldEnumMethod", "newMethod": "newEnumMethod"},
	{"@class": "Rector\\Renaming\\ValueObject\\MethodCallRename", "class": "Source\\SomeTrait", "oldMethod": "_test", "newMethod": "test"},
	{"@class": "Rector\\Renaming\\ValueObject\\MethodCallRename", "class": "Fixture\\RenameTraitMethod", "oldMethod": "run", "newMethod": "execute"},
	{"@class": "Rector\\Renaming\\ValueObject\\MethodCallRename", "class": "Fixture\\RenameTraitMethodCall", "oldMethod": "method1", "newMethod": "method3"}
]"#;

    fn assert_case(source: &str, expected: &str, configuration: &str) {
        let mut registry = Registry::new();
        let mut enums = EnumCollector::new();
        with_root(SOURCES, |_, root| {
            registry.collect(root);
            enums.collect(root);
        });
        with_root(source, |_, root| registry.collect(root));
        let mut rule = RenameMethod::with_enums(Arc::new(registry), Arc::new(enums));
        // stands in for the run's rename-class configuration
        rule.set_renamed_classes(&HashMap::from([(
            "Source\\OldClassWithMethod".to_string(),
            "Source\\Foo".to_string(),
        )]));
        if !configuration.is_empty() {
            rule.configure(configuration).expect("configure");
        }
        assert_rule(&rule, source, expected);
    }

    #[test]
    fn applies() {
        let cases = [
            // renames a class method and its parent call
            (
                r#"<?php namespace Fixture; use Source\AbstractType; class MyCustomType extends AbstractType { public function setDefaultOptions($resolver) { parent::setDefaultOptions($resolver); } }"#,
                r#"<?php namespace Fixture; use Source\AbstractType; class MyCustomType extends AbstractType { public function configureOptions($resolver) { parent::configureOptions($resolver); } }"#,
            ),
            // renames a call written in another case
            (
                r#"<?php namespace Fixture; use Source\AbstractType; class Various extends AbstractType { public function setDefaultOptions($resolver) { parent::setDEFAULTOptions($resolver); } }"#,
                r#"<?php namespace Fixture; use Source\AbstractType; class Various extends AbstractType { public function configureOptions($resolver) { parent::configureOptions($resolver); } }"#,
            ),
            // renames a method and the call on a new instance
            (
                "<?php namespace Fixture; final class CustomType { public function notify(): int { return 5; } } final class Caller { public static function execute(): void { $demo = new CustomType(); $demo->notify(); } }",
                "<?php namespace Fixture; final class CustomType { public function __invoke(): int { return 5; } } final class Caller { public static function execute(): void { $demo = new CustomType(); $demo->__invoke(); } }",
            ),
            // renames calls on a new instance and on a variable copied from it
            (
                r#"<?php namespace Fixture; class RenameMethodCall { private function createHtml() { $html = new \Nette\Utils\Html(); $html->add('someContent'); $anotherHtml = $html; $anotherHtml->add('someContent'); } }"#,
                r#"<?php namespace Fixture; class RenameMethodCall { private function createHtml() { $html = new \Nette\Utils\Html(); $html->addHtml('someContent'); $anotherHtml = $html; $anotherHtml->addHtml('someContent'); } }"#,
            ),
            // renames a nullsafe call
            (
                r#"<?php namespace Fixture; class RenameNullSafe { private function createHtml() { $html = new \Nette\Utils\Html(); $html?->add('someContent'); } }"#,
                r#"<?php namespace Fixture; class RenameNullSafe { private function createHtml() { $html = new \Nette\Utils\Html(); $html?->addHtml('someContent'); } }"#,
            ),
            // renames the call on the configured class even when it has both methods
            (
                r#"<?php namespace Fixture; use Source\Foo; class RenameMethodCall { private function call() { $foo = new Foo(); $foo->old(); } }"#,
                r#"<?php namespace Fixture; use Source\Foo; class RenameMethodCall { private function call() { $foo = new Foo(); $foo->new(); } }"#,
            ),
            // fetches the configured array key from the renamed call
            (
                r#"<?php namespace Fixture; class WithArrayKey { private function createHtml() { $html = new \Nette\Utils\Html(); $html->addToArray('someContent'); } }"#,
                r#"<?php namespace Fixture; class WithArrayKey { private function createHtml() { $html = new \Nette\Utils\Html(); $html->addToHtmlArray('someContent')['hey']; } }"#,
            ),
            // renames a trait method and its calls through this, self and static
            (
                "<?php namespace Fixture; trait RenameTraitMethodCall { public function method1() {} public function method2() { $this->method1(); } public function withStatic() { self::method1(); static::method1(); } }",
                "<?php namespace Fixture; trait RenameTraitMethodCall { public function method3() {} public function method2() { $this->method3(); } public function withStatic() { self::method3(); static::method3(); } }",
            ),
            // renames a private trait method
            (
                "<?php namespace Fixture; trait RenameTraitMethod { private function run() {} }",
                "<?php namespace Fixture; trait RenameTraitMethod { private function execute() {} }",
            ),
            // renames a method overriding the configured trait's
            (
                r#"<?php namespace Fixture; use Source\SomeTrait; final class Overwritten { use SomeTrait; public function _test() {} }"#,
                r#"<?php namespace Fixture; use Source\SomeTrait; final class Overwritten { use SomeTrait; public function test() {} }"#,
            ),
            // renames a method an enum implements
            (
                r#"<?php namespace Fixture; use Source\DifferentInterface; enum Kind implements DifferentInterface { case FIRST; public function renameMe(): int { return 1; } public function run(self $case): int { return self::FIRST->renameMe() + $this->renameMe() + $case->renameMe(); } }"#,
                r#"<?php namespace Fixture; use Source\DifferentInterface; enum Kind implements DifferentInterface { case FIRST; public function toNewVersion(): int { return 1; } public function run(self $case): int { return self::FIRST->toNewVersion() + $this->toNewVersion() + $case->toNewVersion(); } }"#,
            ),
            // renames an interface method extending the configured interface
            (
                r#"<?php namespace Fixture; use Source\DifferentInterface; interface WhenParentInterface extends DifferentInterface { public function renameMe(): int; }"#,
                r#"<?php namespace Fixture; use Source\DifferentInterface; interface WhenParentInterface extends DifferentInterface { public function toNewVersion(): int; }"#,
            ),
            // renames a call on a typed parameter
            (
                r#"<?php namespace Fixture; use Source\AbstractType; class Typed { public function run(AbstractType $type) { $type->setDefaultOptions(); } }"#,
                r#"<?php namespace Fixture; use Source\AbstractType; class Typed { public function run(AbstractType $type) { $type->configureOptions(); } }"#,
            ),
            // renames a call on a nullable typed property
            (
                r#"<?php namespace Fixture; use Source\AbstractType; class Typed { private ?AbstractType $type; public function run() { $this->type->setDefaultOptions(); } }"#,
                r#"<?php namespace Fixture; use Source\AbstractType; class Typed { private ?AbstractType $type; public function run() { $this->type->configureOptions(); } }"#,
            ),
            // renames a call on a promoted property
            (
                r#"<?php namespace Fixture; use Source\AbstractType; class Typed { public function __construct(private AbstractType $type) {} public function run() { $this->type->setDefaultOptions(); } }"#,
                r#"<?php namespace Fixture; use Source\AbstractType; class Typed { public function __construct(private AbstractType $type) {} public function run() { $this->type->configureOptions(); } }"#,
            ),
            // renames a static call on a subclass name
            (
                r#"<?php namespace Fixture; use Source\AbstractType; class Child extends AbstractType {} Child::setDefaultOptions();"#,
                r#"<?php namespace Fixture; use Source\AbstractType; class Child extends AbstractType {} Child::configureOptions();"#,
            ),
            // renames the method of an anonymous subclass and its own call
            (
                r#"<?php namespace Fixture; use Source\AbstractType; $type = new class extends AbstractType { public function setDefaultOptions() {} public function run() { $this->setDefaultOptions(); } };"#,
                r#"<?php namespace Fixture; use Source\AbstractType; $type = new class extends AbstractType { public function configureOptions() {} public function run() { $this->configureOptions(); } };"#,
            ),
            // skips a parent call when the parent is another class
            (
                r#"<?php namespace Fixture; final class DifferentParent extends \DateTime { public function setDefaultOptions($resolver) { parent::setDefaultOptions($resolver); } }"#,
                r#"<?php namespace Fixture; final class DifferentParent extends \DateTime { public function setDefaultOptions($resolver) { parent::setDefaultOptions($resolver); } }"#,
            ),
            // skips a call on an unknown object
            (
                "<?php namespace Fixture; class UnionNull { public function doSomething() { /** @var object|null $bar */ $bar = $fooo->getBar(); $bat = $bar->some_old(); } }",
                "<?php namespace Fixture; class UnionNull { public function doSomething() { /** @var object|null $bar */ $bar = $fooo->getBar(); $bat = $bar->some_old(); } }",
            ),
            // skips a call on a different type
            (
                r#"<?php namespace Fixture; use Source\AbstractType; use Source\Something; class SkipDifferentType extends AbstractType { public function anyMethod() { $something = new Something(); $something->setDefaultOptions(); } }"#,
                r#"<?php namespace Fixture; use Source\AbstractType; use Source\Something; class SkipDifferentType extends AbstractType { public function anyMethod() { $something = new Something(); $something->setDefaultOptions(); } }"#,
            ),
            // skips a dynamic method name
            (
                r#"<?php namespace Fixture; use Nette\Utils\Html; class Dynamic { public function run($value = 'whatever') { $html = new Html(); $html->{$value}(); } }"#,
                r#"<?php namespace Fixture; use Nette\Utils\Html; class Dynamic { public function run($value = 'whatever') { $html = new Html(); $html->{$value}(); } }"#,
            ),
            // skips a property known only from a docblock
            (
                "<?php namespace Fixture; class DemoFile { /** @var never **/ public $messageBus; public function run(): void { $this->messageBus->reset(); } }",
                "<?php namespace Fixture; class DemoFile { /** @var never **/ public $messageBus; public function run(): void { $this->messageBus->reset(); } }",
            ),
            // skips a subtype that declares both the old and the new method
            (
                r#"<?php namespace Fixture; use Source\AClass; class OldNewExists { public function run(AClass $aClass) { $aClass->some_old(); } }"#,
                r#"<?php namespace Fixture; use Source\AClass; class OldNewExists { public function run(AClass $aClass) { $aClass->some_old(); } }"#,
            ),
            // skips a method not in the configured trait
            (
                r#"<?php namespace Fixture; use Source\SomeTrait; final class NotInTrait { use SomeTrait; public function _otherMethod() {} }"#,
                r#"<?php namespace Fixture; use Source\SomeTrait; final class NotInTrait { use SomeTrait; public function _otherMethod() {} }"#,
            ),
            // skips a class already declaring the new method
            (
                r#"<?php namespace Fixture; use Source\AbstractType; final class Existing extends AbstractType { public function setDefaultOptions() {} public function configureOptions() {} }"#,
                r#"<?php namespace Fixture; use Source\AbstractType; final class Existing extends AbstractType { public function setDefaultOptions() {} public function configureOptions() {} }"#,
            ),
            // skips calls in an anonymous class of another type
            (
                "<?php namespace Fixture; class UnderAnonymous { public function run(): void { $class = new class { public function triggerError(): void { $this->startErrorHandling(); } }; $class->triggerError(); } }",
                "<?php namespace Fixture; class UnderAnonymous { public function run(): void { $class = new class { public function triggerError(): void { $this->startErrorHandling(); } }; $class->triggerError(); } }",
            ),
            // skips a same named class in another namespace
            (
                r#"<?php namespace Fixture; use Source\SubscriberInterface; final class Caller { public static function execute(): void { $demo = new SomeSubscriber(); $demo->old(); } } final class SomeSubscriber implements SubscriberInterface { public function old(): int { return 5; } }"#,
                r#"<?php namespace Fixture; use Source\SubscriberInterface; final class Caller { public static function execute(): void { $demo = new SomeSubscriber(); $demo->old(); } } final class SomeSubscriber implements SubscriberInterface { public function old(): int { return 5; } }"#,
            ),
            // skips an interface method when the configured interface extends another
            (
                r#"<?php namespace Fixture; use Source\ChildInterface; interface Deeper extends ChildInterface { public function inherited(): int; }"#,
                r#"<?php namespace Fixture; use Source\ChildInterface; interface Deeper extends ChildInterface { public function inherited(): int; }"#,
            ),
            // renames on a union of builtin subtypes
            (
                r#"<?php namespace Fixture; final class Reflection { public function run(\ReflectionMethod|\ReflectionFunction $reflectionMethod) { return $reflectionMethod->getTentativeReturnType(); } }"#,
                r#"<?php namespace Fixture; final class Reflection { public function run(\ReflectionMethod|\ReflectionFunction $reflectionMethod) { return $reflectionMethod->getReturnType(); } }"#,
            ),
            // skips a union with a class unknown to the project
            (
                r#"<?php namespace Fixture; final class Reflection { public function run(\ReflectionMethod|\Unknown $reflectionMethod) { return $reflectionMethod->getTentativeReturnType(); } }"#,
                r#"<?php namespace Fixture; final class Reflection { public function run(\ReflectionMethod|\Unknown $reflectionMethod) { return $reflectionMethod->getTentativeReturnType(); } }"#,
            ),
            // renames on an enum case receiver
            (
                r#"<?php namespace Fixture; use Source\SomeEnumWithMethod; final class RenameEnumMethod { public function run() { $result = SomeEnumWithMethod::FIRST->oldEnumMethod(); } }"#,
                r#"<?php namespace Fixture; use Source\SomeEnumWithMethod; final class RenameEnumMethod { public function run() { $result = SomeEnumWithMethod::FIRST->newEnumMethod(); } }"#,
            ),
            // skips a reassigned variable
            (
                r#"<?php namespace Fixture; class Reassigned { public function run($other) { $html = new \Nette\Utils\Html(); $html = $other; $html->add('x'); } }"#,
                r#"<?php namespace Fixture; class Reassigned { public function run($other) { $html = new \Nette\Utils\Html(); $html = $other; $html->add('x'); } }"#,
            ),
            // skips a parameter assigned in the body
            (
                r#"<?php namespace Fixture; use Source\AbstractType; class Reassigned { public function run(AbstractType $type) { $type = make(); $type->setDefaultOptions(); } }"#,
                r#"<?php namespace Fixture; use Source\AbstractType; class Reassigned { public function run(AbstractType $type) { $type = make(); $type->setDefaultOptions(); } }"#,
            ),
            // skips a variable taken by reference
            (
                r#"<?php namespace Fixture; class ByReference { public function run() { $html = new \Nette\Utils\Html(); $alias = &$html; $html->add('x'); } }"#,
                r#"<?php namespace Fixture; class ByReference { public function run() { $html = new \Nette\Utils\Html(); $alias = &$html; $html->add('x'); } }"#,
            ),
            // skips a foreach value
            (
                r#"<?php namespace Fixture; class Loop { public function run(array $items) { $html = new \Nette\Utils\Html(); foreach ($items as $html) {} $html->add('x'); } }"#,
                r#"<?php namespace Fixture; class Loop { public function run(array $items) { $html = new \Nette\Utils\Html(); foreach ($items as $html) {} $html->add('x'); } }"#,
            ),
            // skips a union with a scalar
            (
                r#"<?php namespace Fixture; use Source\AbstractType; class Scalar { public function run(AbstractType|string $type) { $type->setDefaultOptions(); } }"#,
                r#"<?php namespace Fixture; use Source\AbstractType; class Scalar { public function run(AbstractType|string $type) { $type->setDefaultOptions(); } }"#,
            ),
            // renames on a variable imported into a closure
            (
                r#"<?php namespace Fixture; class Closure { public function run() { $html = new \Nette\Utils\Html(); return function () use ($html) { $html->add('x'); }; } }"#,
                r#"<?php namespace Fixture; class Closure { public function run() { $html = new \Nette\Utils\Html(); return function () use ($html) { $html->addHtml('x'); }; } }"#,
            ),
        ];
        for (source, expected) in cases {
            assert_case(source, expected, CONFIGURATION);
        }
    }

    #[test]
    fn applies_on_renamed_class() {
        assert_case(
            r"<?php namespace Fixture; $class = new \Source\OldClassWithMethod(); $class->old();",
            r"<?php namespace Fixture; $class = new \Source\OldClassWithMethod(); $class->new();",
            CONFIGURATION,
        );
    }

    #[test]
    fn renames_a_method_by_the_rename_of_its_own_class() {
        assert_case(
            "<?php namespace Fixture; final class CustomType { public function notify(): int { return 5; } }",
            "<?php namespace Fixture; final class CustomType { public function __invoke(): int { return 5; } }",
            r#"[
	{"@class": "Rector\\Renaming\\ValueObject\\MethodCallRename", "class": "Source\\AbstractType", "oldMethod": "notify", "newMethod": "__invoke"},
	{"@class": "Rector\\Renaming\\ValueObject\\MethodCallRename", "class": "Fixture\\CustomType", "oldMethod": "notify", "newMethod": "__invoke"}
]"#,
        );
    }

    #[test]
    fn applies_without_configuration() {
        let source = "<?php namespace Fixture; final class CustomType { public function notify() {} }";
        assert_case(source, source, "");
    }

    #[test]
    fn configure_rejects_unknown_value_object() {
        let result = RenameMethod::new().configure(
            r#"[{"@class": "Rector\\Renaming\\ValueObject\\Unknown", "class": "A", "oldMethod": "a", "newMethod": "b"}]"#,
        );
        assert!(result.is_err());
    }
}
