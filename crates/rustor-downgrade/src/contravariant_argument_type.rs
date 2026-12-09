//! Drops a parameter type that differs from the one an ancestor declares for
//! the same parameter, documenting it in a `@param` tag instead: widening a
//! parameter to another type needs PHP 7.4, while dropping the type is allowed
//! on older versions. Constructors, union types and variadic parameters are
//! left alone, as Rector does.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Node, Parameter, StmtClassMethod};
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::classsignature::{AncestorMethod, Collector};
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::downgrade::{is_native_type_keyword, mixed_array_doc_type, node_id};
use rustor_base::rule::internal::nodeutil::{identifier_name, name_text, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::tokens::with_trivia;

/// Replaces contravariant parameter types with `@param` tags.
pub struct ContravariantArgumentType {
    collector: Arc<Collector>,
}

impl ContravariantArgumentType {
    pub fn with_collector(collector: Arc<Collector>) -> Self {
        ContravariantArgumentType { collector }
    }
}

/// What to change on one method: the parameters losing their type and the
/// tags documenting them.
struct Change {
    parameters: HashSet<usize>,
    tags: Vec<String>,
}

impl Rule for ContravariantArgumentType {
    fn name(&self) -> &'static str {
        "downgrade-contravariant-argument-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changes = HashMap::new();
        inspect(root, &mut |node| {
            let (attributes, statements) = match node {
                Node::StmtClass(class) => (&class.attributes, &class.stmts),
                Node::StmtInterface(interface) => (&interface.attributes, &interface.stmts),
                _ => return true,
            };
            let Some(class_name) = attributes_resolved_name(attributes) else {
                return true;
            };
            for statement in statements.iter().flatten() {
                if let Node::StmtClassMethod(method) = statement
                    && let Some(change) = self.change(method, class_name)
                {
                    changes.insert(node_id(statement), change);
                }
            }
            true
        });
        if changes.is_empty() {
            return false;
        }

        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let Some(change) = changes.get(&node_id(node)) else {
                return true;
            };
            let Node::StmtClassMethod(method) = node else {
                return true;
            };
            if !change.tags.is_empty() && !docblock::add_tags(arena, docblock::leading_token_mut(method), &change.tags)
            {
                return true;
            }
            for parameter in method.params.iter_mut().flatten() {
                if change.parameters.contains(&node_id(parameter))
                    && let Node::Parameter(parameter) = parameter
                {
                    remove_type(context, parameter);
                }
            }
            true
        });
        true
    }
}

impl ContravariantArgumentType {
    fn change(&self, method: &StmtClassMethod<'_>, class_name: &str) -> Option<Change> {
        let method_name = identifier_name(method.name.as_ref())?;
        let parameters = method.params.as_deref().unwrap_or_default();
        if method_name.eq_ignore_ascii_case("__construct") || parameters.is_empty() {
            return None;
        }
        let (ancestors, _) = self.collector.ancestor_methods(class_name, method_name);
        if ancestors.is_empty() {
            return None;
        }

        let mut changed = HashSet::new();
        let mut tags = Vec::new();
        let mut documented: Option<HashSet<String>> = None;
        for node in parameters {
            let Node::Parameter(parameter) = node else {
                continue;
            };
            let Some(parameter_type) = parameter.r#type.as_ref() else {
                continue;
            };
            if parameter.variadic_tkn.is_some() {
                continue;
            }
            let Some(parameter_name) = variable_name(parameter.var.as_ref()) else {
                continue;
            };
            let Some(type_name) = named_type(parameter_type) else {
                continue;
            };
            if !differs_from_ancestor(&ancestors, parameter_name, &type_name) {
                continue;
            }
            let documented = documented.get_or_insert_with(|| documented_params(method));
            if !documented.contains(parameter_name) {
                let type_doc = mixed_array_doc_type(parameter_type, class_name)?;
                tags.push(format!("@param {type_doc} ${parameter_name}"));
            }
            changed.insert(node_id(node));
        }
        if changed.is_empty() {
            return None;
        }
        Some(Change {
            parameters: changed,
            tags,
        })
    }
}

/// Drops the parameter's type, handing its leading trivia to the token that
/// now opens the parameter.
fn remove_type<'a>(context: &FileContext<'a>, parameter: &mut Parameter<'a>) {
    let Some(parameter_type) = parameter.r#type.take() else {
        return;
    };
    let Some(type_leading) = leading_token(&parameter_type) else {
        return;
    };
    if parameter.attr_groups.as_ref().is_some_and(|groups| !groups.is_empty())
        || parameter
            .modifiers
            .as_ref()
            .is_some_and(|modifiers| !modifiers.is_empty())
    {
        return;
    }
    let trivia = type_leading.free_floating;
    if let Some(ampersand) = parameter.ampersand_tkn {
        parameter.ampersand_tkn = Some(with_trivia(context.arena, ampersand, trivia));
    } else if let Some(variadic) = parameter.variadic_tkn {
        parameter.variadic_tkn = Some(with_trivia(context.arena, variadic, trivia));
    } else if let Some(var) = parameter.var.as_mut() {
        set_leading_trivia(context.arena, var, trivia);
    }
}

