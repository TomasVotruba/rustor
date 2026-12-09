//! Gives a default to every required parameter that follows an optional
//! one, so the optional parameters before it stay optional (PHP 8.0
//! deprecates an optional parameter before a required one). Only signatures
//! nothing can override are changed: private methods, methods of a final
//! class or of a class the project proves nothing extends, constructors,
//! functions, closures and arrow functions. An intersection type becomes
//! `(A&B)|null` on PHP 8.2+.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{
    Arena, ExprArray, ExprConstFetch, Identifier, IntoNode, Name, Node, Nullable, Parameter, ScalarDnumber,
    ScalarLnumber, ScalarString, StmtClass, StmtClassMethod, Union, Vec,
};
use php_parser::token::TokenId;
use php_parser::version::Version;
use php_parser::visitor::nsresolver::attributes_resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name, name_part, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::tokens;

/// Adds defaults to required parameters after optional ones.
#[derive(Default)]
pub struct OptionalParametersAfterRequired {
    pub php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl OptionalParametersAfterRequired {
    pub fn new(php_version: Option<Version>) -> Self {
        OptionalParametersAfterRequired {
            php_version,
            class_registry: None,
        }
    }

    /// Also changes the methods of a non-final class the registry proves
    /// nothing extends.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        OptionalParametersAfterRequired {
            php_version,
            class_registry: Some(class_registry),
        }
    }

    /// Whether the registry knows a named class once and no scanned class
    /// extends it.
    fn proved_not_extended(&self, class: &StmtClass<'_>) -> bool {
        let Some(class_registry) = &self.class_registry else {
            return false;
        };
        if class.name.is_none() {
            return false;
        }
        attributes_resolved_name(&class.attributes)
            .is_some_and(|class_name| class_registry.is_unique(class_name) && !class_registry.is_extended(class_name))
    }
}

impl Rule for OptionalParametersAfterRequired {
    fn name(&self) -> &'static str {
        "optional-parameters-after-required"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 1)))
        {
            return false;
        }
        let allow_dnf = self
            .php_version
            .is_none_or(|version| !version.less(&Version::new(8, 2)));

        // each method of a class, mapped to whether nothing can extend the class
        let mut final_by_class_method: HashMap<usize, bool> = HashMap::new();
        inspect(root, &mut |node| {
            if let Node::StmtClass(class) = node {
                let is_final = self.proved_not_extended(class)
                    || class.modifiers.iter().flatten().any(|modifier| {
                        matches!(modifier, Node::Identifier(identifier)
                            if text(identifier.value).eq_ignore_ascii_case("final"))
                    });
                for statement in class.stmts.iter().flatten() {
                    if matches!(statement, Node::StmtClassMethod(_)) {
                        final_by_class_method.insert(address(statement), is_final);
                    }
                }
            }
            true
        });

        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let class_final = final_by_class_method.get(&address(node)).copied();
            let params = match node {
                Node::StmtClassMethod(method) if is_override_safe(method, class_final) => &mut method.params,
                Node::StmtFunction(function) => &mut function.params,
                Node::ExprClosure(closure) => &mut closure.params,
                Node::ExprArrowFunction(arrow) => &mut arrow.params,
                _ => return true,
            };
            if let Some(params) = params.as_deref_mut() {
                changed |= add_defaults(arena, params, allow_dnf);
            }
            true
        });
        changed
    }
}

/// Whether no subclass can override the method with a signature that must
/// stay compatible: a private method, a method of a final class, or a class
/// constructor. An abstract method is never changed.
fn is_override_safe(method: &StmtClassMethod<'_>, class_final: Option<bool>) -> bool {
    if has_modifier(method, "private") {
        return true;
    }
    let Some(is_final) = class_final else {
        return false;
    };
    if has_modifier(method, "abstract") {
        return false;
    }
    is_final || identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("__construct"))
}

/// A default, and maybe a widened type, planned for one parameter.
#[derive(Default)]
struct Change {
    default_value: &'static str,
    make_nullable: bool,
    append_null: bool,
    wrap_intersection: bool,
}

