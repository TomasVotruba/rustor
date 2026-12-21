//! Drops the trailing constructor parameters the constructor body never reads.
//! Only a trailing run goes, as PHP ignores surplus positional arguments. A
//! named argument in the same file for the class keeps the constructor as it
//! is. A class with a parent, an interface, a used trait or property hooks is
//! left alone, as is an abstract or `#[Attribute]` class.

use std::collections::HashSet;

use php_parser::ast::{Arena, Node, StmtClass, StmtClassMethod};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::last_name_part;
use rustor_base::rule::internal::{funccall, nodeutil, nodewalk, paramremove, variablescope};

/// Functions that read a function's arguments without naming the parameter.
const ARGUMENT_READERS: &[&str] = &["func_get_args", "func_get_arg", "func_num_args", "debug_backtrace"];

/// Removes trailing unused constructor parameters.
pub struct RemoveUnusedConstructorParam;

impl Rule for RemoveUnusedConstructorParam {
    fn name(&self) -> &'static str {
        "remove-unused-constructor-param"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["__construct"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let named_news = collect_named_argument_news(root);
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node {
                changed |= refactor_class(arena, class, &named_news);
            }
            true
        });
        changed
    }
}

fn refactor_class<'a>(arena: &'a Arena, class: &mut StmtClass<'a>, named_news: &HashSet<String>) -> bool {
    if class.extends.is_some()
        || class
            .implements
            .as_ref()
            .is_some_and(|implements| !implements.is_empty())
        || is_abstract(class)
        || is_attribute_class(class)
        || has_hidden_members(class)
    {
        return false;
    }
    if named_news.contains("self")
        || named_news.contains("static")
        || named_news.contains("*")
        || has_named_argument(class.args.as_deref())
    {
        return false;
    }
    if let Some(class_name) = nodeutil::identifier_name(class.name.as_ref())
        && named_news.contains(&class_name.to_lowercase())
    {
        return false;
    }

    for statement in class.stmts.iter_mut().flatten() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        if !nodeutil::identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("__construct"))
        {
            continue;
        }
        return !has_hooked_param(method) && remove_trailing_unused_params(arena, method);
    }
    false
}

fn remove_trailing_unused_params<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>) -> bool {
    let Some(body @ Node::StmtStmtList(_)) = method.stmt.as_ref() else {
        return false;
    };
    let Some(used) = used_variables(body) else {
        return false;
    };

    let mut drop = Vec::new();
    let mut names = HashSet::new();
    for (index, param) in method.params.as_deref().unwrap_or_default().iter().enumerate().rev() {
        match removable_param_name(param) {
            Some(name) if !used.contains(name) => {
                drop.push(index);
                names.insert(name.to_string());
            }
            _ => break,
        }
    }
    if drop.is_empty() || !paramremove::can_remove_param_tags(method, &names) {
        return false;
    }

    paramremove::remove_params(arena, method, &drop);
    paramremove::remove_param_tags(arena, method, &names);
    true
}

/// The name of a plain parameter - not promoted, by reference, variadic,
/// attributed or commented.
fn removable_param_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    let Node::Parameter(parameter) = node else {
        return None;
    };
    if parameter
        .modifiers
        .as_ref()
        .is_some_and(|modifiers| !modifiers.is_empty())
        || parameter.attr_groups.as_ref().is_some_and(|groups| !groups.is_empty())
        || parameter.hooks.is_some()
        || parameter.ampersand_tkn.is_some()
        || parameter.variadic_tkn.is_some()
        || !nodewalk::comment_text(node).is_empty()
    {
        return None;
    }
    let Some(Node::ExprVariable(variable)) = parameter.var.as_ref() else {
        return None;
    };
    nodeutil::identifier_name(variable.name.as_ref())
}

