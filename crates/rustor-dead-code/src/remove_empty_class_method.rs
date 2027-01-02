//! Drops a class method whose body is empty, as long as no parent or interface
//! needs it. A private method, a protected one of a final class, and the
//! public parameterless constructor, destructor, `__isset` or `__clone` of a final class
//! qualify when nothing in the class references them by name. Any other public
//! method stays, as code outside of the class may call it. Ancestors must be
//! scanned and prove none declares it.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, Node, StmtClass, StmtClassMethod};
use php_parser::token::TokenId;
use php_parser::visitor::nsresolver::attributes_resolved_name;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name, node_id, text};
use rustor_base::rule::internal::{blankline, nativeclass, nodewalk, tokens};

/// Removes empty class methods no parent or interface requires.
#[derive(Default)]
pub struct RemoveEmptyClassMethod {
    signatures: Option<Arc<Collector>>,
    treat_classes_as_final: bool,
    unknown_missing: bool,
}

impl RemoveEmptyClassMethod {
    /// Without project-wide knowledge: keeps every method of a class that extends or implements anything.
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads ancestors from the scanned class signatures.
    pub fn with_collector(signatures: Arc<Collector>) -> Self {
        RemoveEmptyClassMethod {
            signatures: Some(signatures),
            ..Self::default()
        }
    }

    /// Reads every non-abstract class as final, as Rector's treatClassesAsFinal() does.
    pub fn treat_classes_as_final(&mut self) {
        self.treat_classes_as_final = true;
    }

    /// Takes an ancestor neither scanned nor native for a class that does not
    /// exist, as Rector's reflection sees it in a project requiring no package.
    pub fn take_unknown_classes_as_missing(&mut self) {
        self.unknown_missing = true;
    }

    fn remove<'a>(&self, arena: &'a Arena, class: &mut StmtClass<'a>) -> bool {
        if has_class_modifier(class, "abstract") {
            return false;
        }
        let statements = class.stmts.as_deref().unwrap_or_default();
        if statements
            .iter()
            .any(|statement| matches!(statement, Node::StmtTraitUse(_)))
        {
            return false;
        }
        let has_ancestor = class.extends.is_some() || !class.implements.as_deref().unwrap_or_default().is_empty();
        let class_fqn = attributes_resolved_name(&class.attributes);
        if has_ancestor && (self.signatures.is_none() || class_fqn.is_none()) {
            return false;
        }

        // an anonymous class cannot be extended
        let is_final = has_class_modifier(class, "final") || class.name.is_none() || self.treat_classes_as_final;
        let candidate = Candidate {
            is_final,
            is_attribute_class: has_attribute(class, "attribute"),
            references: References::collect(statements),
        };
        let removed: std::vec::Vec<bool> = statements
            .iter()
            .map(|statement| {
                let Node::StmtClassMethod(method) = statement else {
                    return false;
                };
                candidate.is_removable(statement, method)
                    && !(has_ancestor && self.ancestor_declares(class_fqn.unwrap_or_default(), method))
            })
            .collect();
        if !removed.contains(&true) {
            return false;
        }

        let Some(statements) = class.stmts.as_mut() else {
            return false;
        };
        let mut kept_count = 0;
        for index in 0..statements.len() {
            if !removed[index] {
                kept_count += 1;
                continue;
            }
            // the next member takes over the removed first member's leading
            // whitespace, so no blank line opens the class body
            if kept_count == 0 && index + 1 < statements.len() {
                let own = nodewalk::leading_token(&statements[index]).map(|own| leading_whitespace(arena, own));
                if let Some(own) = own
                    && nodewalk::leading_token(&statements[index + 1]).is_some()
                {
                    nodewalk::set_leading_trivia(arena, &mut statements[index + 1], own);
                }
            }
        }
        let emptied = kept_count == 0 && !statements.is_empty();
        let mut index = 0;
        statements.retain(|_| {
            index += 1;
            !removed[index - 1]
        });
        if emptied {
            layout_emptied(arena, class);
        }
        true
    }

    /// Whether a scanned parent or interface declares the method, or the
    /// ancestors are not all known.
    fn ancestor_declares(&self, class_fqn: &str, method: &StmtClassMethod<'_>) -> bool {
        let (Some(name), Some(signatures)) = (identifier_name(method.name.as_ref()), self.signatures.as_deref()) else {
            return true;
        };
        let declared = if self.unknown_missing {
            signatures.ancestor_declares_method_without(class_fqn, name, &|class_name| !nativeclass::exists(class_name))
        } else {
            signatures.ancestor_declares_method(class_fqn, name)
        };
        declared.is_none_or(|declared| declared)
    }
}

