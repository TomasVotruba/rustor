//! Honours Rector's `typeGuardedClasses()`: the type rules Rector guards leave the listed classes, traits and
//! interfaces and their non-final descendants untouched, as a new type there breaks their child classes.

use std::sync::Arc;

use php_parser::ast::{Arena, Node, StmtNop};
use php_parser::visitor::nsresolver::attributes_resolved_name;

use crate::classresolver::Registry;
use crate::rector::{FileContext, Rule};
use crate::rectorskip;
use crate::registry::ProjectData;
use rustor_base::rule::internal::classscope::has_final_modifier;

/// The Rector rules that skip a type guarded class, through `ParentClassMethodTypeOverrideGuard::isTypeGuardedClass()`.
const GUARDED_RECTOR_RULES: &[&str] = &[
    "AddMethodCallBasedStrictParamTypeRector",
    "AddParamTypeDeclarationRector",
    "AddReturnTypeDeclarationFromYieldsRector",
    "AddReturnTypeDeclarationRector",
    "AddReturnTypeFromTryCatchTypeRector",
    "BoolReturnTypeFromBooleanConstAndStrictReturnsRector",
    "BoolReturnTypeFromBooleanConstReturnsRector",
    "BoolReturnTypeFromBooleanStrictReturnsRector",
    "NumericReturnTypeFromStrictReturnsRector",
    "NumericReturnTypeFromStrictScalarReturnsRector",
    "ReturnNeverTypeRector",
    "ReturnNullableTypeRector",
    "ReturnTypeFromGetRepositoryDocblockRector",
    "ReturnTypeFromMockObjectRector",
    "ReturnTypeFromReturnCastRector",
    "ReturnTypeFromReturnDirectArrayRector",
    "ReturnTypeFromReturnNewRector",
    "ReturnTypeFromStrictConstantReturnRector",
    "ReturnTypeFromStrictFluentReturnRector",
    "ReturnTypeFromStrictNativeCallRector",
    "ReturnTypeFromStrictNewArrayRector",
    "ReturnTypeFromStrictParamRector",
    "ReturnTypeFromStrictTernaryRector",
    "ReturnTypeFromStrictTypedCallRector",
    "ReturnTypeFromStrictTypedPropertyRector",
    "ReturnTypeFromSymfonySerializerRector",
    "ReturnUnionTypeRector",
    "StrictArrayParamDimFetchRector",
    "StringReturnTypeFromStrictScalarReturnsRector",
    "StringReturnTypeFromStrictStringReturnsRector",
];

/// Wraps the rules Rector guards, when rector.php lists type guarded classes.
pub fn guard(rules: Vec<Box<dyn Rule>>, classes: &[String], data: &ProjectData) -> Vec<Box<dyn Rule>> {
    if classes.is_empty() {
        return rules;
    }
    let known_rules: Vec<&'static str> = rules.iter().map(|rule| rule.name()).collect();
    let ported = rectorskip::ported_ids();
    let guarded_rules: Vec<&'static str> = GUARDED_RECTOR_RULES
        .iter()
        .flat_map(|class_name| rectorskip::rule_names(class_name, &known_rules, &ported))
        .collect();
    if !known_rules.iter().any(|rule| guarded_rules.contains(rule)) {
        return rules;
    }
    let classes: Arc<Vec<String>> = Arc::new(
        classes
            .iter()
            .map(|class_name| class_name.trim_start_matches('\\').to_string())
            .collect(),
    );
    let registry = data.registry();
    rules
        .into_iter()
        .map(|rule| {
            if guarded_rules.contains(&rule.name()) {
                Box::new(TypeGuarded {
                    rule,
                    classes: Arc::clone(&classes),
                    registry: Arc::clone(&registry),
                }) as Box<dyn Rule>
            } else {
                rule
            }
        })
        .collect()
}

/// A rule that does not see the type guarded class-likes of the file.
pub struct TypeGuarded {
    rule: Box<dyn Rule>,
    classes: Arc<Vec<String>>,
    registry: Arc<Registry>,
}

impl TypeGuarded {
    /// Whether the class-like is not final and is or descends from a guarded one, as Rector's `isTypeGuardedClass()`.
    fn is_guarded(&self, node: &Node<'_>) -> bool {
        let attributes = match node {
            Node::StmtClass(class) if class.name.is_some() && !has_final_modifier(class) => &class.attributes,
            Node::StmtInterface(interface) => &interface.attributes,
            Node::StmtTrait(trait_node) => &trait_node.attributes,
            _ => return false,
        };
        attributes_resolved_name(attributes).is_some_and(|class_fqn| {
            self.classes
                .iter()
                .any(|guarded| self.registry.is_subtype_of(class_fqn, guarded))
        })
    }

