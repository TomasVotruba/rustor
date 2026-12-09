//! Adds a `@var` array docblock to a private `array` property filled only by bare appends: `$this->items[] =
//! 'item';` gives the property `@var string[]`. Unlike Rector it needs the property private, empty by default,
//! written by nothing but those appends and never handed to a call that could fill it by reference, so the
//! appended values are all it can hold.

use std::collections::HashSet;

use php_parser::ast::{Node, StmtClass};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::arraydoc::{self, Kind, Literals, Type, VarWrites};
use rustor_base::rule::internal::nodewalk::inspect;
use rustor_base::rule::internal::{docclass, localcallee, propertywrite};

/// Rector's TypeNormalizer limit on a printed union; a longer one is widened to mixed and no tag is written. A
/// union of objects only is exempt.
const MAX_UNION_LENGTH: usize = 77;

pub struct AddVarArrayDocFromDimFetchAssign;

impl Rule for AddVarArrayDocFromDimFetchAssign {
    fn name(&self) -> &'static str {
        "add-var-array-doc-from-dim-fetch-assign"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let imports = docclass::collect(root);
        let literals = Literals {
            imports: Some(&imports),
            keep_sole_constant: false,
        };
        let mut writes = VarWrites::default();
        let mut changed = false;
        localcallee::each_class(root, &mut |class_node, class| {
            let properties = arraydoc::untyped_array_properties(class);
            if properties.is_empty() {
                return;
            }
            let property_writes = propertywrite::collect(class_node);
            if property_writes.computed {
                return;
            }
            for property in properties {
                if !property.is_private() || !is_empty_or_missing(property.default) {
                    continue;
                }
                let values = appended_values(class, property.name);
                if values.is_empty()
                    || property_writes.counts.get(property.name).copied().unwrap_or_default() != values.len()
                    || arraydoc::handed_to_call(class, property.name)
                {
                    continue;
                }
                if let Some(item) = item_type(&literals, &values) {
                    changed = true;
                    writes.set_var_type(&property, &arraydoc::array_of(item));
                }
            }
        });
        arraydoc::write_var_tags(context.arena, root, &writes);
        changed
    }
}

fn is_empty_or_missing(default_value: Option<&Node<'_>>) -> bool {
    match default_value {
        None => true,
        Some(Node::ExprArray(array)) => array.items.as_ref().is_none_or(|items| items.is_empty()),
        Some(_) => false,
    }
}

/// The values of every `$this->name[] = value;` in the class, leaving nested classes out, as their `$this` is
/// another object.
fn appended_values<'t, 'a>(class: &'t StmtClass<'a>, name: &str) -> Vec<&'t Node<'a>> {
    let mut values = Vec::new();
    for statement in class.stmts.iter().flatten() {
        inspect(statement, &mut |node| {
            if matches!(node, Node::StmtClass(_)) {
                return false;
            }
            let Node::ExprAssign(assign) = node else {
                return true;
            };
            let Some(Node::ExprArrayDimFetch(dim_fetch)) = &assign.var else {
                return true;
            };
            if dim_fetch.dim.is_none()
                && arraydoc::this_property_name(dim_fetch.var.as_ref()) == Some(name)
                && let Some(value) = &assign.expr
            {
                values.push(value);
            }
            true
        });
    }
    values
}

