//! Copies the `@return` type of a getter onto the `array` property it returns as a `@var` tag: a property
//! returned by `/** @return string[] */ public function getNames(): array { return $this->names; }` gets
//! `@var string[]`.

use php_parser::ast::{Node, StmtClass, StmtClassMethod};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::arraydoc::{self, VarWrites};
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name};
use rustor_base::rule::internal::{docblock, docclass, localcallee};

pub struct AddVarArrayDocFromGetterReturn;

impl Rule for AddVarArrayDocFromGetterReturn {
    fn name(&self) -> &'static str {
        "add-var-array-doc-from-getter-return"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let imports = docclass::collect(root);
        let mut writes = VarWrites::default();
        let mut changed = false;
        localcallee::each_class(root, &mut |_, class| {
            for property in arraydoc::untyped_array_properties(class) {
                let Some(getter) = find_getter(class, property.name) else {
                    continue;
                };
                let Some(return_type) = arraydoc::tag_type(docblock::method_leading_token(getter), "@return", "")
                else {
                    continue;
                };
                if return_type.is_empty() {
                    continue;
                }
                if let Some(typ) = arraydoc::parse_doc(&return_type, Some(&imports)) {
                    changed = true;
                    writes.set_var_type(&property, &typ);
                }
            }
        });
        arraydoc::write_var_tags(context.arena, root, &writes);
        changed
    }
}

/// The first method whose body is only `return $this->name;`, as Rector's PropertyGetterFinder picks it.
fn find_getter<'t, 'a>(class: &'t StmtClass<'a>, name: &str) -> Option<&'t StmtClassMethod<'a>> {
    class.stmts.iter().flatten().find_map(|statement| {
        let Node::StmtClassMethod(method) = statement else {
            return None;
        };
        let method_name = identifier_name(method.name.as_ref())?;
        if method_name.starts_with("__") || has_modifier(method, "abstract") {
            return None;
        }
        let Some(Node::StmtStmtList(body)) = &method.stmt else {
            return None;
        };
        let Some([Node::StmtReturn(return_statement)]) = body.stmts.as_deref() else {
            return None;
        };
        (arraydoc::this_property_name(return_statement.expr.as_ref()) == Some(name)).then_some(&**method)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn copies_the_getter_return() {
        assert_rule(
            &AddVarArrayDocFromGetterReturn,
            r#"<?php
namespace App;

use Foo\Bar;
final class SomeClass
{
    private array $names;

    /**
     * @return string[]
     */
    public function getNames(): array
    {
        return $this->names;
    }
}"#,
            r#"<?php
namespace App;

use Foo\Bar;
final class SomeClass
{
    /**
     * @var string[]
     */
    private array $names;

    /**
     * @return string[]
     */
    public function getNames(): array
    {
        return $this->names;
    }
}"#,
        );
    }

    #[test]
    fn overrides_a_dummy_array_tag() {
        assert_rule(
            &AddVarArrayDocFromGetterReturn,
            r#"<?php
namespace App;

use Foo\Bar;
final class SomeClass
{
    /**
     * @var array
     */
    private array $names;

    /**
     * @return string[]
     */
    public function getNames(): array
    {
        return $this->names;
    }
}"#,
            r#"<?php
namespace App;

use Foo\Bar;
final class SomeClass
{
    /**
     * @var string[]
     */
    private array $names;

    /**
     * @return string[]
     */
    public function getNames(): array
    {
        return $this->names;
    }
}"#,
        );
    }

    #[test]
    fn resolves_an_imported_class() {
        assert_rule(
            &AddVarArrayDocFromGetterReturn,
            r#"<?php
namespace App;

use Foo\Bar;
final class SomeClass
{
    private array $names;

    /**
     * @return Bar[]
     */
    public function getNames(): array
    {
        return $this->names;
    }
}"#,
            r#"<?php
namespace App;

use Foo\Bar;
final class SomeClass
{
    /**
     * @var \Foo\Bar[]
     */
    private array $names;

    /**
     * @return Bar[]
     */
    public function getNames(): array
    {
        return $this->names;
    }
}"#,
        );
    }

    #[test]
    fn styles_an_int_keyed_array() {
        assert_rule(
            &AddVarArrayDocFromGetterReturn,
            r#"<?php
namespace App;

use Foo\Bar;
final class SomeClass
{
    private array $names;

    /**
     * @return array<int, string>
     */
    public function getNames(): array
    {
        return $this->names;
    }
}"#,
            r#"<?php
namespace App;

use Foo\Bar;
final class SomeClass
{
    /**
     * @var string[]
     */
    private array $names;

    /**
     * @return array<int, string>
     */
    public function getNames(): array
    {
        return $this->names;
    }
}"#,
        );
    }

    #[test]
    fn skips_an_untyped_property() {
        let source = r#"<?php
namespace App;

use Foo\Bar;
final class SomeClass
{
    private $names;

    /**
     * @return string[]
     */
    public function getNames(): array
    {
        return $this->names;
    }
}"#;
        assert_rule(&AddVarArrayDocFromGetterReturn, source, source);
    }

    #[test]
    fn skips_a_useful_tag() {
        let source = r#"<?php
namespace App;

use Foo\Bar;
final class SomeClass
{
    /**
     * @var list<string>
     */
    private array $names;

    /**
     * @return string[]
     */
    public function getNames(): array
    {
        return $this->names;
    }
}"#;
        assert_rule(&AddVarArrayDocFromGetterReturn, source, source);
    }

    #[test]
    fn skips_a_mixed_return() {
        let source = r#"<?php
namespace App;

use Foo\Bar;
final class SomeClass
{
    private array $names;

    /**
     * @return mixed[]
     */
    public function getNames(): array
    {
        return $this->names;
    }
}"#;
        assert_rule(&AddVarArrayDocFromGetterReturn, source, source);
    }

    #[test]
    fn skips_a_shape() {
        let source = r#"<?php
namespace App;

use Foo\Bar;
final class SomeClass
{
    private array $names;

    /**
     * @return array{a: int}
     */
    public function getNames(): array
    {
        return $this->names;
    }
}"#;
        assert_rule(&AddVarArrayDocFromGetterReturn, source, source);
    }

    #[test]
    fn skips_a_getter_without_return_tag() {
        let source = r#"<?php

final class SomeClass
{
    private array $names;

    public function getNames(): array
    {
        return $this->names;
    }
}"#;
        assert_rule(&AddVarArrayDocFromGetterReturn, source, source);
    }
}