    /// Swaps each guarded class-like of the statements for an empty statement, returned with its address.
    fn hide<'a>(&self, arena: &'a Arena, statements: &mut [Node<'a>], hidden: &mut Vec<(usize, Node<'a>)>) {
        for statement in statements {
            if let Node::StmtNamespace(namespace) = statement {
                self.hide(arena, namespace.stmts.as_deref_mut().unwrap_or_default(), hidden);
            } else if self.is_guarded(statement) {
                let placeholder = arena.alloc(StmtNop::default());
                let address = std::ptr::from_ref::<StmtNop<'_>>(placeholder) as usize;
                hidden.push((address, std::mem::replace(statement, Node::StmtNop(placeholder))));
            }
        }
    }
}

/// Puts the hidden class-likes back in place of their empty statements.
fn restore<'a>(statements: &mut [Node<'a>], hidden: &mut Vec<(usize, Node<'a>)>) {
    for statement in statements {
        match statement {
            Node::StmtNamespace(namespace) => restore(namespace.stmts.as_deref_mut().unwrap_or_default(), hidden),
            Node::StmtNop(nop) => {
                let address = std::ptr::from_ref::<StmtNop<'_>>(nop) as usize;
                if let Some(index) = hidden.iter().position(|(known, _)| *known == address) {
                    *statement = hidden.swap_remove(index).1;
                }
            }
            _ => {}
        }
    }
}

impl Rule for TypeGuarded {
    fn name(&self) -> &'static str {
        self.rule.name()
    }

    fn needles(&self) -> &'static [&'static str] {
        self.rule.needles()
    }

    fn only_rector_rules(&mut self, rector_rules: &[String]) {
        self.rule.only_rector_rules(rector_rules);
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let Node::Root(file) = root else {
            return self.rule.apply(root, context);
        };
        let mut hidden = Vec::new();
        self.hide(
            context.arena,
            file.stmts.as_deref_mut().unwrap_or_default(),
            &mut hidden,
        );
        if hidden.is_empty() {
            return self.rule.apply(root, context);
        }
        self.rule.apply(root, context);
        if let Node::Root(file) = root {
            restore(file.stmts.as_deref_mut().unwrap_or_default(), &mut hidden);
        }
        // the tree changed while hidden, so the types read meanwhile are forgotten
        true
    }
}

#[cfg(test)]
mod tests {
    use rustor_type_declaration::add_private_method_dim_fetch_array_param_type::AddPrivateMethodDimFetchArrayParamType;

    use super::*;
    use crate::testing::{self, assert_rule};

    const SOURCE: &str = r"<?php
namespace App;

class Repository
{
    public function find($item) { return $item['id']; }
}

class ChildRepository extends Repository
{
    public function first($item) { return $item['id']; }
}

final class FinalRepository extends Repository
{
    public function last($item) { return $item['id']; }
}

trait Finder
{
    public function name($item) { return $item['name']; }
}

class Other
{
    public function run($item) { return $item['id']; }
}
";

    fn guarded(classes: &[&str]) -> TypeGuarded {
        let registry = Arc::new(testing::registry(&[SOURCE]));
        TypeGuarded {
            rule: Box::new(AddPrivateMethodDimFetchArrayParamType::with_registry(
                None,
                Arc::clone(&registry),
            )),
            classes: Arc::new(classes.iter().map(ToString::to_string).collect()),
            registry,
        }
    }

    #[test]
    fn keeps_the_guarded_classes_and_their_non_final_descendants() {
        let expected = SOURCE
            .replace("last($item)", "last(array $item)")
            .replace("run($item)", "run(array $item)");
        assert_rule(&guarded(&[r"App\Repository", r"App\Finder"]), SOURCE, &expected);
    }

    #[test]
    fn types_a_final_child_of_a_guarded_class() {
        let source = "<?php\nnamespace App;\n\nfinal class Last extends Repository\n{\n    public function last($item) { return $item['id']; }\n}\n";
        assert_rule(
            &guarded(&[r"App\Repository"]),
            source,
            &source.replace("($item)", "(array $item)"),
        );
    }

    #[test]
    fn types_every_class_without_a_guarded_one_in_the_file() {
        assert_rule(
            &guarded(&[r"App\Missing"]),
            SOURCE,
            &SOURCE.replace("($item)", "(array $item)"),
        );
    }
}
