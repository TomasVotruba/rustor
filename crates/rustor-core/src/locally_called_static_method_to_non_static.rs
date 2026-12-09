//! Turns a private static method that only instance methods call into an
//! instance method, and its `self::name()` calls into `$this->name()`. A
//! `static::name()` call counts in a final class, or when the project proves
//! no subclass declares the name.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{
    Arena, ExprMethodCall, ExprStaticCall, ExprVariable, Identifier, IntoNode, Node, StmtClass, StmtClassMethod,
};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::attributes_resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token, replace, token_text};
use rustor_base::rule::internal::tokens;

/// Makes locally called private static methods non-static.
#[derive(Default)]
pub struct LocallyCalledStaticMethodToNonStatic {
    pub php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
    collector: Option<Arc<Collector>>,
}

impl LocallyCalledStaticMethodToNonStatic {
    pub fn new(php_version: Option<Version>) -> Self {
        LocallyCalledStaticMethodToNonStatic {
            php_version,
            ..Default::default()
        }
    }

    /// Sees the subclasses declared in other files.
    pub fn with_registry(
        php_version: Option<Version>,
        class_registry: Arc<Registry>,
        collector: Arc<Collector>,
    ) -> Self {
        LocallyCalledStaticMethodToNonStatic {
            php_version,
            class_registry: Some(class_registry),
            collector: Some(collector),
        }
    }

    /// Visits the classes of a statement list, tracking the namespace a fully
    /// qualified call to the class is compared against.
    fn walk_statements<'a>(&self, arena: &'a Arena, statements: &mut [Node<'a>], mut namespace: String) -> bool {
        let mut changed = false;
        for statement in statements {
            if let Node::StmtNamespace(namespace_node) = statement {
                namespace = namespace_node.name.as_ref().map(name_text).unwrap_or_default();
                if let Some(inner) = namespace_node.stmts.as_deref_mut() {
                    changed |= self.walk_statements(arena, inner, namespace.clone());
                }
                continue;
            }
            inspect_mut(statement, &mut |node| {
                if let Node::StmtClass(class) = node
                    && class.name.is_some()
                {
                    changed |= self.refactor_class(arena, class, &namespace);
                }
                true
            });
        }
        changed
    }

    fn refactor_class<'a>(&self, arena: &'a Arena, class: &mut StmtClass<'a>, namespace: &str) -> bool {
        let Some(class_name) = identifier_name(class.name.as_ref()) else {
            return false;
        };
        // before PHP 8.0 a private method still had to match a parent's static-ness
        if class.extends.is_some()
            && self
                .php_version
                .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return false;
        }
        if class
            .stmts
            .iter()
            .flatten()
            .any(|statement| matches!(statement, Node::StmtTraitUse(_)))
        {
            return false;
        }
        let qualified = format!("{namespace}\\{class_name}");
        let scope = ClassScope {
            class_name: class_name.to_lowercase(),
            qualified_name: qualified.strip_prefix('\\').unwrap_or(&qualified).to_lowercase(),
            is_final: has_named_modifier(class.modifiers.as_deref(), "final"),
            class_registry: self.class_registry.as_deref(),
            collector: self.collector.as_deref(),
            class_fqn: attributes_resolved_name(&class.attributes)
                .map(|name| name.strip_prefix('\\').unwrap_or(name).to_string())
                .unwrap_or_default(),
        };

        // converting one method can free another that only it called
        let mut converted = false;
        let mut changed = true;
        while changed {
            changed = false;
            let count = class.stmts.as_ref().map_or(0, |statements| statements.len());
            for index in 0..count {
                if scope.convert(arena, class, index) {
                    changed = true;
                }
            }
            converted |= changed;
        }
        converted
    }
}

