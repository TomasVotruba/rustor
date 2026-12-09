//! Copies the `@param` array type of a constructor parameter onto the private `array` property it is assigned
//! to as a `@var` tag: `$this->names = $names;` under `@param string[] $names` gives the property
//! `@var string[]`. Unlike Rector it needs the property private and written only by that assignment, and the
//! parameter used by nothing else in the constructor, so the property provably holds what the tag describes.

use php_parser::ast::{Node, StmtClassMethod};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::arraydoc::{self, VarWrites};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect;
use rustor_base::rule::internal::{docblock, docclass, localcallee, propertywrite};

pub struct AddVarArrayDocFromConstructorParam;

impl Rule for AddVarArrayDocFromConstructorParam {
    fn name(&self) -> &'static str {
        "add-var-array-doc-from-constructor-param"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let imports = docclass::collect(root);
        let mut writes = VarWrites::default();
        let mut changed = false;
        localcallee::each_class(root, &mut |class_node, class| {
            let Some(constructor) = localcallee::method(class, "__construct") else {
                return;
            };
            let Some(Node::StmtStmtList(body)) = &constructor.stmt else {
                return;
            };
            let body = body.stmts.as_deref().unwrap_or_default();
            let properties = arraydoc::untyped_array_properties(class);
            if properties.is_empty() {
                return;
            }
            let property_writes = propertywrite::collect(class_node);
            if property_writes.computed {
                return;
            }

            for property in properties {
                if !property.is_private()
                    || property_writes.counts.get(property.name).copied().unwrap_or_default() != 1
                    || arraydoc::handed_to_call(class, property.name)
                {
                    continue;
                }
                let Some(parameter_name) = assigned_parameter(body, property.name) else {
                    continue;
                };
                let variable = format!("${parameter_name}");
                if !is_plain_parameter(constructor, &variable) || occurrences(body, &variable) != 1 {
                    continue;
                }
                let Some(param_type) =
                    arraydoc::tag_type(docblock::method_leading_token(constructor), "@param", &variable)
                else {
                    continue;
                };
                if param_type.is_empty() {
                    continue;
                }
                if let Some(typ) = arraydoc::parse_doc(&param_type, Some(&imports)) {
                    let typ = typ.as_array();
                    if typ.is_array() {
                        changed = true;
                        writes.set_var_type(&property, &typ);
                    }
                }
            }
        });
        arraydoc::write_var_tags(context.arena, root, &writes);
        changed
    }
}

/// The name of the parameter a top-level `$this->name = $parameter;` statement of the constructor assigns.
fn assigned_parameter<'a>(body: &[Node<'a>], property_name: &str) -> Option<&'a str> {
    for statement in body {
        let Node::StmtExpression(expression) = statement else {
            continue;
        };
        let Some(Node::ExprAssign(assign)) = &expression.expr else {
            continue;
        };
        if arraydoc::this_property_name(assign.var.as_ref()) == Some(property_name) {
            let name = arraydoc::variable_name(assign.expr.as_ref());
            let name = name.strip_prefix('$').unwrap_or(name);
            return (!name.is_empty()).then_some(name);
        }
    }
    None
}

/// Whether the parameter, named with its `$`, is passed by value, not variadic and not promoted.
fn is_plain_parameter(method: &StmtClassMethod<'_>, variable: &str) -> bool {
    for parameter in method.params.iter().flatten() {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        if arraydoc::variable_name(parameter.var.as_ref()) == variable {
            return parameter.ampersand_tkn.is_none()
                && parameter.variadic_tkn.is_none()
                && parameter
                    .modifiers
                    .as_ref()
                    .is_none_or(|modifiers| modifiers.is_empty());
        }
    }
    false
}

/// Counts the variable, named with its `$`, in the body; a variable-variable may be any variable, so it counts
/// too.
fn occurrences(body: &[Node<'_>], name: &str) -> usize {
    let mut count = 0;
    for statement in body {
        inspect(statement, &mut |node| {
            if let Node::ExprVariable(variable) = node
                && identifier_name(variable.name.as_ref()).is_none_or(|variable_name| variable_name == name)
            {
                count += 1;
            }
            true
        });
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn copies_the_param_type() {
        assert_rule(
            &AddVarArrayDocFromConstructorParam,
            r#"<?php

final class SomeClass
{
    private array $names = [];

    /**
     * @param string[] $names
     */
    public function __construct(array $names)
    {
        $this->names = $names;
    }
}"#,
            r#"<?php

final class SomeClass
{
    /**
     * @var string[]
     */
    private array $names = [];

    /**
     * @param string[] $names
     */
    public function __construct(array $names)
    {
        $this->names = $names;
    }
}"#,
        );
    }

    #[test]
    fn overrides_a_dummy_array_tag() {
        assert_rule(
            &AddVarArrayDocFromConstructorParam,
            r#"<?php

final class SomeClass
{
    /**
     * @var array
     */
    private array $names = [];

    /**
     * @param string[] $names
     */
    public function __construct(array $names)
    {
        $this->names = $names;
    }
}"#,
            r#"<?php

final class SomeClass
{
    /**
     * @var string[]
     */
    private array $names = [];

    /**
     * @param string[] $names
     */
    public function __construct(array $names)
    {
        $this->names = $names;
    }
}"#,
        );
    }

    #[test]
    fn reads_a_list_as_an_array() {
        assert_rule(
            &AddVarArrayDocFromConstructorParam,
            r#"<?php

final class SomeClass
{
    private array $names;

    /**
     * @param list<string> $names
     */
    public function __construct(array $names)
    {
        $this->names = $names;
    }
}"#,
            r#"<?php

final class SomeClass
{
    /**
     * @var string[]
     */
    private array $names;

    /**
     * @param list<string> $names
     */
    public function __construct(array $names)
    {
        $this->names = $names;
    }
}"#,
        );
    }

    #[test]
    fn skips_an_untyped_property() {
        let source = r#"<?php

final class SomeClass
{
    private $names = [];

    /**
     * @param string[] $names
     */
    public function __construct(array $names)
    {
        $this->names = $names;
    }
}"#;
        assert_rule(&AddVarArrayDocFromConstructorParam, source, source);
    }

    #[test]
    fn skips_a_nullable_param_type() {
        let source = r#"<?php

final class SomeClass
{
    private array $names = [];

    /**
     * @param string[]|null $names
     */
    public function __construct(array $names)
    {
        $this->names = $names;
    }
}"#;
        assert_rule(&AddVarArrayDocFromConstructorParam, source, source);
    }

    #[test]
    fn skips_a_reassigned_param() {
        let source = r#"<?php

final class SomeClass
{
    private array $names = [];

    /**
     * @param string[] $names
     */
    public function __construct(array $names)
    {
        $names[] = 1;
        $this->names = $names;
    }
}"#;
        assert_rule(&AddVarArrayDocFromConstructorParam, source, source);
    }

    #[test]
    fn skips_a_property_written_elsewhere() {
        let source = r#"<?php

final class SomeClass
{
    private array $names = [];

    /**
     * @param string[] $names
     */
    public function __construct(array $names)
    {
        $this->names = $names;
    }

    public function add(int $number): void
    {
        $this->names[] = $number;
    }
}"#;
        assert_rule(&AddVarArrayDocFromConstructorParam, source, source);
    }

    #[test]
    fn skips_a_public_property() {
        let source = r#"<?php

final class SomeClass
{
    public array $names = [];

    /**
     * @param string[] $names
     */
    public function __construct(array $names)
    {
        $this->names = $names;
    }
}"#;
        assert_rule(&AddVarArrayDocFromConstructorParam, source, source);
    }
}
