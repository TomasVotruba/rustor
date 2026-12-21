//! Aligns an override's parameter list with the parent method it overrides,
//! as PHP 8 requires: parameters the parent declares beyond the override's are
//! appended, and parameters the override adds get a `= null` default. The
//! parent is a scanned class or a native class from the PhpStorm stubs; a
//! parentless class aligns with the one scanned interface declaring the method.

use std::sync::Arc;

use php_parser::ast::{
    Arena, ExprVariable, Identifier, IntoNode, Node, Parameter as ParameterNode, StmtClassMethod, Vec,
};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::classsignature::{Collector, Method, Parameter, Type};
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::{docblock, jmspropertytype, nativeclass, nodewalk, tokens, variablescope};

/// Adds the parameters an override misses from its parent method.
#[derive(Default)]
pub struct AddParamFromParentMethod {
    collector: Option<Arc<Collector>>,
}

impl AddParamFromParentMethod {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads parent methods from the project-wide collector. Without one, only
    /// the classes of the file itself are known.
    pub fn with_collector(collector: Arc<Collector>) -> Self {
        AddParamFromParentMethod {
            collector: Some(collector),
        }
    }
}

impl Rule for AddParamFromParentMethod {
    fn name(&self) -> &'static str {
        "add-param-from-parent-method"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["extends", "implements"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let file_collector;
        let collector = match self.collector.as_deref() {
            Some(collector) => collector,
            None => {
                let mut collector = Collector::new();
                collector.collect(root);
                file_collector = collector;
                &file_collector
            }
        };
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            let has_implements = !class.implements.as_deref().unwrap_or_default().is_empty();
            if class.extends.is_none() && !has_implements {
                return true;
            }
            let Some(class_fqn) = attributes_resolved_name(&class.attributes) else {
                return true;
            };
            let extends = class
                .extends
                .as_ref()
                .map(|extends| resolved_name(extends).unwrap_or_default());
            for statement in class.stmts.iter_mut().flatten() {
                let Node::StmtClassMethod(method) = statement else {
                    continue;
                };
                let Some(method_name) = identifier_name(method.name.as_ref()) else {
                    continue;
                };
                if method_name.eq_ignore_ascii_case("__construct") {
                    continue;
                }
                let found = match extends {
                    Some(_) => collector.parent_method(class_fqn, method_name),
                    None => collector.interface_method(class_fqn, method_name),
                };
                let (parent_method, attributes) = match (found, extends) {
                    (Some(found), _) => (found.clone(), std::vec::Vec::new()),
                    (None, Some(parent_fqn)) => {
                        let Some(native) = native_parent_method(collector, parent_fqn, method_name) else {
                            continue;
                        };
                        native
                    }
                    (None, None) => continue,
                };
                if parent_method.visibility == "private" {
                    continue;
                }
                let own = method.params.as_deref().unwrap_or_default();
                // a variadic accepts every parent argument, and nothing can follow it
                if matches!(own.last(), Some(Node::Parameter(last)) if last.variadic_tkn.is_some()) {
                    continue;
                }
                let own_count = own.len();
                let parent_count = parent_method.params.len();
                if own_count < parent_count {
                    changed |= append_parent_parameters(arena, method, &parent_method.params, &attributes);
                } else if own_count > parent_count {
                    changed |= default_extra_parameters(arena, method, parent_count);
                }
            }
            true
        });
        changed
    }
}

/// The method a native parent class declares, as the PhpStorm stubs give it,
/// with each parameter's attributes. Rector skips PDO::query(), whose stubs
/// declare two signatures.
fn native_parent_method(
    collector: &Collector,
    parent_fqn: &str,
    method_name: &str,
) -> Option<(Method, std::vec::Vec<&'static [&'static str]>)> {
    if parent_fqn.is_empty() || collector.is_class(parent_fqn) {
        return None;
    }
    let native = nativeclass::lookup_method(parent_fqn, method_name)?;
    if method_name.eq_ignore_ascii_case("query") && nativeclass::is_subclass_of(parent_fqn, "PDO") {
        return None;
    }
    let mut method = Method {
        name: method_name.to_string(),
        visibility: native.visibility.to_string(),
        ..Default::default()
    };
    let mut attributes = std::vec::Vec::new();
    for parameter in native.params {
        method.params.push(Parameter {
            name: parameter.name.to_string(),
            r#type: Type {
                text: parameter.r#type.to_string(),
                source: parameter.r#type.to_string(),
                ..Default::default()
            },
            by_reference: parameter.by_reference,
            variadic: parameter.variadic,
            has_default: !parameter.default.is_empty(),
            default_source: parameter.default.to_string(),
            ..Default::default()
        });
        attributes.push(parameter.attributes);
    }
    Some((method, attributes))
}