impl Rule for RemoveEmptyClassMethod {
    fn name(&self) -> &'static str {
        "remove-empty-class-method"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node {
                changed |= self.remove(arena, class);
            }
            true
        });
        changed
    }
}

/// Lays out a class left without members the way Rector prints it: the class
/// is printed afresh with its braces on lines of their own.
fn layout_emptied<'a>(arena: &'a Arena, class: &mut StmtClass<'a>) {
    let Some(closing) = class.close_curly_bracket_tkn else {
        return;
    };
    if !nodewalk::token_comments(Some(closing)).is_empty() {
        return;
    }
    blankline::collapse(arena, &mut [], &mut class.close_curly_bracket_tkn);
    let (Some(closing), Some(opening)) = (class.close_curly_bracket_tkn, class.open_curly_bracket_tkn) else {
        return;
    };
    if class.name.is_some() {
        return;
    }
    let mut trivia = String::new();
    for each in closing.free_floating.unwrap_or_default() {
        trivia.push_str(text(each.value));
    }
    let Some(newline) = trivia.rfind('\n') else {
        return;
    };
    if !trivia[newline + 1..].trim_matches([' ', '\t']).is_empty() {
        return;
    }
    let whitespace = tokens::whitespace(arena, &trivia);
    class.open_curly_bracket_tkn = Some(tokens::with_trivia(arena, opening, whitespace));
}

/// The whitespace ahead of a token's first comment.
fn leading_whitespace<'a>(arena: &'a Arena, own: &php_parser::token::Token<'a>) -> tokens::Trivia<'a> {
    let whitespace: std::vec::Vec<_> = own
        .free_floating
        .unwrap_or_default()
        .iter()
        .take_while(|each| each.id == TokenId::T_WHITESPACE)
        .copied()
        .collect();
    if whitespace.is_empty() {
        return None;
    }
    Some(arena.alloc_slice_copy(&whitespace))
}

/// What decides whether an empty method of one class can go.
struct Candidate {
    is_final: bool,
    is_attribute_class: bool,
    references: References,
}

impl Candidate {
    /// Whether a method is empty, plain and unreachable from outside the class.
    fn is_removable(&self, statement: &Node<'_>, method: &StmtClassMethod<'_>) -> bool {
        let Some(Node::StmtStmtList(body)) = method.stmt.as_ref() else {
            return false;
        };
        if !body.stmts.as_deref().unwrap_or_default().is_empty() {
            return false;
        }
        if !method.attr_groups.as_deref().unwrap_or_default().is_empty() || has_modifier(method, "abstract") {
            return false;
        }
        let Some(doc_comment) = leading_doc_comment(statement) else {
            return false;
        };
        if doc_comment.to_lowercase().contains("@deprecated") {
            return false;
        }
        let Some(name) = identifier_name(method.name.as_ref()) else {
            return false;
        };
        let lower_name = name.to_lowercase();
        if self.references.dynamic || self.references.names.contains(&lower_name) {
            return false;
        }

        let is_private = has_modifier(method, "private");
        let is_protected = has_modifier(method, "protected");
        let is_public = !is_private && !is_protected;

        match lower_name.as_str() {
            "__construct" => {
                // a non-public constructor blocks instantiation on purpose;
                // parameters declare what named arguments may pass; an
                // attribute class documents its marker arguments there
                if self.is_attribute_class && !doc_comment.is_empty() {
                    return false;
                }
                return self.is_final && is_public && method.params.as_deref().unwrap_or_default().is_empty();
            }
            "__destruct" | "__isset" | "__clone" => return self.is_final && is_public,
            _ => {}
        }
        // other magic methods, like `__call` or `__get` of a null object, are needed
        if lower_name.starts_with("__") {
            return false;
        }
        if is_private {
            return true;
        }
        is_protected && self.is_final
    }
}