impl Rule for LocallyCalledStaticMethodToNonStatic {
    fn name(&self) -> &'static str {
        "locally-called-static-method-to-non-static"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        match root {
            Node::Root(file) => file
                .stmts
                .as_deref_mut()
                .is_some_and(|statements| self.walk_statements(arena, statements, String::new())),
            _ => self.walk_statements(arena, std::slice::from_mut(root), String::new()),
        }
    }
}

struct ClassScope<'r> {
    class_name: String,
    qualified_name: String,
    is_final: bool,
    class_registry: Option<&'r Registry>,
    collector: Option<&'r Collector>,
    class_fqn: String,
}

/// The calls to one method found in a method body.
#[derive(Default)]
struct CollectedCalls {
    static_calls: std::vec::Vec<usize>,
    /// Set for a `$this->name()` call too.
    called: bool,
    /// Marks a call, or a computed-name call that may be one, that cannot
    /// become `$this->name()`.
    unsafe_call: bool,
}

impl ClassScope<'_> {
    /// Whether `static::name()` provably reaches this class's method: the
    /// class is final, or no subclass declares the name.
    fn static_is_self(&self, method_name: &str) -> bool {
        if self.is_final {
            return true;
        }
        let (Some(class_registry), Some(collector)) = (self.class_registry, self.collector) else {
            return false;
        };
        if self.class_fqn.is_empty() {
            return false;
        }
        // the registry sees anonymous and twice-declared subclasses, the
        // collector matches the method name case-insensitively
        match class_registry.descendant_overrides(&self.class_fqn, method_name) {
            Some(overrides) if overrides.is_empty() => {}
            _ => return false,
        }
        let (declared, known) = collector.descendant_declares_method(&self.class_fqn, method_name);
        known && !declared
    }

    /// Makes the private static method at index non-static when every call to
    /// it is a plain static call from an instance method, rewriting those
    /// calls.
    fn convert<'a>(&self, arena: &'a Arena, class: &mut StmtClass<'a>, index: usize) -> bool {
        let Some(targets) = self.plan(class, index) else {
            return false;
        };
        let Some(Node::StmtClassMethod(method)) = class.stmts.as_deref_mut().and_then(|stmts| stmts.get_mut(index))
        else {
            return false;
        };
        if !drop_static(arena, method) {
            return false;
        }
        for statement in class.stmts.iter_mut().flatten() {
            let Node::StmtClassMethod(caller) = statement else {
                continue;
            };
            let Some(body) = caller.stmt.as_mut() else {
                continue;
            };
            replace(body, &mut |node| {
                if !targets.contains(&address(node)) {
                    return None;
                }
                let Node::ExprStaticCall(call) = node else {
                    return None;
                };
                Some(this_call(arena, call))
            });
        }
        true
    }

    /// The static calls to rewrite when the method at index can be converted.
    fn plan(&self, class: &StmtClass<'_>, index: usize) -> Option<HashSet<usize>> {
        let statements = class.stmts.as_deref()?;
        let Node::StmtClassMethod(method) = statements.get(index)? else {
            return None;
        };
        if !has_modifier(method, "private") || !has_modifier(method, "static") {
            return None;
        }
        let name = identifier_name(method.name.as_ref())?;
        if name.starts_with("__") {
            return None;
        }
        let name = name.to_lowercase();
        if uses_this(method.stmt.as_ref()) || self.mentions_as_string(class, &name) {
            return None;
        }
        if drop_static_blocked(method) {
            return None;
        }

        let mut targets = HashSet::new();
        let mut called = false;
        for statement in statements {
            let Node::StmtClassMethod(caller) = statement else {
                continue;
            };
            let collected = self.collect_calls(caller.stmt.as_ref(), &name);
            if collected.unsafe_call {
                return None;
            }
            if !collected.called {
                continue;
            }
            if has_named_modifier(caller.modifiers.as_deref(), "static") {
                return None;
            }
            called = true;
            targets.extend(collected.static_calls);
        }
        called.then_some(targets)
    }

    fn collect_calls(&self, body: Option<&Node<'_>>, name: &str) -> CollectedCalls {
        let mut collected = CollectedCalls::default();
        if let Some(body) = body {
            self.walk_calls(body, name, false, &mut collected);
        }
        collected
    }

    fn walk_calls(&self, node: &Node<'_>, name: &str, in_closure: bool, collected: &mut CollectedCalls) {
        let root = address(node);
        inspect(node, &mut |child| {
            if collected.unsafe_call {
                return false;
            }
            match child {
                Node::StmtClass(_)
                | Node::StmtTrait(_)
                | Node::StmtInterface(_)
                | Node::StmtEnum(_)
                | Node::StmtFunction(_) => return false,
                // a closure may be rebound or unbound, losing `$this`
                Node::ExprClosure(_) | Node::ExprArrowFunction(_) if address(child) != root => {
                    self.walk_calls(child, name, true, collected);
                    return false;
                }
                Node::ExprStaticCall(call) => {
                    collected.unsafe_call = !self.add_static_call(collected, child, call, name, in_closure);
                }
                Node::ExprMethodCall(call)
                    if call.var.as_ref().is_some_and(is_this)
                        && identifier_name(call.method.as_ref())
                            .is_some_and(|method| method.eq_ignore_ascii_case(name)) =>
                {
                    collected.called = true;
                    collected.unsafe_call = in_closure;
                }
                _ => {}
            }
            true
        });
    }

    /// Records a static call to the method, reporting false when it cannot be
    /// rewritten or may reach the method in a way the rewrite breaks.
    fn add_static_call(
        &self,
        collected: &mut CollectedCalls,
        node: &Node<'_>,
        call: &ExprStaticCall<'_>,
        name: &str,
        in_closure: bool,
    ) -> bool {
        let class = call.class.as_ref().and_then(class_reference);
        let Some(call_name) = identifier_name(call.call.as_ref()) else {
            // a computed name may be this method
            return class.is_some_and(|class| !self.is_own_class(&class));
        };
        if !call_name.eq_ignore_ascii_case(name) || class.as_deref() == Some("parent") {
            return true;
        }
        // an alias or variable class may be this class too
        let Some(class) = class.filter(|class| self.is_own_class(class)) else {
            return false;
        };
        if in_closure || is_first_class_callable(call) || (class == "static" && !self.static_is_self(call_name)) {
            return false;
        }
        collected.called = true;
        collected.static_calls.push(address(node));
        true
    }

    /// Whether a static call's class names this class: `self`, `static`, its
    /// short name or its fully qualified name.
    fn is_own_class(&self, class: &str) -> bool {
        class == "self"
            || class == "static"
            || class == self.class_name
            || class.strip_prefix('\\') == Some(self.qualified_name.as_str())
    }

    /// Whether a string literal anywhere in the class names the method, as an
    /// array or string callable would.
    fn mentions_as_string(&self, class: &StmtClass<'_>, name: &str) -> bool {
        let mut mentioned = false;
        let mut visit = |node: &Node<'_>| {
            if let Node::ScalarString(literal) = node {
                let value = text(literal.value).trim_matches(['\'', '"']).to_lowercase();
                if value == name || value.ends_with(&format!("::{name}")) {
                    mentioned = true;
                }
            }
            if matches!(node, Node::ScalarEncapsedStringPart(_)) {
                mentioned = mentioned || token_text(node).to_lowercase().contains(name);
            }
            !mentioned
        };
        for statement in class.stmts.iter().flatten() {
            inspect(statement, &mut visit);
        }
        for node in class.attr_groups.iter().flatten().chain(class.args.iter().flatten()) {
            inspect(node, &mut visit);
        }
        mentioned
    }
}

