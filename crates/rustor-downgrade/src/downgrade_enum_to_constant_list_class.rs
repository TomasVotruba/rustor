//! Turns an enum, which PHP 8.1 introduced, into a class with a public constant per case, and a method parameter
//! typed with an enum into the scalar type its cases share, documented as `@param Enum::*`. A case without a value
//! becomes its lowercased name, as Rector does. The comments of the enum and its cases are kept.

use std::sync::Arc;

use php_parser::ast::{Arena, IntoNode, Node, Parameter, StmtClass, StmtClassMethod, StmtEnum, Vec};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classmember::parse_members;
use rustor_base::rule::internal::docblock::{add_tags, method_leading_token_mut};
use rustor_base::rule::internal::downgrade::remove_param_type;
use rustor_base::rule::internal::enumcollector::EnumCollector;
use rustor_base::rule::internal::nodeutil::{identifier, identifier_name, move_leading_trivia};
use rustor_base::rule::internal::nodewalk::{indentation, inspect_mut, leading_token, replace, set_leading_trivia};
use rustor_base::rule::internal::snippet::print;
use rustor_base::rule::internal::tokens::{self, Trivia};

/// Downgrades enums to constant list classes.
pub struct DowngradeEnumToConstantListClass {
    enums: Arc<EnumCollector>,
}

impl DowngradeEnumToConstantListClass {
    /// Reads the enums declared across the project.
    pub fn with_enums(enums: Arc<EnumCollector>) -> Self {
        Self { enums }
    }
}

impl Rule for DowngradeEnumToConstantListClass {
    fn name(&self) -> &'static str {
        "downgrade-enum-to-constant-list-class"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node {
                changed |= self.downgrade_parameters(arena, method);
            }
            true
        });
        replace(root, &mut |node| {
            let Node::StmtEnum(declaration) = node else {
                return None;
            };
            let class = class_from_enum(arena, declaration)?;
            changed = true;
            Some(class)
        });
        changed
    }
}

impl DowngradeEnumToConstantListClass {
    /// Reports whether it changed any parameter.
    fn downgrade_parameters<'a>(&self, arena: &'a Arena, method: &mut StmtClassMethod<'a>) -> bool {
        let mut tags = std::vec::Vec::new();
        for parameter in method.params.iter_mut().flatten() {
            let Node::Parameter(parameter) = parameter else {
                continue;
            };
            let (type_name, nullable) = match parameter.r#type.as_ref() {
                Some(Node::Nullable(nullable)) => (nullable.expr.as_ref(), true),
                other => (other, false),
            };
            let Some(type_name) = type_name else {
                continue;
            };
            if !matches!(
                type_name,
                Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)
            ) {
                continue;
            }
            let Some(class_name) = resolved_name(type_name) else {
                continue;
            };
            let Some(scalar_type) = self.enums.scalar_type(class_name) else {
                continue;
            };
            let Some(name) = variable_name(parameter.var.as_ref()) else {
                continue;
            };
            let mut tag = format!("\\{}::*", class_name.strip_prefix('\\').unwrap_or(class_name));
            if nullable {
                tag = format!("?{tag}");
            }
            if scalar_type.is_empty() {
                remove_param_type(arena, parameter);
            } else {
                replace_type_name(arena, parameter, scalar_type);
            }
            tags.push(format!("@param {tag} {name}"));
        }
        add_tags(arena, method_leading_token_mut(method), &tags);
        !tags.is_empty()
    }
}

/// Swaps the class name in a parameter's type for a scalar type, keeping a `?` around it.
fn replace_type_name<'a>(arena: &'a Arena, parameter: &mut Parameter<'a>, scalar_type: &str) {
    let slot = match parameter.r#type.as_mut() {
        Some(Node::Nullable(nullable)) => &mut nullable.expr,
        _ => &mut parameter.r#type,
    };
    let Some(type_name) = slot.as_ref() else {
        return;
    };
    let mut scalar = identifier(arena, TokenId::T_STRING, scalar_type);
    move_leading_trivia(arena, type_name, &mut scalar);
    *slot = Some(scalar);
}

fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = node else {
        return None;
    };
    identifier_name(variable.name.as_ref())
}

