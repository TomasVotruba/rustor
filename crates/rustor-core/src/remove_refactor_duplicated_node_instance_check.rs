//! Drops the opening `if (! $node instanceof Foo) { ... }` guard of a Rector
//! rule's refactor() method when Foo is already the `@param Foo $node` type,
//! or, without such a tag, the sole node type getNodeTypes() returns: Rector
//! only hands refactor() nodes of those types, so the guard can never fire.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass, StmtClassMethod, StmtStmtList};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{self, doc_comment, method_leading_token};
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, remove_statements};

const ABSTRACT_RECTOR: &str = "Rector\\Rector\\AbstractRector";

/// Removes refactor() guards that repeat the declared node type.
#[derive(Default)]
pub struct RemoveRefactorDuplicatedNodeInstanceCheck {
    class_registry: Option<Arc<Registry>>,
}

impl RemoveRefactorDuplicatedNodeInstanceCheck {
    pub fn new() -> Self {
        Self::default()
    }

    /// Recognises Rector rules extending AbstractRector through a scanned
    /// parent.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        RemoveRefactorDuplicatedNodeInstanceCheck {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for RemoveRefactorDuplicatedNodeInstanceCheck {
    fn name(&self) -> &'static str {
        "remove-refactor-duplicated-node-instance-check"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut guards = HashSet::new();
        let mut imports: Option<Imports> = None;
        let file: &Node<'_> = root;
        inspect(file, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if !self.is_rector_rule(class) {
                return true;
            }
            let Some((refactor, body)) = method(class, "refactor") else {
                return true;
            };
            let Some(guard_node @ Node::StmtIf(guard)) = body.stmts.as_deref().unwrap_or_default().first() else {
                return true;
            };
            if guard.else_if.as_ref().is_some_and(|else_ifs| !else_ifs.is_empty()) || guard.r#else.is_some() {
                return true;
            }
            let Some(checked) = negated_node_instance_of(guard.cond.as_ref()) else {
                return true;
            };
            let imports = imports.get_or_insert_with(|| docclass::collect(file));
            let expected = node_param_type(refactor, imports).or_else(|| sole_node_type(class));
            if expected.is_some_and(|expected| expected.eq_ignore_ascii_case(&checked)) {
                guards.insert(address(guard_node));
            }
            true
        });
        if guards.is_empty() {
            return false;
        }

        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node
                && let Some(Node::StmtStmtList(body)) = &mut method.stmt
                && let Some(statements) = &mut body.stmts
            {
                remove_statements(arena, statements, &mut |statement| guards.contains(&address(statement)));
            }
            true
        });
        true
    }
}

impl RemoveRefactorDuplicatedNodeInstanceCheck {
    /// Whether a class extends Rector's AbstractRector, directly or through a
    /// scanned parent.
    fn is_rector_rule(&self, class: &StmtClass<'_>) -> bool {
        let Some(extends) = &class.extends else {
            return false;
        };
        let parent = resolved_name(extends).unwrap_or_default();
        let parent = parent.strip_prefix('\\').unwrap_or(parent);
        if parent.eq_ignore_ascii_case(ABSTRACT_RECTOR) {
            return true;
        }
        !parent.is_empty()
            && self
                .class_registry
                .as_ref()
                .is_some_and(|registry| registry.is_subtype_of(parent, ABSTRACT_RECTOR))
    }
}

fn method<'t, 'a>(class: &'t StmtClass<'a>, name: &str) -> Option<(&'t StmtClassMethod<'a>, &'t StmtStmtList<'a>)> {
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassMethod(class_method) = statement else {
            continue;
        };
        if !identifier_name(class_method.name.as_ref())
            .is_some_and(|method_name| method_name.eq_ignore_ascii_case(name))
        {
            continue;
        }
        return match &class_method.stmt {
            Some(Node::StmtStmtList(body)) => Some((class_method, body)),
            _ => None,
        };
    }
    None
}

/// Matches `! $node instanceof Foo` and returns Foo.
fn negated_node_instance_of(condition: Option<&Node<'_>>) -> Option<String> {
    let Some(Node::ExprBooleanNot(boolean_not)) = condition else {
        return None;
    };
    let Some(Node::ExprInstanceOf(instance_of)) = &boolean_not.expr else {
        return None;
    };
    let Some(Node::ExprVariable(variable)) = &instance_of.expr else {
        return None;
    };
    if identifier_name(variable.name.as_ref()) != Some("$node") {
        return None;
    }
    class_name(instance_of.class.as_ref())
}