/// Plans a default for every required parameter after the first optional
/// one, and applies them only when each can get one. Returns whether any was applied.
fn add_defaults<'a>(arena: &'a Arena, params: &mut [Node<'a>], allow_dnf: bool) -> bool {
    let mut changes = std::vec::Vec::new();
    let mut seen_optional = false;
    for (index, param) in params.iter().enumerate() {
        let Node::Parameter(parameter) = param else {
            return false;
        };
        if parameter.default_value.is_some() {
            seen_optional = true;
            continue;
        }
        if parameter.variadic_tkn.is_some() || !seen_optional {
            continue;
        }
        // a default on a promoted parameter would widen the property type
        if parameter
            .modifiers
            .as_ref()
            .is_some_and(|modifiers| !modifiers.is_empty())
        {
            return false;
        }
        let Some(planned) = plan_default(parameter, allow_dnf) else {
            return false;
        };
        changes.push((index, planned));
    }
    let changed = !changes.is_empty();
    for (index, planned) in changes {
        if let Node::Parameter(parameter) = &mut params[index] {
            apply_change(arena, parameter, &planned);
        }
    }
    changed
}

/// The default a required parameter of a scalar or array type gets.
fn literal_default(type_name: &str) -> Option<&'static str> {
    Some(match type_name {
        "string" => "''",
        "int" => "0",
        "float" => "0.0",
        "bool" => "false",
        "array" => "[]",
        "true" => "true",
        "false" => "false",
        _ => return None,
    })
}

fn plan_default(parameter: &Parameter<'_>, allow_dnf: bool) -> Option<Change> {
    let mut planned = Change {
        default_value: "null",
        ..Default::default()
    };
    match &parameter.r#type {
        None | Some(Node::Nullable(_)) => {}
        Some(Node::Union(union)) => {
            let names: std::vec::Vec<String> = union.types.iter().flatten().filter_map(type_name).collect();
            if names.iter().any(|name| name == "null") {
                return Some(planned);
            }
            if let Some(literal) = names.iter().find_map(|name| literal_default(name)) {
                planned.default_value = literal;
                return Some(planned);
            }
            planned.append_null = true;
        }
        // `(A&B)|null` needs PHP 8.2 DNF types
        Some(Node::Intersection(_)) => {
            if !allow_dnf {
                return None;
            }
            planned.wrap_intersection = true;
        }
        Some(type_node) => {
            let name = type_name(type_node);
            if let Some(literal) = name.as_deref().and_then(literal_default) {
                planned.default_value = literal;
            } else if !matches!(name.as_deref(), Some("null" | "mixed")) {
                planned.make_nullable = true;
            }
        }
    }
    Some(planned)
}

/// The lowercased name of a single-word type.
fn type_name(type_node: &Node<'_>) -> Option<String> {
    match type_node {
        Node::Identifier(identifier) => Some(text(identifier.value).to_lowercase()),
        Node::Name(name) => match name.parts.as_deref() {
            Some([Node::NamePart(part)]) => Some(text(part.value).to_lowercase()),
            _ => None,
        },
        _ => None,
    }
}

fn apply_change<'a>(arena: &'a Arena, parameter: &mut Parameter<'a>, planned: &Change) {
    if planned.make_nullable
        && let Some(mut inner) = parameter.r#type.take()
    {
        let trivia = leading_token(&inner).and_then(|leading| leading.free_floating);
        set_leading_trivia(arena, &mut inner, None);
        parameter.r#type = Some(
            Nullable {
                question_tkn: Some(tokens::with_trivia(arena, tokens::char_token(arena, b'?'), trivia)),
                expr: Some(inner),
                ..Default::default()
            }
            .node(arena),
        );
    }
    if planned.wrap_intersection
        && let Some(mut intersection) = parameter.r#type.take()
    {
        let trivia = leading_token(&intersection).and_then(|leading| leading.free_floating);
        set_leading_trivia(arena, &mut intersection, None);
        if let Node::Intersection(typed) = &mut intersection {
            typed.open_parenthesis_tkn = Some(tokens::with_trivia(arena, tokens::char_token(arena, b'('), trivia));
            typed.close_parenthesis_tkn = Some(tokens::char_token(arena, b')'));
        }
        let mut types = Vec::new_in(arena);
        types.push(intersection);
        types.push(null_identifier(arena));
        let mut separators = Vec::new_in(arena);
        separators.push(tokens::char_token(arena, b'|'));
        parameter.r#type = Some(
            Union {
                types: Some(types),
                separator_tkns: Some(separators),
                ..Default::default()
            }
            .node(arena),
        );
    }
    if planned.append_null
        && let Some(Node::Union(union)) = parameter.r#type.as_mut()
    {
        union
            .types
            .get_or_insert_with(|| Vec::new_in(arena))
            .push(null_identifier(arena));
        union
            .separator_tkns
            .get_or_insert_with(|| Vec::new_in(arena))
            .push(tokens::char_token(arena, b'|'));
    }
    parameter.equal_tkn = Some(tokens::with_trivia(
        arena,
        tokens::char_token(arena, b'='),
        tokens::whitespace(arena, " "),
    ));
    parameter.default_value = Some(literal(arena, planned.default_value));
}