/// Appends the parent parameters the override lacks, when every one of them
/// renders the same in this file and none would clash with a name the override
/// already uses. A parameter's attributes go on lines of their own ahead of it.
fn append_parent_parameters<'a>(
    arena: &'a Arena,
    method: &mut StmtClassMethod<'a>,
    parent_parameters: &[Parameter],
    attributes: &[&'static [&'static str]],
) -> bool {
    let own = method.params.as_deref().unwrap_or_default();
    // a trailing comma or a variadic leaves no room to append after
    if method.separator_tkns.as_deref().unwrap_or_default().len() >= own.len() && !own.is_empty() {
        return false;
    }
    let mut own_names = std::vec::Vec::new();
    for parameter in own {
        let Node::Parameter(parameter) = parameter else {
            return false;
        };
        if parameter.variadic_tkn.is_some() {
            return false;
        }
        let Some(name) = parameter_name(parameter) else {
            return false;
        };
        own_names.push(name.strip_prefix('$').unwrap_or(name).to_string());
    }

    let offset = own.len();
    let missing = &parent_parameters[offset..];
    for parent_parameter in missing {
        if own_names.contains(&parent_parameter.name)
            || (!parent_parameter.r#type.text.is_empty() && parent_parameter.r#type.source.is_empty())
            || (parent_parameter.has_default && parent_parameter.default_source.is_empty())
        {
            return false;
        }
        if let Some(body) = method.stmt.as_ref()
            && (uses_variable(body, &format!("${}", parent_parameter.name)) || variablescope::has_hidden_access(body))
        {
            return false;
        }
    }

    let indent = indentation(method);
    let params = method.params.get_or_insert_with(|| Vec::new_in(arena));
    let separators = method.separator_tkns.get_or_insert_with(|| Vec::new_in(arena));
    for (index, parent_parameter) in missing.iter().enumerate() {
        let follows = !params.is_empty();
        if follows {
            separators.push(tokens::char_token(arena, b','));
        }
        let mut parameter = build_parameter(arena, parent_parameter, follows);
        if let Some(parameter_attributes) = attributes.get(offset + index)
            && !parameter_attributes.is_empty()
        {
            prepend_attributes(arena, &mut parameter, parameter_attributes, &indent);
        }
        params.push(parameter);
    }
    true
}

/// Writes the attributes ahead of the parameter, each on a line of its own at
/// the method's indentation, the parameter on the next.
fn prepend_attributes<'a>(arena: &'a Arena, parameter: &mut Node<'a>, attributes: &[&str], indent: &str) {
    if nodewalk::leading_token(parameter).is_none() {
        return;
    }
    let line_break = format!("\n{indent}");
    let mut trivia: std::vec::Vec<Token<'a>> = std::vec::Vec::new();
    for attribute in attributes {
        trivia.push(*tokens::token(arena, TokenId::T_WHITESPACE, &line_break));
        trivia.push(*tokens::token(arena, TokenId::T_COMMENT, attribute));
    }
    trivia.push(*tokens::token(arena, TokenId::T_WHITESPACE, &line_break));
    nodewalk::set_leading_trivia(arena, parameter, Some(arena.alloc_slice_copy(&trivia)));
}

/// The whitespace that opens the method's line.
fn indentation(method: &StmtClassMethod<'_>) -> String {
    let Some(leading) = docblock::method_leading_token(method) else {
        return String::new();
    };
    let mut whitespace = "";
    for trivia in leading.free_floating.unwrap_or_default() {
        if trivia.id == TokenId::T_WHITESPACE {
            whitespace = text(trivia.value);
        }
    }
    match whitespace.rfind('\n') {
        Some(newline) => whitespace[newline + 1..].to_string(),
        None => whitespace.to_string(),
    }
}