/// The class of the `@param Foo $node` tag, when it names a single class.
fn node_param_type(refactor: &StmtClassMethod<'_>, imports: &Imports) -> Option<String> {
    let (_, comment) = doc_comment(method_leading_token(refactor))?;
    let param = docblock::parse(comment)
        .params
        .into_iter()
        .find(|param| param.name == "$node")?;
    imports.resolve(&param.r#type)
}

/// The class of a getNodeTypes() that returns `[Foo::class]`.
fn sole_node_type(class: &StmtClass<'_>) -> Option<String> {
    let (_, body) = method(class, "getNodeTypes")?;
    let Some(Node::StmtReturn(return_statement)) = body.stmts.as_deref().unwrap_or_default().first() else {
        return None;
    };
    let Some(Node::ExprArray(array)) = &return_statement.expr else {
        return None;
    };
    let Some([Node::ExprArrayItem(item)]) = array.items.as_deref() else {
        return None;
    };
    if item.key.is_some() || item.ellipsis_tkn.is_some() {
        return None;
    }
    let Some(Node::ExprClassConstFetch(fetch)) = &item.val else {
        return None;
    };
    if !identifier_name(fetch.r#const.as_ref()).is_some_and(|constant| constant.eq_ignore_ascii_case("class")) {
        return None;
    }
    class_name(fetch.class.as_ref())
}

fn class_name(name: Option<&Node<'_>>) -> Option<String> {
    let name = name.filter(|name| matches!(name, Node::Name(_) | Node::NameFullyQualified(_)))?;
    let resolved = resolved_name(name)?;
    Some(resolved.strip_prefix('\\').unwrap_or(resolved).to_string())
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::{Config, parse};

    use super::RemoveRefactorDuplicatedNodeInstanceCheck;
    use rustor_base::classresolver::Registry;
    use rustor_base::rector::{FileContext, Rule};
    use rustor_base::testing::print;

    fn check(source: &str, expected: &str) {
        let arena = Arena::new();
        let config = Config {
            version: Some(Version::new(8, 2)),
        };
        let result = parse(&arena, source.as_bytes(), config).expect("supported version");
        let mut root = result.root.expect("root node");
        let context = FileContext::new(&arena, &mut root);
        let mut registry = Registry::new();
        registry.collect(&root);
        let before = print(&root);
        let changed =
            RemoveRefactorDuplicatedNodeInstanceCheck::with_registry(Arc::new(registry)).apply(&mut root, &context);
        let actual = print(&root);
        assert!(changed || before == actual, "changed the tree but returned false");
        assert_eq!(actual, expected, "\nexpected:\n{expected}\n\ngot:\n{actual}");
    }

    #[test]
    fn drops_a_guard_repeating_the_param_type() {
        check(
            "<?php
namespace App;

use PhpParser\\Node;
use Rector\\Rector\\AbstractRector;

final class SomeRector extends AbstractRector
{
    public function getNodeTypes(): array
    {
        return [Node\\Stmt\\ClassMethod::class];
    }

    /**
     * @param Node\\Stmt\\ClassMethod $node
     */
    public function refactor(Node $node)
    {
        if (! $node instanceof Node\\Stmt\\ClassMethod) {
            return null;
        }
    }
}
",
            "<?php
namespace App;

use PhpParser\\Node;
use Rector\\Rector\\AbstractRector;

final class SomeRector extends AbstractRector
{
    public function getNodeTypes(): array
    {
        return [Node\\Stmt\\ClassMethod::class];
    }

    /**
     * @param Node\\Stmt\\ClassMethod $node
     */
    public function refactor(Node $node)
    {
    }
}
",
        );
    }

    #[test]
    fn drops_a_guard_repeating_the_sole_node_type() {
        check(
            "<?php
use PhpParser\\Node;
use PhpParser\\Node\\Stmt\\ClassMethod;
use Rector\\Rector\\AbstractRector;

final class SomeRector extends AbstractRector
{
    public function getNodeTypes(): array
    {
        return [ClassMethod::class];
    }

    public function refactor(Node $node)
    {
        if (! $node instanceof ClassMethod) {
            return null;
        }

        return $node;
    }
}
",
            "<?php
use PhpParser\\Node;
use PhpParser\\Node\\Stmt\\ClassMethod;
use Rector\\Rector\\AbstractRector;

final class SomeRector extends AbstractRector
{
    public function getNodeTypes(): array
    {
        return [ClassMethod::class];
    }

    public function refactor(Node $node)
    {
        return $node;
    }
}
",
        );
    }

    #[test]
    fn keeps_a_guard_on_another_node_type() {
        let source = "<?php
use PhpParser\\Node;
use PhpParser\\Node\\Stmt\\ClassMethod;
use PhpParser\\Node\\Stmt\\Class_;
use Rector\\Rector\\AbstractRector;

final class SomeRector extends AbstractRector
{
    public function getNodeTypes(): array
    {
        return [ClassMethod::class, Class_::class];
    }

    public function refactor(Node $node)
    {
        if (! $node instanceof ClassMethod) {
            return null;
        }
    }
}
";
        check(source, source);
    }

    #[test]
    fn keeps_a_guard_differing_from_the_param_type() {
        let source = "<?php
use PhpParser\\Node;
use PhpParser\\Node\\Stmt\\ClassMethod;
use PhpParser\\Node\\Stmt\\Class_;
use Rector\\Rector\\AbstractRector;

final class SomeRector extends AbstractRector
{
    public function getNodeTypes(): array
    {
        return [ClassMethod::class];
    }

    /**
     * @param Class_ $node
     */
    public function refactor(Node $node)
    {
        if (! $node instanceof ClassMethod) {
            return null;
        }
    }
}
";
        check(source, source);
    }

    #[test]
    fn keeps_a_class_that_is_no_rector_rule() {
        let source = "<?php
use PhpParser\\Node;
use PhpParser\\Node\\Stmt\\ClassMethod;

final class SomeVisitor
{
    public function getNodeTypes(): array
    {
        return [ClassMethod::class];
    }

    public function refactor(Node $node)
    {
        if (! $node instanceof ClassMethod) {
            return null;
        }
    }
}
";
        check(source, source);
    }
}