/// Unites the appended values' types. Distinct arrays, or arrays among other values, are left alone: Rector keeps
/// them apart in an order this port does not model.
fn item_type(literals: &Literals<'_>, values: &[&Node<'_>]) -> Option<Type> {
    let mut types = Vec::new();
    let mut seen = HashSet::new();
    let mut has_array = false;
    for value in values {
        let typ = literals.value(value)?;
        let printed = arraydoc::print(&arraydoc::array_of(typ.clone()))?;
        if !seen.insert(printed) {
            continue;
        }
        has_array |= typ.is_array();
        types.push(typ);
    }
    if has_array && types.len() > 1 {
        return None;
    }

    let item = arraydoc::union(types);
    if item.kind == Kind::Union && !item.members.iter().all(|member| member.kind == Kind::Object) {
        let printed = arraydoc::print(&arraydoc::array_of(item.clone())).unwrap_or_default();
        if printed.len() > MAX_UNION_LENGTH {
            return None;
        }
    }
    Some(item)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn adds_the_appended_type() {
        assert_rule(
            &AddVarArrayDocFromDimFetchAssign,
            r#"<?php

final class SomeClass
{
    private array $items = [];

    public function run(): void
    {
        $this->items[] = 'item1';
    }
}"#,
            r#"<?php

final class SomeClass
{
    /**
     * @var string[]
     */
    private array $items = [];

    public function run(): void
    {
        $this->items[] = 'item1';
    }
}"#,
        );
    }

    #[test]
    fn unites_appended_types() {
        assert_rule(
            &AddVarArrayDocFromDimFetchAssign,
            r#"<?php

final class SomeClass
{
    private array $items = [];

    public function run(): void
    {
        $this->items[] = 'item1';
        $this->items[] = 1;
    }
}"#,
            r#"<?php

final class SomeClass
{
    /**
     * @var array<int|string>
     */
    private array $items = [];

    public function run(): void
    {
        $this->items[] = 'item1';
        $this->items[] = 1;
    }
}"#,
        );
    }

    #[test]
    fn types_an_appended_array() {
        assert_rule(
            &AddVarArrayDocFromDimFetchAssign,
            r#"<?php

final class SomeClass
{
    private array $items = [];

    public function run(): void
    {
        $this->items[] = ['name' => 'John'];
    }
}"#,
            r#"<?php

final class SomeClass
{
    /**
     * @var array<string, string>[]
     */
    private array $items = [];

    public function run(): void
    {
        $this->items[] = ['name' => 'John'];
    }
}"#,
        );
    }

    #[test]
    fn skips_a_keyed_write() {
        let source = r#"<?php

final class SomeClass
{
    private array $items = [];

    public function run(): void
    {
        $this->items[] = 'item1';
        $this->items['error'] = 'some error';
    }
}"#;
        assert_rule(&AddVarArrayDocFromDimFetchAssign, source, source);
    }

    #[test]
    fn skips_a_useful_tag() {
        let source = r#"<?php

final class SomeClass
{
    /**
     * @var list<string>
     */
    private array $items = [];

    public function run(): void
    {
        $this->items[] = 'item1';
    }
}"#;
        assert_rule(&AddVarArrayDocFromDimFetchAssign, source, source);
    }

    #[test]
    fn skips_a_filled_default() {
        let source = r#"<?php

final class SomeClass
{
    private array $items = [1];

    public function run(): void
    {
        $this->items[] = 'item1';
    }
}"#;
        assert_rule(&AddVarArrayDocFromDimFetchAssign, source, source);
    }

    #[test]
    fn skips_a_property_passed_by_reference() {
        let source = r#"<?php

final class SomeClass
{
    private array $items = [];

    public function run(): void
    {
        $this->items[] = 'item1';
        array_push($this->items, 1);
    }
}"#;
        assert_rule(&AddVarArrayDocFromDimFetchAssign, source, source);
    }

    #[test]
    fn skips_an_untyped_value() {
        let source = r#"<?php

final class SomeClass
{
    private array $items = [];

    public function run(): void
    {
        $this->items[] = $this->value();
    }
}"#;
        assert_rule(&AddVarArrayDocFromDimFetchAssign, source, source);
    }

    #[test]
    fn skips_a_public_property() {
        let source = r#"<?php

final class SomeClass
{
    public array $items = [];

    public function run(): void
    {
        $this->items[] = 'item1';
    }
}"#;
        assert_rule(&AddVarArrayDocFromDimFetchAssign, source, source);
    }
}