/// The lowercased text of a name used as a static call's class, none for an
/// expression like `$object::name()`.
fn class_reference(class: &Node<'_>) -> Option<String> {
    match class {
        // `static` parses as an identifier
        Node::Identifier(identifier) => Some(text(identifier.value).to_lowercase()),
        Node::Name(_) | Node::NameFullyQualified(_) => Some(name_text(class).to_lowercase()),
        _ => None,
    }
}

fn is_this(node: &Node<'_>) -> bool {
    matches!(node, Node::ExprVariable(variable) if identifier_name(variable.name.as_ref()) == Some("$this"))
}

fn uses_this(body: Option<&Node<'_>>) -> bool {
    let Some(body) = body else {
        return false;
    };
    let mut found = false;
    inspect(body, &mut |node| {
        if is_this(node) {
            found = true;
        }
        !found
    });
    found
}

fn is_first_class_callable(call: &ExprStaticCall<'_>) -> bool {
    call.args.iter().flatten().any(
        |argument| matches!(argument, Node::Argument(argument) if argument.variadic_tkn.is_some() && argument.expr.is_none()),
    )
}

/// Builds `$this->name(...)` from `self::name(...)`, the variable taking
/// over the class name's leading trivia.
fn this_call<'a>(arena: &'a Arena, call: &mut ExprStaticCall<'a>) -> Node<'a> {
    let trivia = call
        .class
        .as_ref()
        .and_then(leading_token)
        .and_then(|leading| leading.free_floating);
    let this_token = tokens::with_trivia(arena, tokens::token(arena, TokenId::T_VARIABLE, "$this"), trivia);
    ExprMethodCall {
        var: Some(
            ExprVariable {
                name: Some(
                    Identifier {
                        identifier_tkn: Some(this_token),
                        value: this_token.value,
                        ..Default::default()
                    }
                    .node(arena),
                ),
                ..Default::default()
            }
            .node(arena),
        ),
        object_operator_tkn: Some(tokens::token(arena, TokenId::T_OBJECT_OPERATOR, "->")),
        open_curly_bracket_tkn: call.open_curly_bracket_tkn,
        method: call.call.take(),
        close_curly_bracket_tkn: call.close_curly_bracket_tkn,
        open_parenthesis_tkn: call.open_parenthesis_tkn,
        args: call.args.take(),
        separator_tkns: call.separator_tkns.take(),
        close_parenthesis_tkn: call.close_parenthesis_tkn,
        ..Default::default()
    }
    .node(arena)
}