/// Builds the class an enum becomes: its cases turned into public constants, its other members kept, each on its
/// own line.
fn class_from_enum<'a>(arena: &'a Arena, declaration: &mut StmtEnum<'a>) -> Option<Node<'a>> {
    let mut constants = std::vec::Vec::new();
    for statement in declaration.stmts.iter().flatten() {
        let Node::StmtEnumCase(enum_case) = statement else {
            continue;
        };
        let name = identifier_name(enum_case.name.as_ref())?;
        let value = match enum_case.expr.as_ref() {
            Some(expr) => print(expr),
            None => format!("'{}'", name.to_lowercase()),
        };
        let indent = indentation(statement);
        let mut members = parse_members(arena, &format!("\n{indent}public const {name} = {value};"))?;
        if members.len() != 1 {
            return None;
        }
        let mut member = members.pop()?;
        let comments = without_whitespace(leading_token(statement).and_then(|leading| leading.free_floating));
        if !comments.is_empty() {
            let ends_line = comments
                .last()
                .and_then(|last| last.value)
                .is_some_and(|value| value.ends_with(b"\n"));
            let mut trivia = newline(arena, &indent);
            trivia.extend(comments);
            if ends_line {
                trivia.extend(tokens::whitespace(arena, &indent).unwrap_or_default());
            } else {
                trivia.extend(newline(arena, &indent));
            }
            set_leading_trivia(arena, &mut member, Some(arena.alloc_slice_copy(&trivia)));
        }
        constants.push(member);
    }

    let mut constants = constants.into_iter();
    let mut statements = Vec::new_in(arena);
    for mut statement in declaration.stmts.take().into_iter().flatten() {
        if matches!(statement, Node::StmtEnumCase(_)) {
            statements.extend(constants.next());
            continue;
        }
        let indent = indentation(&statement);
        if let Some(leading) = leading_token(&statement)
            && without_whitespace(leading.free_floating).is_empty()
        {
            set_leading_trivia(arena, &mut statement, tokens::whitespace(arena, &format!("\n{indent}")));
        }
        statements.push(statement);
    }

    let enum_leading = declaration.enum_tkn.and_then(|token| token.free_floating);
    let class_token = tokens::with_trivia(arena, tokens::token(arena, TokenId::T_CLASS, "class"), enum_leading);
    Some(
        StmtClass {
            class_tkn: Some(class_token),
            name: declaration.name.take(),
            open_curly_bracket_tkn: declaration.open_curly_bracket_tkn,
            stmts: Some(statements),
            close_curly_bracket_tkn: declaration.close_curly_bracket_tkn,
            ..Default::default()
        }
        .node(arena),
    )
}

fn without_whitespace<'a>(free_floating: Trivia<'a>) -> std::vec::Vec<Token<'a>> {
    free_floating
        .unwrap_or_default()
        .iter()
        .filter(|trivia| trivia.id != TokenId::T_WHITESPACE)
        .copied()
        .collect()
}

fn newline<'a>(arena: &'a Arena, indent: &str) -> std::vec::Vec<Token<'a>> {
    tokens::whitespace(arena, &format!("\n{indent}"))
        .unwrap_or_default()
        .to_vec()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::version::Version;

    use super::DowngradeEnumToConstantListClass;
    use rustor_base::rule::internal::enumcollector::EnumCollector;
    use rustor_base::testing::{assert_rule_as, with_root};

    fn check(source: &str, expected: &str) {
        let mut enums = EnumCollector::new();
        with_root(source, |_, root| enums.collect(root));
        let rule = DowngradeEnumToConstantListClass::with_enums(Arc::new(enums));
        assert_rule_as(&rule, Version::new(8, 1), source, expected);
    }

    #[test]
    fn turns_an_enum_into_a_class_of_constants() {
        check(
            "<?php\nnamespace App;\n\nenum Direction\n{\n    case LEFT;\n\n    case RIGHT;\n\n    public static function otherMethod()\n    {\n    }\n}",
            "<?php\nnamespace App;\n\nclass Direction\n{\n    public const LEFT = 'left';\n    public const RIGHT = 'right';\n    public static function otherMethod()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_the_values_of_a_backed_enum() {
        check(
            "<?php\nenum Status: int\n{\n    case Active = 1;\n    case Inactive = 2;\n}",
            "<?php\nclass Status\n{\n    public const Active = 1;\n    public const Inactive = 2;\n}",
        );
    }

    #[test]
    fn types_an_enum_parameter_with_the_case_type() {
        check(
            "<?php\nenum Gear\n{\n    case FIRST;\n}\nfinal class Car\n{\n    public function changeGear(Gear $gear, ?Gear $next)\n    {\n    }\n}",
            "<?php\nclass Gear\n{\n    public const FIRST = 'first';\n}\nfinal class Car\n{\n    /**\n     * @param \\Gear::* $gear\n     * @param ?\\Gear::* $next\n     */\n    public function changeGear(string $gear, ?string $next)\n    {\n    }\n}",
        );
    }

    #[test]
    fn removes_the_type_of_an_enum_parameter_without_cases() {
        check(
            "<?php\nenum Anything\n{\n    const LEFT = 'left';\n}\nfinal class Car\n{\n    public function with(Anything $anything)\n    {\n    }\n}",
            "<?php\nclass Anything\n{\n    const LEFT = 'left';\n}\nfinal class Car\n{\n    /**\n     * @param \\Anything::* $anything\n     */\n    public function with($anything)\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_the_comments_of_the_enum_and_its_cases() {
        check(
            "<?php\n/**\n * Direction of travel.\n */\nenum Direction\n{\n    // to the left\n    case LEFT;\n\n    case RIGHT;\n}",
            "<?php\n/**\n * Direction of travel.\n */\nclass Direction\n{\n    // to the left\n    public const LEFT = 'left';\n    public const RIGHT = 'right';\n}",
        );
    }

    #[test]
    fn keeps_parameters_typed_with_a_class() {
        let source = "<?php\nfinal class Car\n{\n    public function with(Engine $engine)\n    {\n    }\n}";
        check(source, source);
    }
}