/// Whether an ancestor declares the parameter of that name with another
/// named type.
fn differs_from_ancestor(ancestors: &[AncestorMethod<'_>], parameter_name: &str, type_name: &str) -> bool {
    ancestors.iter().any(|ancestor| {
        ancestor.method.params.iter().any(|ancestor_parameter| {
            if ancestor_parameter.name != parameter_name {
                return false;
            }
            let source = &ancestor_parameter.r#type.source;
            let ancestor_type = source.strip_prefix('?').unwrap_or(source);
            if ancestor_type.is_empty() || ancestor_type.contains(['|', '&', '(']) {
                return false;
            }
            !ancestor_type
                .strip_prefix('\\')
                .unwrap_or(ancestor_type)
                .eq_ignore_ascii_case(type_name)
        })
    })
}

/// The name of a single, possibly nullable, type: a class fully qualified
/// without its leading `\`, or a keyword.
fn named_type(type_node: &Node<'_>) -> Option<String> {
    let type_node = match type_node {
        Node::Nullable(nullable) => nullable.expr.as_ref()?,
        _ => type_node,
    };
    match type_node {
        Node::Identifier(identifier) => Some(text(identifier.value).to_string()),
        Node::Name(name)
            if name.parts.as_ref().is_some_and(|parts| parts.len() == 1)
                && is_native_type_keyword(&name_text(type_node)) =>
        {
            Some(name_text(type_node))
        }
        Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_) => {
            let resolved = resolved_name(type_node)?;
            Some(resolved.strip_prefix('\\').unwrap_or(resolved).to_string())
        }
        _ => None,
    }
}

/// The parameter names the method's docblock already carries a `@param` tag
/// for.
fn documented_params(method: &StmtClassMethod<'_>) -> HashSet<String> {
    let Some((_, comment)) = docblock::doc_comment(docblock::leading_token(method)) else {
        return HashSet::new();
    };
    docblock::parse(comment)
        .params
        .into_iter()
        .map(|param| param.name.strip_prefix('$').unwrap_or(&param.name).to_string())
        .collect()
}

fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = node else {
        return None;
    };
    let name = identifier_name(variable.name.as_ref())?;
    Some(name.strip_prefix('$').unwrap_or(name))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::version::Version;

    use super::ContravariantArgumentType;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::{assert_rule_as, with_root};

    fn check(source: &str, expected: &str) {
        let mut collector = Collector::new();
        with_root(source, |_, root| collector.collect(root));
        assert_rule_as(
            &ContravariantArgumentType::with_collector(Arc::new(collector)),
            Version::new(8, 4),
            source,
            expected,
        );
    }

    #[test]
    fn drops_a_wider_parameter_type() {
        check(
            "<?php\nnamespace App;\nclass ParentType {}\nclass ChildType extends ParentType {}\nclass A\n{\n    public function run(ChildType $type) {}\n}\nclass B extends A\n{\n    public function run(ParentType $type) {}\n}",
            "<?php\nnamespace App;\nclass ParentType {}\nclass ChildType extends ParentType {}\nclass A\n{\n    public function run(ChildType $type) {}\n}\nclass B extends A\n{\n    /**\n     * @param \\App\\ParentType $type\n     */\n    public function run($type) {}\n}",
        );
    }

    #[test]
    fn reaches_an_ancestor_past_a_gap() {
        check(
            "<?php\nnamespace App;\nclass A\n{\n    public function run(Item $type) {}\n}\nclass B extends A {}\nclass C extends B\n{\n    public function run(?object $type) {}\n}",
            "<?php\nnamespace App;\nclass A\n{\n    public function run(Item $type) {}\n}\nclass B extends A {}\nclass C extends B\n{\n    /**\n     * @param object|null $type\n     */\n    public function run($type) {}\n}",
        );
    }

    #[test]
    fn reads_an_extended_interface() {
        check(
            "<?php\nnamespace App;\ninterface A\n{\n    public function run(Item $type);\n}\ninterface B extends A\n{\n    public function run(object $type);\n}",
            "<?php\nnamespace App;\ninterface A\n{\n    public function run(Item $type);\n}\ninterface B extends A\n{\n    /**\n     * @param object $type\n     */\n    public function run($type);\n}",
        );
    }

    #[test]
    fn leaves_the_same_type_untouched() {
        check(
            "<?php\nnamespace App;\nclass A\n{\n    public function run(Item $type) {}\n}\nclass B extends A\n{\n    public function run(Item $type) {}\n}",
            "<?php\nnamespace App;\nclass A\n{\n    public function run(Item $type) {}\n}\nclass B extends A\n{\n    public function run(Item $type) {}\n}",
        );
    }

    #[test]
    fn leaves_a_constructor_untouched() {
        check(
            "<?php\nnamespace App;\nclass A\n{\n    public function __construct(Item $type) {}\n}\nclass B extends A\n{\n    public function __construct(object $type) {}\n}",
            "<?php\nnamespace App;\nclass A\n{\n    public function __construct(Item $type) {}\n}\nclass B extends A\n{\n    public function __construct(object $type) {}\n}",
        );
    }

    #[test]
    fn leaves_a_method_of_an_unknown_parent_untouched() {
        check(
            "<?php\nnamespace App;\nclass B extends \\Vendor\\Base\n{\n    public function run(object $type) {}\n}",
            "<?php\nnamespace App;\nclass B extends \\Vendor\\Base\n{\n    public function run(object $type) {}\n}",
        );
    }
}