/// The index of the `static` modifier.
fn static_index(method: &StmtClassMethod<'_>) -> Option<usize> {
    method.modifiers.iter().flatten().position(|modifier| {
        matches!(modifier, Node::Identifier(identifier)
            if text(identifier.value).eq_ignore_ascii_case("static") && identifier.identifier_tkn.is_some())
    })
}

/// Whether removing the `static` modifier would lose a comment.
fn drop_static_blocked(method: &StmtClassMethod<'_>) -> bool {
    let Some(index) = static_index(method) else {
        return true;
    };
    let modifiers = method.modifiers.as_deref().unwrap_or_default();
    let Node::Identifier(identifier) = &modifiers[index] else {
        return true;
    };
    if index > 0 {
        return has_comment(identifier.identifier_tkn);
    }
    let next = match modifiers.get(index + 1) {
        Some(Node::Identifier(next)) => next.identifier_tkn,
        Some(_) => return true,
        None => method.function_tkn,
    };
    next.is_none() || has_comment(next)
}

/// Removes the `static` modifier, moving its trivia onto the token printed
/// next when it leads.
fn drop_static<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>) -> bool {
    if drop_static_blocked(method) {
        return false;
    }
    let Some(index) = static_index(method) else {
        return false;
    };
    let Some(modifiers) = method.modifiers.as_mut() else {
        return false;
    };
    let removed = modifiers.remove(index);
    if index == 0 {
        let trivia = match &removed {
            Node::Identifier(identifier) => identifier.identifier_tkn.and_then(|token| token.free_floating),
            _ => None,
        };
        match modifiers.first_mut() {
            Some(Node::Identifier(next)) => {
                if let Some(token) = next.identifier_tkn {
                    next.identifier_tkn = Some(tokens::with_trivia(arena, token, trivia));
                }
            }
            _ => {
                if let Some(token) = method.function_tkn {
                    method.function_tkn = Some(tokens::with_trivia(arena, token, trivia));
                }
            }
        }
    }
    true
}