/// The doc comment ahead of a method, and none when a plain comment sits there
/// or inside the method.
fn leading_doc_comment(statement: &Node<'_>) -> Option<String> {
    let leading = nodewalk::leading_token(statement);
    let mut doc_comment = String::new();
    for each in leading.and_then(|leading| leading.free_floating).unwrap_or_default() {
        match each.id {
            TokenId::T_COMMENT => return None,
            TokenId::T_DOC_COMMENT => doc_comment.push_str(text(each.value)),
            _ => {}
        }
    }
    (nodewalk::comment_text(statement) == nodewalk::token_comments(leading)).then_some(doc_comment)
}

/// Whether the class carries an attribute of the given lowercased short name.
fn has_attribute(class: &StmtClass<'_>, lower_name: &str) -> bool {
    class.attr_groups.iter().flatten().any(|group| {
        let Node::AttributeGroup(group) = group else {
            return false;
        };
        group.attrs.iter().flatten().any(|attribute| {
            let Node::Attribute(attribute) = attribute else {
                return false;
            };
            let name = attribute
                .name
                .as_ref()
                .map(|name| nodewalk::token_text(name).to_lowercase())
                .unwrap_or_default();
            name == lower_name || name.ends_with(&format!("\\{lower_name}"))
        })
    })
}

fn has_class_modifier(class: &StmtClass<'_>, name: &str) -> bool {
    class.modifiers.iter().flatten().any(|modifier| {
        matches!(modifier, Node::Identifier(identifier) if text(identifier.value).eq_ignore_ascii_case(name))
    })
}

/// The lowercased names a class body mentions - every identifier and string
/// literal, which covers `$this->name()`, `self::name()` and `[$this, 'name']` -
/// and whether it makes a call by computed name.
#[derive(Default)]
struct References {
    names: HashSet<String>,
    dynamic: bool,
}