fn null_identifier<'a>(arena: &'a Arena) -> Node<'a> {
    let token = tokens::token(arena, TokenId::T_STRING, "null");
    Identifier {
        identifier_tkn: Some(token),
        value: token.value,
        ..Default::default()
    }
    .node(arena)
}

/// Builds the default expression, led by a single space.
fn literal<'a>(arena: &'a Arena, value: &str) -> Node<'a> {
    let space = tokens::whitespace(arena, " ");
    let spaced = |id: TokenId, text: &str| tokens::with_trivia(arena, tokens::token(arena, id, text), space);
    match value {
        "''" => {
            let token = spaced(TokenId::T_CONSTANT_ENCAPSED_STRING, value);
            ScalarString {
                string_tkn: Some(token),
                value: token.value,
                ..Default::default()
            }
            .node(arena)
        }
        "0" => {
            let token = spaced(TokenId::T_LNUMBER, value);
            ScalarLnumber {
                number_tkn: Some(token),
                value: token.value,
                ..Default::default()
            }
            .node(arena)
        }
        "0.0" => {
            let token = spaced(TokenId::T_DNUMBER, value);
            ScalarDnumber {
                number_tkn: Some(token),
                value: token.value,
                ..Default::default()
            }
            .node(arena)
        }
        "[]" => ExprArray {
            open_bracket_tkn: Some(tokens::with_trivia(arena, tokens::char_token(arena, b'['), space)),
            close_bracket_tkn: Some(tokens::char_token(arena, b']')),
            ..Default::default()
        }
        .node(arena),
        _ => {
            let mut parts = Vec::new_in(arena);
            parts.push(name_part(arena, value, space));
            ExprConstFetch {
                r#const: Some(
                    Name {
                        parts: Some(parts),
                        ..Default::default()
                    }
                    .node(arena),
                ),
                ..Default::default()
            }
            .node(arena)
        }
    }
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        assert_rule(
            &OptionalParametersAfterRequired::new(Some(Version::new(8, 2))),
            source,
            expected,
        );
    }

    fn unchanged(source: &str) {
        check(source, source);
    }

    fn check_with_registry(source: &str, expected: &str) {
        let mut registry = Registry::new();
        with_root(source, |_, root| registry.collect(root));
        let rule = OptionalParametersAfterRequired::with_registry(Some(Version::new(8, 2)), Arc::new(registry));
        assert_rule(&rule, source, expected);
    }

    #[test]
    fn adds_null_to_untyped_required_parameters_after_an_optional_one() {
        check(
            "<?php\nclass Item\n{\n    private function run($optional = 1, $required, $other = false, $last)\n    {\n    }\n}",
            "<?php\nclass Item\n{\n    private function run($optional = 1, $required = null, $other = false, $last = null)\n    {\n    }\n}",
        );
    }

    #[test]
    fn a_newly_optional_parameter_makes_the_next_one_follow_an_optional_one() {
        check(
            "<?php\nclass Item\n{\n    private function run($optional = 1, $first, $second)\n    {\n    }\n}",
            "<?php\nclass Item\n{\n    private function run($optional = 1, $first = null, $second = null)\n    {\n    }\n}",
        );
    }

    #[test]
    fn adds_a_literal_matching_the_scalar_type() {
        check(
            "<?php\nclass Item\n{\n    private function run($optional = 1, int $a, string $b, float $c, bool $d, array $e)\n    {\n    }\n}",
            "<?php\nclass Item\n{\n    private function run($optional = 1, int $a = 0, string $b = '', float $c = 0.0, bool $d = false, array $e = [])\n    {\n    }\n}",
        );
    }

    #[test]
    fn makes_a_class_type_nullable() {
        check(
            "<?php\nclass Item\n{\n    private function run($optional = 1, Item $item)\n    {\n    }\n}",
            "<?php\nclass Item\n{\n    private function run($optional = 1, ?Item $item = null)\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_the_type_of_nullable_mixed_and_null_holding_union_parameters() {
        check(
            "<?php\nclass Item\n{\n    private function run($optional = 1, ?Item $a, mixed $b, null|int $c)\n    {\n    }\n}",
            "<?php\nclass Item\n{\n    private function run($optional = 1, ?Item $a = null, mixed $b = null, null|int $c = null)\n    {\n    }\n}",
        );
    }

    #[test]
    fn uses_the_first_scalar_of_a_union_or_adds_null_to_a_class_union() {
        check(
            "<?php\nclass Item\n{\n    private function run($optional = 1, string|int $a, Item|Other $b)\n    {\n    }\n}",
            "<?php\nclass Item\n{\n    private function run($optional = 1, string|int $a = '', Item|Other|null $b = null)\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_public_method_callers_outside_may_reach() {
        unchanged("<?php\nclass Item\n{\n    public function run($optional = 1, $required)\n    {\n    }\n}");
    }

    #[test]
    fn changes_a_public_method_of_a_final_class() {
        check(
            "<?php\nfinal class Item\n{\n    public function run($optional = 1, $required)\n    {\n    }\n}",
            "<?php\nfinal class Item\n{\n    public function run($optional = 1, $required = null)\n    {\n    }\n}",
        );
    }

    #[test]
    fn changes_the_public_constructor_of_a_non_final_class() {
        check(
            "<?php\nclass Item\n{\n    public function __construct($optional = 1, $required)\n    {\n    }\n}",
            "<?php\nclass Item\n{\n    public function __construct($optional = 1, $required = null)\n    {\n    }\n}",
        );
    }

    #[test]
    fn changes_functions_closures_and_arrow_functions() {
        check(
            "<?php\nfunction run($optional = 1, $required)\n{\n}\n$closure = function ($optional = 1, $required) {};\n$arrow = fn ($optional = 1, $required) => 1;",
            "<?php\nfunction run($optional = 1, $required = null)\n{\n}\n$closure = function ($optional = 1, $required = null) {};\n$arrow = fn ($optional = 1, $required = null) => 1;",
        );
    }

    #[test]
    fn keeps_a_protected_method_of_a_non_final_class_a_subclass_may_override() {
        unchanged("<?php\nclass Item\n{\n    protected function run($optional = 1, $required)\n    {\n    }\n}");
    }

    #[test]
    fn keeps_interface_trait_and_abstract_methods_constructors_included() {
        unchanged(
            "<?php\ninterface Contract\n{\n    public function __construct($optional = 1, $required);\n}\ntrait Helper\n{\n    public function run($optional = 1, $required)\n    {\n    }\n}\nabstract class Base\n{\n    abstract public function __construct($optional = 1, $required);\n}",
        );
    }

    #[test]
    fn widens_an_intersection_type_to_a_dnf_type_with_null() {
        check(
            "<?php\nclass Item\n{\n    private function run($optional = 1, A&B $required)\n    {\n    }\n}",
            "<?php\nclass Item\n{\n    private function run($optional = 1, (A&B)|null $required = null)\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_promoted_parameter() {
        unchanged(
            "<?php\nclass Item\n{\n    private function __construct($optional = 1, private Item $item)\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_variadic_parameter_and_a_correct_order() {
        unchanged(
            "<?php\nclass Item\n{\n    private function run($required, $optional = 1, ...$rest)\n    {\n    }\n}",
        );
    }

    #[test]
    fn changes_a_public_method_of_a_class_nothing_extends() {
        check_with_registry(
            "<?php\nclass Item\n{\n    public function run($optional = 1, $required)\n    {\n    }\n}",
            "<?php\nclass Item\n{\n    public function run($optional = 1, $required = null)\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_public_method_of_a_class_another_one_extends() {
        let source = "<?php\nclass Item\n{\n    public function run($optional = 1, $required)\n    {\n    }\n}\nclass Child extends Item\n{\n}";
        check_with_registry(source, source);
    }

    #[test]
    fn below_php82_keeps_intersection() {
        let source = "<?php\nclass Item\n{\n    private function run($optional = 1, A&B $required)\n    {\n    }\n}";
        assert_rule(
            &OptionalParametersAfterRequired::new(Some(Version::new(8, 1))),
            source,
            source,
        );
    }

    #[test]
    fn below_php71() {
        let source = "<?php\nclass Item\n{\n    private function run($optional = 1, $required)\n    {\n    }\n}";
        assert_rule(
            &OptionalParametersAfterRequired::new(Some(Version::new(7, 0))),
            source,
            source,
        );
    }
}