/// The variable names a constructor body mentions, or none when the body may
/// read its arguments without naming them. A nested class only counts with the
/// arguments of its `new class(...)`.
fn used_variables(body: &Node<'_>) -> Option<HashSet<String>> {
    if variablescope::has_hidden_access(body) {
        return None;
    }
    let mut used = HashSet::new();
    let mut opaque = false;
    visit_used(body, &mut used, &mut opaque);
    (!opaque).then_some(used)
}

fn visit_used(node: &Node<'_>, used: &mut HashSet<String>, opaque: &mut bool) {
    nodewalk::inspect(node, &mut |node| match node {
        Node::StmtClass(class) => {
            for argument in class.args.iter().flatten() {
                visit_used(argument, used, opaque);
            }
            false
        }
        Node::ExprVariable(variable) => {
            if let Some(name) = nodeutil::identifier_name(variable.name.as_ref()) {
                used.insert(name.to_string());
            }
            true
        }
        Node::ScalarEncapsedStringVar(variable) => {
            if let Some(name) = nodeutil::identifier_name(variable.name.as_ref()) {
                used.insert(format!("${name}"));
            }
            true
        }
        Node::ExprFunctionCall(call) => {
            match funccall::single_name_part(call.function.as_ref()) {
                Some(part) if !ARGUMENT_READERS.contains(&nodeutil::text(part.value).to_lowercase().as_str()) => {}
                _ => *opaque = true,
            }
            true
        }
        _ => true,
    });
}

fn is_abstract(class: &StmtClass<'_>) -> bool {
    class.modifiers.iter().flatten().any(|modifier| {
        nodeutil::identifier_name(Some(modifier)).is_some_and(|name| name.eq_ignore_ascii_case("abstract"))
    })
}

/// Whether the class is marked `#[Attribute]`, whose constructor parameters
/// are its public contract.
fn is_attribute_class(class: &StmtClass<'_>) -> bool {
    class.attr_groups.iter().flatten().any(|group| {
        let Node::AttributeGroup(group) = group else {
            return false;
        };
        group.attrs.iter().flatten().any(|attribute| {
            matches!(attribute, Node::Attribute(attribute)
                if last_name_part(attribute.name.as_ref()).eq_ignore_ascii_case("Attribute"))
        })
    })
}

/// Whether the class uses a trait, which may declare an abstract constructor,
/// or declares property hooks.
fn has_hidden_members(class: &StmtClass<'_>) -> bool {
    class.stmts.iter().flatten().any(|statement| match statement {
        Node::StmtTraitUse(_) => true,
        Node::StmtPropertyList(list) => list.hooks.is_some(),
        _ => false,
    })
}

fn has_hooked_param(method: &StmtClassMethod<'_>) -> bool {
    method
        .params
        .iter()
        .flatten()
        .any(|param| matches!(param, Node::Parameter(parameter) if parameter.hooks.is_some()))
}

/// The lowercased last name part of every class instantiated with a named
/// argument in the file, `*` for a computed class name.
fn collect_named_argument_news(root: &Node<'_>) -> HashSet<String> {
    let mut names = HashSet::new();
    nodewalk::inspect(root, &mut |node| {
        let Node::ExprNew(new) = node else {
            return true;
        };
        if !has_named_argument(new.args.as_deref()) {
            return true;
        }
        match new.class.as_ref() {
            Some(Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)) => {
                names.insert(last_name_part(new.class.as_ref()).to_lowercase());
            }
            // an anonymous class checks its own arguments
            Some(Node::StmtClass(_)) => {}
            // a computed class name may instantiate any class
            _ => {
                names.insert("*".to_string());
            }
        }
        true
    });
    names
}