/// Renders `Type &...$name = default`, led by a space when it follows another
/// parameter.
fn build_parameter<'a>(arena: &'a Arena, parent_parameter: &Parameter, leading_space: bool) -> Node<'a> {
    let mut space_next = leading_space;
    let mut next_token = |value: &str, space_after: bool| {
        let mut created = tokens::token(arena, TokenId::T_STRING, value);
        if space_next {
            created = tokens::with_trivia(arena, created, tokens::whitespace(arena, " "));
        }
        space_next = space_after;
        created
    };

    let mut parameter = ParameterNode::default();
    if !parent_parameter.r#type.source.is_empty() {
        parameter.r#type = Some(identifier(arena, next_token(&parent_parameter.r#type.source, true)));
    }
    if parent_parameter.by_reference {
        parameter.ampersand_tkn = Some(next_token("&", false));
    }
    if parent_parameter.variadic {
        parameter.variadic_tkn = Some(next_token("...", false));
    }
    let name_token = next_token(&format!("${}", parent_parameter.name), true);
    parameter.var = Some(
        ExprVariable {
            name: Some(identifier(arena, name_token)),
            ..Default::default()
        }
        .node(arena),
    );
    if parent_parameter.has_default {
        parameter.equal_tkn = Some(next_token("=", true));
        parameter.default_value = Some(identifier(arena, next_token(&parent_parameter.default_source, false)));
    }
    parameter.node(arena)
}

fn identifier<'a>(arena: &'a Arena, token: &'a Token<'a>) -> Node<'a> {
    Identifier {
        identifier_tkn: Some(token),
        value: token.value,
        ..Default::default()
    }
    .node(arena)
}

/// Gives every parameter past the parent's count a null default, so the
/// override still accepts the parent's calls.
fn default_extra_parameters<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>, parent_count: usize) -> bool {
    let mut changed = false;
    for parameter in method.params.iter_mut().flatten().skip(parent_count) {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        if parameter.default_value.is_some() || parameter.variadic_tkn.is_some() {
            continue;
        }
        let (equal, null) = jmspropertytype::null_default(arena);
        parameter.equal_tkn = Some(equal);
        parameter.default_value = Some(null);
        changed = true;
    }
    changed
}

fn parameter_name<'a>(parameter: &ParameterNode<'a>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = parameter.var.as_ref() else {
        return None;
    };
    identifier_name(variable.name.as_ref())
}

