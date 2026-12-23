//! Ports Rector's AddParamFromDimFetchKeyUseRector: types an untyped class
//! method parameter used as the offset into a local array literal by the keys
//! that literal declares - `string`, `int`, or `string|int` for both. Requires
//! PHP 7.0+, and 8.0+ for the union.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{ExprArrayDimFetch, Node, StmtClassMethod};
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::dimfetchparam;
use rustor_base::rule::internal::methodparam::add_type;
use rustor_base::rule::internal::methodreturn::file_registry;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::paramtypeguard;
use rustor_base::rule::internal::parentmethod::{self, method_address};
use rustor_base::rule::internal::variablescope::count_variable;

/// Types method parameters used as offsets into local array literals.
#[derive(Default)]
pub struct AddPrivateMethodDimFetchKeyParamType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl AddPrivateMethodDimFetchKeyParamType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddPrivateMethodDimFetchKeyParamType {
            php_version,
            class_registry: None,
        }
    }

    /// Reads parent classes from the project-wide registry.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        AddPrivateMethodDimFetchKeyParamType {
            php_version,
            class_registry: Some(class_registry),
        }
    }

    fn parameter_type(&self, method: &StmtClassMethod<'_>, body: &Node<'_>, name: &str) -> Option<&'static str> {
        let fetches = scoped_dim_fetches(body, name);
        if fetches.is_empty() || !paramtypeguard::is_legal(body, name) {
            return None;
        }
        let mut kinds = HashSet::new();
        for fetch in fetches {
            let array_name = variable_name(fetch.var.as_ref())?;
            if array_name == "$this" || array_name == name {
                return None;
            }
            kinds = HashSet::new();
            if !collect_literal_keys(method, body, array_name, &mut kinds) || kinds.is_empty() {
                return None;
            }
        }
        if !kinds.contains("int") {
            return Some("string");
        }
        if !kinds.contains("string") {
            return Some("int");
        }
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return None;
        }
        Some("string|int")
    }
}

impl Rule for AddPrivateMethodDimFetchKeyParamType {
    fn name(&self) -> &'static str {
        "add-private-method-dim-fetch-key-param-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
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

        let mut decisions: HashMap<usize, Vec<(usize, &'static str)>> = HashMap::new();
        let owners = parentmethod::owners(root);
        inspect(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            for statement in class.stmts.iter().flatten() {
                let Node::StmtClassMethod(method) = statement else {
                    continue;
                };
                let params = method.params.as_deref().unwrap_or_default();
                if params.is_empty() {
                    continue;
                }
                let Some(body @ Node::StmtStmtList(_)) = &method.stmt else {
                    continue;
                };
                let owner = owners.get(&method_address(method)).copied();
                if parentmethod::has_parent_class_method(method, owner, class_registry) {
                    continue;
                }
                for (index, parameter) in params.iter().enumerate() {
                    let Node::Parameter(parameter) = parameter else {
                        continue;
                    };
                    if parameter.r#type.is_some()
                        || parameter.ampersand_tkn.is_some()
                        || parameter.variadic_tkn.is_some()
                    {
                        continue;
                    }
                    let Some(name) = variable_name(parameter.var.as_ref()) else {
                        continue;
                    };
                    if let Some(type_name) = self.parameter_type(method, body, name) {
                        decisions
                            .entry(method_address(method))
                            .or_default()
                            .push((index, type_name));
                    }
                }
            }
            true
        });
        if decisions.is_empty() {
            return false;
        }

        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node
                && let Some(types) = decisions.get(&method_address(method))
            {
                for (index, type_name) in types {
                    if let Some(Node::Parameter(parameter)) =
                        method.params.as_mut().and_then(|params| params.get_mut(*index))
                    {
                        add_type(context.arena, parameter, type_name);
                        changed = true;
                    }
                }
            }
            true
        });
        changed
    }
}

/// The offset reads keyed by the named variable, outside nested closures,
/// functions and classes.
fn scoped_dim_fetches<'t, 'a>(body: &'t Node<'a>, name: &str) -> Vec<&'t ExprArrayDimFetch<'a>> {
    let mut fetches = Vec::new();
    inspect(body, &mut |node| match node {
        Node::ExprClosure(_) | Node::StmtFunction(_) | Node::StmtClass(_) => false,
        Node::ExprArrayDimFetch(fetch) => {
            if variable_name(fetch.dim.as_ref()) == Some(name) {
                fetches.push(&**fetch);
            }
            true
        }
        _ => true,
    });
    fetches
}