fn has_named_argument(arguments: Option<&[Node<'_>]>) -> bool {
    arguments
        .unwrap_or_default()
        .iter()
        .any(|argument| matches!(argument, Node::Argument(argument) if argument.name.is_some()))
}

#[cfg(test)]
mod tests {
    use super::RemoveUnusedConstructorParam;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveUnusedConstructorParam, source, expected);
    }

    #[test]
    fn drops_trailing_unused_params() {
        check(
            r#"<?php
final class SomeClass
{
    private $hey;

    public function __construct($hey, $man, $thisIsMe)
    {
        $this->hey = $hey;
    }
}"#,
            r#"<?php
final class SomeClass
{
    private $hey;

    public function __construct($hey)
    {
        $this->hey = $hey;
    }
}"#,
        );
    }

    #[test]
    fn drops_a_plain_param_after_a_promoted_one_and_its_param_tag() {
        check(
            r#"<?php
final class SomeClass
{
    /**
     * @param stdClass $std
     */
    public function __construct(private stdClass $demofile, stdClass $std)
    {
    }
}"#,
            r#"<?php
final class SomeClass
{
    public function __construct(private stdClass $demofile)
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_an_unused_param_before_a_used_one() {
        check(
            r#"<?php
final class SomeClass
{
    public function __construct($unused, $used)
    {
        echo $used;
    }
}"#,
            r#"<?php
final class SomeClass
{
    public function __construct($unused, $used)
    {
        echo $used;
    }
}"#,
        );
    }

    #[test]
    fn counts_a_nested_anonymous_class_by_its_arguments_only() {
        check(
            r#"<?php
final class SomeClass
{
    public function __construct($hey, $man)
    {
        new class($hey) {
            public function __construct($man)
            {
            }
        };
    }
}"#,
            r#"<?php
final class SomeClass
{
    public function __construct($hey)
    {
        new class($hey) {
            public function __construct()
            {
            }
        };
    }
}"#,
        );
    }

    #[test]
    fn keeps_params_read_by_closures_compact_or_func_get_args() {
        check(
            r#"<?php
final class First
{
    public function __construct($hey, $man)
    {
        (function () use ($man) {
            echo $man;
        })();
        echo $hey;
    }
}

final class Second
{
    public function __construct($hey, $man)
    {
        $this->data = compact('hey', 'man');
    }
}

final class Third
{
    public function __construct($hey, $man)
    {
        $this->data = func_get_args();
    }
}"#,
            r#"<?php
final class First
{
    public function __construct($hey, $man)
    {
        (function () use ($man) {
            echo $man;
        })();
        echo $hey;
    }
}

final class Second
{
    public function __construct($hey, $man)
    {
        $this->data = compact('hey', 'man');
    }
}

final class Third
{
    public function __construct($hey, $man)
    {
        $this->data = func_get_args();
    }
}"#,
        );
    }

    #[test]
    fn keeps_classes_whose_constructor_signature_may_be_dictated_elsewhere() {
        check(
            r#"<?php
class WithParent extends Base
{
    public function __construct($unused)
    {
    }
}

final class WithInterface implements Contract
{
    public function __construct($unused)
    {
    }
}

abstract class IsAbstract
{
    public function __construct($unused)
    {
    }
}

final class WithTrait
{
    use SomeTrait;

    public function __construct($unused)
    {
    }
}

#[\Attribute]
final class IsAttribute
{
    public function __construct(string $unused)
    {
    }
}"#,
            r#"<?php
class WithParent extends Base
{
    public function __construct($unused)
    {
    }
}

final class WithInterface implements Contract
{
    public function __construct($unused)
    {
    }
}

abstract class IsAbstract
{
    public function __construct($unused)
    {
    }
}

final class WithTrait
{
    use SomeTrait;

    public function __construct($unused)
    {
    }
}

#[\Attribute]
final class IsAttribute
{
    public function __construct(string $unused)
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_class_instantiated_with_a_named_argument_in_the_file() {
        check(
            r#"<?php
final class SomeClass
{
    public function __construct($unused = null)
    {
    }
}

$object = new SomeClass(unused: 1);"#,
            r#"<?php
final class SomeClass
{
    public function __construct($unused = null)
    {
    }
}

$object = new SomeClass(unused: 1);"#,
        );
    }
}