/// Whether the body names the variable anywhere, arrow functions and closure
/// `use` lists included, or may reach it without naming it. A closure body has
/// its own scope, so only what it captures counts.
fn uses_variable(body: &Node<'_>, name: &str) -> bool {
    let mut used = false;
    nodewalk::inspect(body, &mut |node| {
        if let Node::ExprClosure(closure) = node {
            for capture in closure.uses.iter().flatten() {
                used = used || uses_variable(capture, name);
            }
            return false;
        }
        if let Node::ExprVariable(variable) = node {
            match identifier_name(variable.name.as_ref()) {
                Some(variable_name) if variable_name != name => {}
                _ => used = true,
            }
        }
        !used
    });
    used
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::AddParamFromParentMethod;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::{assert_rule, with_root};

    const PARENT_SOURCE: &str = r#"<?php
namespace App;
class Base
{
    public function execute($foo) {}
    public function typed(?Item $item = null, array $options = ['a' => 1], &...$rest) {}
    public function constant($value = self::NAME) {}
    private function hidden($foo) {}
}
interface Runs
{
    public function execute($foo);
}"#;

    fn child(body: &str) -> String {
        format!("<?php\nnamespace App;\nfinal class Child extends Base\n{{\n    {body}\n}}")
    }

    fn assert(source: &str, expected: &str) {
        let mut collector = Collector::new();
        with_root(PARENT_SOURCE, |_, root| collector.collect(root));
        with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &AddParamFromParentMethod::with_collector(Arc::new(collector)),
            source,
            expected,
        );
    }

    #[test]
    fn appends_a_missing_parent_parameter() {
        assert(
            &child("public function execute()\n    {\n    }"),
            &child("public function execute($foo)\n    {\n    }"),
        );
    }

    #[test]
    fn appends_typed_defaulted_by_reference_and_variadic_parameters() {
        assert(
            &child("public function typed()\n    {\n    }"),
            &child(
                "public function typed(?\\App\\Item $item = null, array $options = ['a' => 1], &...$rest)\n    {\n    }",
            ),
        );
    }

    #[test]
    fn appends_after_an_existing_parameter() {
        assert(
            &child("public function typed($item)\n    {\n    }"),
            &child("public function typed($item, array $options = ['a' => 1], &...$rest)\n    {\n    }"),
        );
    }

    #[test]
    fn gives_an_extra_parameter_a_null_default() {
        assert(
            &child("public function execute($foo, $bar)\n    {\n    }"),
            &child("public function execute($foo, $bar = null)\n    {\n    }"),
        );
    }

    #[test]
    fn leaves_an_override_ending_with_a_variadic_alone() {
        for signature in [
            "execute(...$args)",
            "typed($item, ...$args)",
            "execute($foo, $bar, ...$args)",
        ] {
            let source = child(&format!("public function {signature}\n    {{\n    }}"));
            assert(&source, &source);
        }
    }

    #[test]
    fn leaves_a_body_using_the_missing_name_alone() {
        assert(
            &child("public function execute()\n    {\n        $foo = 1;\n    }"),
            &child("public function execute()\n    {\n        $foo = 1;\n    }"),
        );
    }

    #[test]
    fn appends_a_name_only_a_closure_body_uses() {
        assert(
            &child(
                "public function execute()\n    {\n        $x = function () {\n            echo $foo ?? 'test';\n        };\n    }",
            ),
            &child(
                "public function execute($foo)\n    {\n        $x = function () {\n            echo $foo ?? 'test';\n        };\n    }",
            ),
        );
    }

    #[test]
    fn leaves_a_name_a_closure_captures_alone() {
        assert(
            &child(
                "public function execute()\n    {\n        $x = function () use ($foo) {\n            echo $foo;\n        };\n    }",
            ),
            &child(
                "public function execute()\n    {\n        $x = function () use ($foo) {\n            echo $foo;\n        };\n    }",
            ),
        );
    }

    #[test]
    fn leaves_a_name_an_arrow_function_uses_alone() {
        assert(
            &child("public function execute()\n    {\n        $x = fn () => $foo;\n    }"),
            &child("public function execute()\n    {\n        $x = fn () => $foo;\n    }"),
        );
    }

    #[test]
    fn leaves_a_default_naming_a_class_constant_alone() {
        assert(
            &child("public function constant()\n    {\n    }"),
            &child("public function constant()\n    {\n    }"),
        );
    }

    #[test]
    fn leaves_an_override_of_a_private_method_alone() {
        assert(
            &child("public function hidden()\n    {\n    }"),
            &child("public function hidden()\n    {\n    }"),
        );
    }

    #[test]
    fn leaves_a_renamed_parameter_that_clashes_alone() {
        assert(
            &child("public function typed($options)\n    {\n    }"),
            &child("public function typed($options)\n    {\n    }"),
        );
    }

    #[test]
    fn leaves_a_constructor_alone() {
        assert(
            &child("public function __construct($one, $two)\n    {\n    }"),
            &child("public function __construct($one, $two)\n    {\n    }"),
        );
    }

    #[test]
    fn unknown_parent() {
        let source =
            "<?php\nclass Child extends \\Vendor\\Base\n{\n    public function execute($foo, $bar)\n    {\n    }\n}";
        assert(source, source);
    }

    #[test]
    fn interface() {
        assert(
            "<?php\nnamespace App;\nclass Runner implements Runs\n{\n    public function execute()\n    {\n    }\n}",
            "<?php\nnamespace App;\nclass Runner implements Runs\n{\n    public function execute($foo)\n    {\n    }\n}",
        );
        let unknown = "<?php\nnamespace App;\nclass Runner implements Runs, \\Vendor\\Contract\n{\n    public function execute()\n    {\n    }\n}";
        assert(unknown, unknown);
    }

    #[test]
    fn native_parent() {
        assert(
            "<?php\nfinal class Connection extends \\mysqli\n{\n    public function query($query) {}\n}",
            "<?php\nfinal class Connection extends \\mysqli\n{\n    public function query($query,\n    #[\\JetBrains\\PhpStorm\\Internal\\PhpStormStubsElementAvailable(from: '7.1')]\n    int $result_mode = \\MYSQLI_STORE_RESULT) {}\n}",
        );
        let pdo_query = "<?php\nfinal class Connection extends \\PDO\n{\n    public function query($query) {}\n}";
        assert(pdo_query, pdo_query);
    }
}