/// Adds the key kinds of the array literal the variable is assigned once, when
/// the method neither takes the variable as a parameter nor mentions it other
/// than in that assignment and as an offset base it never writes through.
fn collect_literal_keys(
    method: &StmtClassMethod<'_>,
    body: &Node<'_>,
    array_name: &str,
    kinds: &mut HashSet<&'static str>,
) -> bool {
    let is_parameter = method.params.iter().flatten().any(|parameter| {
        matches!(parameter, Node::Parameter(parameter) if variable_name(parameter.var.as_ref()) == Some(array_name))
    });
    if is_parameter {
        return false;
    }

    let (values, other_write) = dimfetchparam::writes(body, array_name);
    let ([Some(Node::ExprArray(literal))], false) = (values.as_slice(), other_write) else {
        return false;
    };
    let items = literal.items.as_deref().unwrap_or_default();
    if items.is_empty() {
        return false;
    }

    let mut reads = 0;
    inspect(body, &mut |node| {
        if let Node::ExprArrayDimFetch(fetch) = node
            && variable_name(fetch.var.as_ref()) == Some(array_name)
        {
            reads += 1;
        }
        true
    });
    // the assignment's own target is the one mention that is no offset base
    if reads + 1 != count_variable(body, array_name) {
        return false;
    }
    for item in items {
        let Node::ExprArrayItem(item) = item else {
            return false;
        };
        if item.ellipsis_tkn.is_some() {
            return false;
        }
        // a trailing comma leaves an empty item
        if item.val.is_none() {
            continue;
        }
        let Some(kind) = dimfetchparam::key_kind(item.key.as_ref()) else {
            return false;
        };
        kinds.insert(kind);
    }
    true
}

/// A plain variable's name, `$` included.
fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    match node {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(
            &AddPrivateMethodDimFetchKeyParamType::new(Some(Version::new(8, 0))),
            source,
            expected,
        );
    }

    #[test]
    fn types_a_key_of_a_string_keyed_literal() {
        check(
            r"<?php
final class Fixture
{
    private function process($key)
    {
        $items = [
            'first' => 'Firstitem',
            'second' => 'Seconditem',
        ];

        return $items[$key];
    }
}",
            r"<?php
final class Fixture
{
    private function process(string $key)
    {
        $items = [
            'first' => 'Firstitem',
            'second' => 'Seconditem',
        ];

        return $items[$key];
    }
}",
        );
    }

    #[test]
    fn types_a_key_of_a_literal_with_string_and_integer_keys_as_a_union() {
        check(
            r"<?php
final class IntOrString
{
    private function process($key)
    {
        $items = [
            'first' => 'Firstitem',
            111 => 'Seconditem',
            'second' => 'Seconditem',
        ];

        return $items[$key];
    }
}",
            r"<?php
final class IntOrString
{
    private function process(string|int $key)
    {
        $items = [
            'first' => 'Firstitem',
            111 => 'Seconditem',
            'second' => 'Seconditem',
        ];

        return $items[$key];
    }
}",
        );
    }

    #[test]
    fn types_a_key_of_a_list_as_int_numeric_string_keys_included() {
        check(
            r"<?php
final class ListKeys
{
    private function process($index)
    {
        $items = ['zero', '5' => 'five'];

        return $items[$index];
    }
}",
            r"<?php
final class ListKeys
{
    private function process(int $index)
    {
        $items = ['zero', '5' => 'five'];

        return $items[$index];
    }
}",
        );
    }

    #[test]
    fn types_a_public_method() {
        check(
            r"<?php
final class SomePublic
{
    public function process($key)
    {
        $items = ['first' => 1];

        return $items[$key];
    }
}",
            r"<?php
final class SomePublic
{
    public function process(string $key)
    {
        $items = ['first' => 1];

        return $items[$key];
    }
}",
        );
    }

    #[test]
    fn skips_a_method_of_a_class_with_an_unknown_parent() {
        let source = r"<?php
final class SkipParent extends UnknownParent
{
    public function process($key)
    {
        $items = ['first' => 1];

        return $items[$key];
    }
}";
        check(source, source);
    }

    #[test]
    fn skips_a_key_checked_in_an_if_condition() {
        let source = r"<?php
final class SkipPossiblyNull
{
    private function process($key)
    {
        if ($key === null) {
            return;
        }

        $items = ['first' => 1];

        return $items[$key];
    }
}";
        check(source, source);
    }

    #[test]
    fn skips_an_offset_into_an_array_of_unknown_keys() {
        let source = r"<?php
final class SkipMixClearAndUnclearType
{
    private function process($key, $unclearType)
    {
        if (rand(0, 1)) {
            $items = ['first' => 1];

            return $items[$key];
        }

        return $unclearType[$key];
    }
}";
        check(source, source);
    }

    #[test]
    fn skips_an_array_written_after_its_literal() {
        let source = r"<?php
final class SkipWrittenArray
{
    private function process($key)
    {
        $items = ['first' => 1];
        $items[2] = 2;

        return $items[$key];
    }
}";
        check(source, source);
    }

    #[test]
    fn skips_an_empty_string_key_which_null_reads() {
        let source = r"<?php
final class SkipEmptyKey
{
    private function process($key)
    {
        $items = ['' => 0, 'first' => 1];

        return $items[$key];
    }
}";
        check(source, source);
    }

    #[test]
    fn skips_union_before_php80() {
        let source = r"<?php
final class IntOrString
{
    private function process($key)
    {
        $items = ['first' => 1, 111 => 2];

        return $items[$key];
    }
}";
        assert_rule(
            &AddPrivateMethodDimFetchKeyParamType::new(Some(Version::new(7, 4))),
            source,
            source,
        );
    }
}