impl References {
    fn collect(statements: &[Node<'_>]) -> Self {
        let declarations: HashSet<usize> = statements
            .iter()
            .filter_map(|statement| match statement {
                Node::StmtClassMethod(method) => method.name.as_ref().map(node_id),
                _ => None,
            })
            .collect();
        let mut references = References::default();
        for statement in statements {
            nodewalk::inspect(statement, &mut |node| {
                match node {
                    Node::Identifier(identifier) if !declarations.contains(&node_id(node)) => {
                        references.names.insert(text(identifier.value).to_lowercase());
                    }
                    Node::ScalarString(string) => {
                        let value = text(string.value).trim_matches(['\'', '"']);
                        references.names.insert(value.to_lowercase());
                    }
                    Node::ExprMethodCall(call) => references.dynamic |= !is_identifier(call.method.as_ref()),
                    Node::ExprNullsafeMethodCall(call) => references.dynamic |= !is_identifier(call.method.as_ref()),
                    Node::ExprStaticCall(call) => references.dynamic |= !is_identifier(call.call.as_ref()),
                    _ => {}
                }
                true
            });
        }
        references
    }
}

fn is_identifier(node: Option<&Node<'_>>) -> bool {
    matches!(node, Some(Node::Identifier(_)))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::RemoveEmptyClassMethod;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::{assert_rule, with_root};

    fn assert(source: &str, expected: &str) {
        assert_rule(&RemoveEmptyClassMethod::new(), source, expected);
    }

    fn with_collector(source: &str, unknown_missing: bool) -> RemoveEmptyClassMethod {
        let mut signatures = Collector::new();
        with_root(source, |_, root| {
            signatures.collect(root);
        });
        let mut rule = RemoveEmptyClassMethod::with_collector(Arc::new(signatures));
        if unknown_missing {
            rule.take_unknown_classes_as_missing();
        }
        rule
    }

    fn assert_with_collector(source: &str, expected: &str) {
        assert_rule(&with_collector(source, false), source, expected);
    }

    fn assert_taking_unknown_classes_as_missing(source: &str, expected: &str) {
        assert_rule(&with_collector(source, true), source, expected);
    }

    #[test]
    fn drops_an_empty_public_constructor_of_a_final_class() {
        assert(
            r#"<?php
final class OrphanClass
{
    public function __construct()
    {
    }

    public function run()
    {
        return 1;
    }
}"#,
            r#"<?php
final class OrphanClass
{
    public function run()
    {
        return 1;
    }
}"#,
        );
    }

    #[test]
    fn drops_an_empty_unused_private_method() {
        assert(
            r#"<?php
class SomeClass
{
    public function run()
    {
        return 1;
    }

    private function prepare()
    {
    }
}"#,
            r#"<?php
class SomeClass
{
    public function run()
    {
        return 1;
    }
}"#,
        );
    }

    #[test]
    fn drops_an_empty_protected_method_of_a_final_class() {
        assert(
            r#"<?php
final class SomeClass
{
    protected function prepare()
    {
    }
}"#,
            r#"<?php
final class SomeClass
{
}"#,
        );
    }

    #[test]
    fn drops_an_empty_constructor_of_an_anonymous_class() {
        assert(
            r#"<?php
$object = new class {
    public function __construct()
    {
    }
};"#,
            r#"<?php
$object = new class
{
};"#,
        );
    }

    #[test]
    fn keeps_an_empty_public_method_of_an_anonymous_class_used_as_a_callable() {
        let source = r#"<?php
final class ControllerFactoryTest
{
    public function test(): void
    {
        $nonCrudController = new class {
            public function index(): void
            {
            }
        };

        $this->controllerResolver
            ->expects($this->once())
            ->method('getController')
            ->willReturn([$nonCrudController, 'index']);
    }
}"#;
        assert_with_collector(source, source);
    }

    #[test]
    fn drops_empty_private_and_protected_methods_of_an_anonymous_class() {
        assert(
            r#"<?php
$object = new class {
    public function run()
    {
        return 1;
    }

    protected function prepare()
    {
    }

    private function reset()
    {
    }
};"#,
            r#"<?php
$object = new class {
    public function run()
    {
        return 1;
    }
};"#,
        );
    }

    #[test]
    fn keeps_an_empty_constructor_of_a_non_final_class() {
        assert(
            "<?php\nclass SomeClass\n{\n    public function __construct()\n    {\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function __construct()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_private_constructor() {
        assert(
            "<?php\nfinal class SomeClass\n{\n    private function __construct()\n    {\n    }\n}",
            "<?php\nfinal class SomeClass\n{\n    private function __construct()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_constructor_with_parameters() {
        assert(
            "<?php\nfinal class SomeClass\n{\n    public function __construct(string $reason = '')\n    {\n    }\n}",
            "<?php\nfinal class SomeClass\n{\n    public function __construct(string $reason = '')\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_constructor_with_a_promoted_property() {
        assert(
            "<?php\nfinal class SomeClass\n{\n    public function __construct(private int $value)\n    {\n    }\n}",
            "<?php\nfinal class SomeClass\n{\n    public function __construct(private int $value)\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_an_empty_method_of_a_class_with_a_parent() {
        assert(
            "<?php\nfinal class SomeClass extends ParentClass\n{\n    private function prepare()\n    {\n    }\n}",
            "<?php\nfinal class SomeClass extends ParentClass\n{\n    private function prepare()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_an_empty_method_of_a_class_implementing_an_interface() {
        assert(
            "<?php\nfinal class SomeClass implements SomeInterface\n{\n    public function __construct()\n    {\n    }\n}",
            "<?php\nfinal class SomeClass implements SomeInterface\n{\n    public function __construct()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_an_empty_method_of_a_class_using_a_trait() {
        assert(
            "<?php\nfinal class SomeClass\n{\n    use SomeTrait;\n\n    private function prepare()\n    {\n    }\n}",
            "<?php\nfinal class SomeClass\n{\n    use SomeTrait;\n\n    private function prepare()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_an_empty_public_method() {
        assert(
            "<?php\nfinal class SomeClass\n{\n    public function prepare()\n    {\n    }\n}",
            "<?php\nfinal class SomeClass\n{\n    public function prepare()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_an_empty_private_method_that_is_called() {
        assert(
            "<?php\nclass SomeClass\n{\n    public function run()\n    {\n        $this->prepare();\n    }\n\n    private function prepare()\n    {\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run()\n    {\n        $this->prepare();\n    }\n\n    private function prepare()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_an_empty_private_method_referenced_as_a_callable_string() {
        assert(
            "<?php\nclass SomeClass\n{\n    public function run()\n    {\n        return [$this, 'prepare'];\n    }\n\n    private function prepare()\n    {\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run()\n    {\n        return [$this, 'prepare'];\n    }\n\n    private function prepare()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_every_empty_private_method_when_the_class_calls_by_computed_name() {
        assert(
            "<?php\nclass SomeClass\n{\n    public function run($name)\n    {\n        $this->$name();\n    }\n\n    private function prepare()\n    {\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run($name)\n    {\n        $this->$name();\n    }\n\n    private function prepare()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_an_empty_method_with_a_docblock() {
        assert(
            "<?php\nfinal class SomeClass\n{\n    /**\n     * @deprecated\n     */\n    public function __construct()\n    {\n    }\n}",
            "<?php\nfinal class SomeClass\n{\n    /**\n     * @deprecated\n     */\n    public function __construct()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_an_empty_method_with_a_comment_in_its_body() {
        assert(
            "<?php\nfinal class SomeClass\n{\n    private function prepare()\n    {\n        // intentionally empty\n    }\n}",
            "<?php\nfinal class SomeClass\n{\n    private function prepare()\n    {\n        // intentionally empty\n    }\n}",
        );
    }

    #[test]
    fn keeps_an_empty_method_with_an_attribute() {
        assert(
            "<?php\nfinal class SomeClass\n{\n    #[Required]\n    private function prepare()\n    {\n    }\n}",
            "<?php\nfinal class SomeClass\n{\n    #[Required]\n    private function prepare()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_an_empty_invoke() {
        assert(
            "<?php\nfinal class SomeClass\n{\n    public function __invoke()\n    {\n    }\n}",
            "<?php\nfinal class SomeClass\n{\n    public function __invoke()\n    {\n    }\n}",
        );
    }

    #[test]
    fn drops_an_empty_destruct_and_isset() {
        assert(
            "<?php\nfinal class SomeClass\n{\n    public $name;\n\n    public function __isset($name)\n    {\n    }\n\n    public function __destruct()\n    {\n    }\n}",
            "<?php\nfinal class SomeClass\n{\n    public $name;\n}",
        );
    }

    #[test]
    fn keeps_empty_magic_methods_of_a_null_object() {
        let source = "<?php\nfinal class SomeClass\n{\n    public function __call($name, $arguments)\n    {\n    }\n\n    public static function __callStatic($name, $arguments)\n    {\n    }\n\n    public function __get($name)\n    {\n    }\n\n    public function __set($name, $value)\n    {\n    }\n\n    public function __unset($name)\n    {\n    }\n}";
        assert_with_collector(source, source);
    }

    #[test]
    fn keeps_an_empty_magic_set_of_a_read_only_class() {
        let source = "<?php\nfinal class SomeClass\n{\n    private array $values = ['host' => 'localhost'];\n\n    public function __get(string $name)\n    {\n        return $this->values[$name] ?? null;\n    }\n\n    public function __set(string $name, $value)\n    {\n    }\n}";
        assert_with_collector(source, source);
    }

    #[test]
    fn keeps_a_private_clone() {
        assert(
            "<?php\nfinal class SomeClass\n{\n    private function __clone()\n    {\n    }\n}",
            "<?php\nfinal class SomeClass\n{\n    private function __clone()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_an_abstract_method() {
        assert(
            "<?php\nabstract class SomeClass\n{\n    abstract protected function prepare();\n}",
            "<?php\nabstract class SomeClass\n{\n    abstract protected function prepare();\n}",
        );
    }

    #[test]
    fn keeps_a_non_empty_method() {
        assert(
            "<?php\nfinal class SomeClass\n{\n    private function prepare()\n    {\n        echo 1;\n    }\n}",
            "<?php\nfinal class SomeClass\n{\n    private function prepare()\n    {\n        echo 1;\n    }\n}",
        );
    }

    #[test]
    fn keeps_an_empty_public_method_nothing_calls() {
        let source = "<?php\nfinal class SomeClass\n{\n    /**\n     * @param int $value\n     */\n    public function prepare($value)\n    {\n    }\n}";
        assert_with_collector(source, source);
    }

    #[test]
    fn drops_an_empty_method_no_scanned_parent_declares_keeps_the_override() {
        assert_with_collector(
            "<?php\nfinal class SomeClass extends ParentClass\n{\n    protected function run()\n    {\n    }\n\n    protected function prepare()\n    {\n    }\n}\n\nclass ParentClass\n{\n    protected function run()\n    {\n        echo 1;\n    }\n}",
            "<?php\nfinal class SomeClass extends ParentClass\n{\n    protected function run()\n    {\n    }\n}\n\nclass ParentClass\n{\n    protected function run()\n    {\n        echo 1;\n    }\n}",
        );
    }

    #[test]
    fn keeps_an_empty_method_of_a_class_whose_parent_is_unknown() {
        assert_with_collector(
            "<?php\nfinal class SomeClass extends UnknownParent\n{\n    protected function prepare()\n    {\n    }\n}",
            "<?php\nfinal class SomeClass extends UnknownParent\n{\n    protected function prepare()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_documented_constructor_of_an_attribute_class() {
        assert_with_collector(
            "<?php\n#[\\Attribute]\nfinal class SomeAttribute\n{\n    /**\n     * @param string $name\n     */\n    public function __construct()\n    {\n    }\n}",
            "<?php\n#[\\Attribute]\nfinal class SomeAttribute\n{\n    /**\n     * @param string $name\n     */\n    public function __construct()\n    {\n    }\n}",
        );
    }

    #[test]
    fn drops_an_empty_method_of_a_class_whose_parent_does_not_exist() {
        assert_taking_unknown_classes_as_missing(
            "<?php\nfinal class SomeClass extends MissingParent\n{\n    protected function prepare()\n    {\n    }\n}",
            "<?php\nfinal class SomeClass extends MissingParent\n{\n}",
        );
    }

    #[test]
    fn keeps_an_empty_method_of_a_class_extending_a_native_class() {
        assert_taking_unknown_classes_as_missing(
            "<?php\nfinal class SomeClass extends \\ArrayObject\n{\n    public function count(): int\n    {\n    }\n}",
            "<?php\nfinal class SomeClass extends \\ArrayObject\n{\n    public function count(): int\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_an_empty_public_presenter_method() {
        let source =
            "<?php\nfinal class SomePresenter extends Presenter\n{\n    public function letItGo()\n    {\n    }\n}";
        assert_taking_unknown_classes_as_missing(source, source);
    }

    #[test]
    fn treats_classes_as_final() {
        let mut rule = RemoveEmptyClassMethod::new();
        rule.treat_classes_as_final();
        assert_rule(
            &rule,
            "<?php\nclass Foo\n{\n    protected function run()\n    {\n    }\n\n    public function keep()\n    {\n        return 1;\n    }\n}",
            "<?php\nclass Foo\n{\n    public function keep()\n    {\n        return 1;\n    }\n}",
        );
    }
}