fn has_named_modifier(modifiers: Option<&[Node<'_>]>, name: &str) -> bool {
    modifiers.unwrap_or_default().iter().any(
        |modifier| matches!(modifier, Node::Identifier(identifier) if text(identifier.value).eq_ignore_ascii_case(name)),
    )
}

fn has_comment(carrier: Option<&Token<'_>>) -> bool {
    carrier
        .and_then(|carrier| carrier.free_floating)
        .unwrap_or_default()
        .iter()
        .any(|item| item.id == TokenId::T_COMMENT || item.id == TokenId::T_DOC_COMMENT)
}

/// The parts of a name joined by `\`, prefixed with `\` when fully qualified.
fn name_text(node: &Node<'_>) -> String {
    let (parts, prefix) = match node {
        Node::Name(name) => (name.parts.as_deref(), ""),
        Node::NameFullyQualified(name) => (name.parts.as_deref(), "\\"),
        _ => return String::new(),
    };
    let values: std::vec::Vec<&str> = parts
        .unwrap_or_default()
        .iter()
        .filter_map(|part| match part {
            Node::NamePart(part) => Some(text(part.value)),
            _ => None,
        })
        .collect();
    format!("{prefix}{}", values.join("\\"))
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        assert_rule(
            &LocallyCalledStaticMethodToNonStatic::new(Some(Version::new(8, 1))),
            source,
            expected,
        );
    }

    fn unchanged(source: &str) {
        check(source, source);
    }

    fn check_with_registry(source: &str, expected: &str) {
        let mut registry = Registry::new();
        let mut collector = Collector::new();
        with_root(source, |_, root| {
            registry.collect(root);
            collector.collect(root);
        });
        let rule = LocallyCalledStaticMethodToNonStatic::with_registry(
            Some(Version::new(8, 1)),
            Arc::new(registry),
            Arc::new(collector),
        );
        assert_rule(&rule, source, expected);
    }

    #[test]
    fn rewrites_self_own_name_and_fully_qualified_calls() {
        check(
            "<?php\nnamespace App;\n\nclass Item\n{\n    public function run($value)\n    {\n        self::compute($value);\n        Item::compute($value);\n        \\App\\Item::compute($value);\n    }\n\n    /** Computes. */\n    private static function compute($value)\n    {\n    }\n}",
            "<?php\nnamespace App;\n\nclass Item\n{\n    public function run($value)\n    {\n        $this->compute($value);\n        $this->compute($value);\n        $this->compute($value);\n    }\n\n    /** Computes. */\n    private function compute($value)\n    {\n    }\n}",
        );
    }

    #[test]
    fn drops_a_leading_static() {
        check(
            "<?php\nclass Item\n{\n    public function run()\n    {\n        self::compute();\n    }\n\n    static private function compute()\n    {\n    }\n}",
            "<?php\nclass Item\n{\n    public function run()\n    {\n        $this->compute();\n    }\n\n    private function compute()\n    {\n    }\n}",
        );
    }

    #[test]
    fn converts_a_chain_once_its_only_static_caller_is_converted() {
        check(
            "<?php\nfinal class Item\n{\n    public function run()\n    {\n        return self::first();\n    }\n\n    private static function first()\n    {\n        return self::second();\n    }\n\n    private static function second()\n    {\n    }\n}",
            "<?php\nfinal class Item\n{\n    public function run()\n    {\n        return $this->first();\n    }\n\n    private function first()\n    {\n        return $this->second();\n    }\n\n    private function second()\n    {\n    }\n}",
        );
    }

    #[test]
    fn rewrites_static_in_a_final_class() {
        check(
            "<?php\nfinal class Item\n{\n    public function run()\n    {\n        static::compute();\n    }\n\n    private static function compute()\n    {\n    }\n}",
            "<?php\nfinal class Item\n{\n    public function run()\n    {\n        $this->compute();\n    }\n\n    private function compute()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_static_in_a_class_a_subclass_may_extend() {
        unchanged(
            "<?php\nclass Item\n{\n    public function run()\n    {\n        static::compute();\n    }\n\n    private static function compute()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_method_called_from_a_static_method() {
        unchanged(
            "<?php\nclass Item\n{\n    public static function run()\n    {\n        self::compute();\n    }\n\n    public function other()\n    {\n        self::compute();\n    }\n\n    private static function compute()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_method_called_inside_a_closure() {
        unchanged(
            "<?php\nclass Item\n{\n    public function run()\n    {\n        return function () {\n            return self::compute();\n        };\n    }\n\n    private static function compute()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_method_named_by_an_array_callable() {
        unchanged(
            "<?php\nclass Item\n{\n    public function run(array $items)\n    {\n        self::compare(1, 2);\n        usort($items, [self::class, 'compare']);\n    }\n\n    private static function compare($a, $b)\n    {\n        return $a <=> $b;\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_first_class_callable() {
        unchanged(
            "<?php\nclass Item\n{\n    public function run()\n    {\n        return self::compute(...);\n    }\n\n    private static function compute()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_method_never_called() {
        unchanged("<?php\nclass Item\n{\n    private static function compute()\n    {\n    }\n}");
    }

    #[test]
    fn keeps_a_method_whose_body_checks_this() {
        unchanged(
            "<?php\nclass Item\n{\n    public function run()\n    {\n        self::compute();\n    }\n\n    private static function compute()\n    {\n        return isset($this);\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_class_using_a_trait() {
        unchanged(
            "<?php\nclass Item\n{\n    use Helper;\n\n    public function run()\n    {\n        self::compute();\n    }\n\n    private static function compute()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_call_through_a_computed_class() {
        unchanged(
            "<?php\nclass Item\n{\n    public function run($class)\n    {\n        self::compute();\n        $class::compute();\n    }\n\n    private static function compute()\n    {\n    }\n}",
        );
    }

    #[test]
    fn rewrites_static_when_no_subclass_declares_the_method() {
        check_with_registry(
            "<?php\nclass Item\n{\n    public function run()\n    {\n        static::compute();\n    }\n\n    private static function compute()\n    {\n    }\n}",
            "<?php\nclass Item\n{\n    public function run()\n    {\n        $this->compute();\n    }\n\n    private function compute()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_static_when_a_subclass_declares_the_method() {
        let source = "<?php\nclass Item\n{\n    public function run()\n    {\n        static::compute();\n    }\n\n    private static function compute()\n    {\n    }\n}\n\nclass Child extends Item\n{\n    public static function compute()\n    {\n    }\n}";
        check_with_registry(source, source);
    }

    #[test]
    fn keeps_static_when_a_subclass_declares_the_method_in_another_case() {
        let source = "<?php\nclass Item\n{\n    public function run()\n    {\n        static::compute();\n    }\n\n    private static function compute()\n    {\n    }\n}\n\nclass Child extends Item\n{\n    public static function COMPUTE()\n    {\n    }\n}";
        check_with_registry(source, source);
    }

    #[test]
    fn keeps_subclass_below_php80() {
        let source = "<?php\nclass Item extends Base\n{\n    public function run()\n    {\n        self::compute();\n    }\n\n    private static function compute()\n    {\n    }\n}";
        assert_rule(
            &LocallyCalledStaticMethodToNonStatic::new(Some(Version::new(7, 4))),
            source,
            source,
        );
    }
}
