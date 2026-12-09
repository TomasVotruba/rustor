//! Turns configured static calls into function calls, a port of Rector's
//! StaticCallToFuncCallRector. A call is replaced only when its class is
//! proven the configured class or a subtype.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{ExprFunctionCall, IntoNode, Node};
use serde_json::Value;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, identifier_name};
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::objecttype::{self, Resolver};

const STATIC_CALL_TO_FUNC_CALL_CLASS: &str = "Rector\\Transform\\ValueObject\\StaticCallToFuncCall";

struct StaticCallToFuncCallReplacement {
    class: String,
    method: String,
    function: String,
}

/// Replaces the configured static calls.
#[derive(Default)]
pub struct StaticCallToFuncCall {
    registry: Option<Arc<Registry>>,
    replacements: Vec<StaticCallToFuncCallReplacement>,
}

impl StaticCallToFuncCall {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(registry: Arc<Registry>) -> Self {
        StaticCallToFuncCall {
            registry: Some(registry),
            replacements: Vec::new(),
        }
    }

    /// Reads StaticCallToFuncCall objects.
    pub fn configure(&mut self, configuration: &str) -> Result<(), String> {
        let items: Vec<Value> = serde_json::from_str(configuration).map_err(|error| error.to_string())?;
        self.replacements.clear();
        for item in &items {
            let field = |name: &str| item.get(name).and_then(Value::as_str).unwrap_or_default();
            if field("@class") != STATIC_CALL_TO_FUNC_CALL_CLASS {
                return Err(format!("unsupported configuration {:?}", field("@class")));
            }
            let (class, method, function) = (field("class"), field("method"), field("function"));
            let replacement = StaticCallToFuncCallReplacement {
                class: class.strip_prefix('\\').unwrap_or(class).to_string(),
                method: method.to_string(),
                function: function.strip_prefix('\\').unwrap_or(function).to_string(),
            };
            if replacement.class.is_empty() || replacement.method.is_empty() || replacement.function.is_empty() {
                return Err(format!("incomplete static call to function call {item}"));
            }
            self.replacements.push(replacement);
        }
        Ok(())
    }

    /// The static calls to replace, by address, each with its function.
    fn plan(&self, root: &Node<'_>) -> HashMap<usize, String> {
        let resolver = Resolver::with_class_registry(root, self.registry.as_deref());
        let mut functions = HashMap::new();
        objecttype::walk(root, &mut |node, scope| {
            let Node::ExprStaticCall(call) = node else {
                return;
            };
            if call.open_curly_bracket_tkn.is_some() {
                return;
            }
            let Some(method_name) = identifier_name(call.call.as_ref()) else {
                return;
            };
            let Some(class_types) = call.class.as_ref().and_then(|class| resolver.class_types(class, scope)) else {
                return;
            };
            if let Some(replacement) = self.replacements.iter().find(|replacement| {
                method_name.eq_ignore_ascii_case(&replacement.method)
                    && resolver.all_subtypes(&class_types, &replacement.class)
            }) {
                functions.insert(address(node), replacement.function.clone());
            }
        });
        functions
    }
}

impl Rule for StaticCallToFuncCall {
    fn name(&self) -> &'static str {
        "static-call-to-func-call"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self.replacements.is_empty() {
            return false;
        }
        let functions = self.plan(root);
        if functions.is_empty() {
            return false;
        }
        let arena = context.arena;
        nodewalk::replace(root, &mut |node| {
            let function = functions.get(&address(node))?;
            let Node::ExprStaticCall(call) = node else {
                return None;
            };
            let trivia = call
                .class
                .as_ref()
                .and_then(nodewalk::leading_token)
                .and_then(|leading| leading.free_floating);
            Some(
                ExprFunctionCall {
                    function: Some(fully_qualified_name(arena, function, trivia)),
                    open_parenthesis_tkn: call.open_parenthesis_tkn,
                    args: call.args.take(),
                    separator_tkns: call.separator_tkns.take(),
                    close_parenthesis_tkn: call.close_parenthesis_tkn,
                    ..Default::default()
                }
                .node(arena),
            )
        });
        true
    }
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::StaticCallToFuncCall;
    use rustor_base::classresolver::Registry;
    use rustor_base::testing::{assert_rule, with_root};

    /// Stands in for the Source directory of Rector's fixtures, declared in
    /// another file and known through the registry.
    const SOURCES: &str = r"<?php
namespace Source;
class SomeOldStaticClass { public static function render() {} }
class ChildStaticClass extends SomeOldStaticClass {}
";

    const CONFIGURATION: &str = r#"[
	{"@class": "Rector\\Transform\\ValueObject\\StaticCallToFuncCall", "class": "Source\\SomeOldStaticClass", "method": "render", "function": "view"}
]"#;

    fn rule(source: &str, configuration: &str) -> StaticCallToFuncCall {
        let mut registry = Registry::new();
        with_root(SOURCES, |_, root| registry.collect(root));
        with_root(source, |_, root| registry.collect(root));
        let mut rule = StaticCallToFuncCall::with_registry(Arc::new(registry));
        if !configuration.is_empty() {
            rule.configure(configuration).expect("configure");
        }
        rule
    }

    fn assert(source: &str, expected: &str) {
        assert_rule(&rule(source, CONFIGURATION), source, expected);
    }

    fn skip(source: &str) {
        assert(source, source);
    }

    #[test]
    fn replaces_a_static_call_with_a_function_call() {
        assert(
            r"<?php namespace Fixture; use Source\SomeOldStaticClass; class SomeClass { public function someMethod() { SomeOldStaticClass::render('template', []); } }",
            r"<?php namespace Fixture; use Source\SomeOldStaticClass; class SomeClass { public function someMethod() { \view('template', []); } }",
        );
    }

    #[test]
    fn replaces_a_call_written_in_another_case_on_a_subtype() {
        assert(
            r"<?php namespace Fixture; class SomeClass { public function someMethod() { return \Source\ChildStaticClass::RENDER('template'); } }",
            r"<?php namespace Fixture; class SomeClass { public function someMethod() { return \view('template'); } }",
        );
    }

    #[test]
    fn replaces_a_self_call_inside_a_subtype() {
        assert(
            "<?php namespace Fixture; class Child extends \\Source\\SomeOldStaticClass { public function run() {\n    // keep\n    self::render();\n} }",
            "<?php namespace Fixture; class Child extends \\Source\\SomeOldStaticClass { public function run() {\n    // keep\n    \\view();\n} }",
        );
    }

    #[test]
    fn skips_another_class() {
        skip(
            r"<?php namespace Fixture; class SomeClass { public function someMethod() { \Source\Other::render('template'); } }",
        );
    }

    #[test]
    fn skips_another_method() {
        skip(
            r"<?php namespace Fixture; use Source\SomeOldStaticClass; class SomeClass { public function someMethod() { SomeOldStaticClass::display('template'); } }",
        );
    }

    #[test]
    fn skips_a_dynamic_class() {
        skip(
            r"<?php namespace Fixture; class SomeClass { public function someMethod($class) { $class::render('template'); } }",
        );
    }

    #[test]
    fn without_configuration() {
        let source = r"<?php \Source\SomeOldStaticClass::render('template');";
        assert_rule(&rule(source, ""), source, source);
    }

    #[test]
    fn unknown_value_object() {
        let mut rule = StaticCallToFuncCall::new();
        let configuration =
            r#"[{"@class": "Rector\\Transform\\ValueObject\\Unknown", "class": "A", "method": "a", "function": "b"}]"#;
        assert!(rule.configure(configuration).is_err());
    }
}
