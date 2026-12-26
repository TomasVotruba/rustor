//! Folds a class's declared properties into the constructor parameters that
//! assign them, using the promotion syntax PHP 8.0 added. Other constructor
//! statements stay: those before the `$this->x = $y;` assignment must not use
//! `$y` or `$this->x`, those after it must not write `$y`, and read it as
//! `$this->x` from then on. A parameter named other than its property is
//! renamed to it, along with its `@param` tag, or stays as it is when
//! `rename_property: false` is configured. A property with attributes stays,
//! as they would crowd the signature. The property's docblock and modifiers
//! move onto the parameter; the changed signature is reprinted as Rector
//! prints it: one parameter per line, with a trailing comma.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{
    Arena, ExprFunctionCall, Identifier, IntoNode, Node, Nullable, ScalarEncapsedStringBrackets, StmtClass,
    StmtClassMethod, StmtPropertyList, Union, Vec,
};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;
use php_parser::visitor::printer::{Printer, PrinterState};
use serde_json::Value;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::nativefunction;
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, has_modifier, identifier_name, text};
use rustor_base::rule::internal::nodewalk::{
    clone, indentation, inspect, inspect_mut, leading_token, reindent, remove_statements, set_leading_trivia,
    token_comments, token_text,
};
use rustor_base::rule::internal::propertyinit::this_property_name;
use rustor_base::rule::internal::propertywrite;
use rustor_base::rule::internal::symfony::this_property_fetch;
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::variablescope::{count_variable, has_hidden_access};

const VISIBILITY_KEYWORDS: &[&str] = &["public", "protected", "private"];

/// The lowercase native and PHPDoc type keywords a bare name in a `@var` tag
/// can also be.
const BUILTIN_TYPES: &[&str] = &[
    "int", "integer", "float", "double", "string", "bool", "boolean", "array", "iterable", "callable", "object",
    "mixed", "null", "false", "true", "resource", "scalar", "numeric", "list", "self", "static", "never", "void",
];

/// Folds properties into the constructor parameters that assign them.
#[derive(Default)]
pub struct ConstructorPropertyPromotion {
    pub php_version: Option<Version>,
    /// Lets a public property of a final root class take a narrower or new type
    inline_public: bool,
    /// Leaves Doctrine entities alone entirely
    disallow_model_based_classes: bool,
    /// Rector's `rename_property: false`
    keep_parameter_names: bool,
    collector: Option<Arc<Collector>>,
}

impl ConstructorPropertyPromotion {
    pub fn new(php_version: Option<Version>) -> Self {
        ConstructorPropertyPromotion {
            php_version,
            ..Default::default()
        }
    }

    /// Knows the properties a parent constructor may write.
    pub fn with_collector(php_version: Option<Version>, collector: Arc<Collector>) -> Self {
        ConstructorPropertyPromotion {
            php_version,
            collector: Some(collector),
            ..Default::default()
        }
    }

    /// Reads Rector's `inline_public`, `allow_model_based_classes` and
    /// `rename_property` options; all default the way Rector's do.
    pub fn configure(&mut self, configuration: &str) -> Result<(), String> {
        let options: Value = serde_json::from_str(configuration.trim()).map_err(|error| error.to_string())?;
        let option = |name: &str| options.get(name).and_then(Value::as_bool);
        self.inline_public = option("inline_public") == Some(true);
        self.disallow_model_based_classes = option("allow_model_based_classes") == Some(false);
        self.keep_parameter_names = option("rename_property") == Some(false);
        Ok(())
    }
}

impl Rule for ConstructorPropertyPromotion {
    fn name(&self) -> &'static str {
        "constructor-property-promotion"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["__construct"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return false;
        }
        let imports = docclass::collect(root);
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if matches!(node, Node::StmtClass(_))
                && let Some(plan) = self.plan(node, &imports)
            {
                promote_class(context.arena, node, plan);
                changed = true;
            }
            true
        });
        changed
    }
}

/// The type a promoted parameter declares, relative to the parameter's and
/// the property's.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PromotedType {
    /// The parameter's type as written, none for an untyped one
    Parameter,
    /// The property's type as written
    Property,
    /// The parameter's `?T` or `T|null` without its null: the nullable's inner
    /// type, or the union member at the index
    ParameterCore(Option<usize>),
    /// `?T` of the parameter's T
    NullableParameter,
    /// The parameter's union with `null` added
    UnionWithNull,
    /// The parameter's T with `false` added
    UnionWithFalse,
}

/// One property folded into one parameter.
struct Promotion {
    parameter: usize,
    property_list: usize,
    /// The index of the assignment in the constructor body
    assignment: usize,
    /// The property's name, without `$`
    name: String,
    promoted_type: PromotedType,
    /// The property's leading trivia from its first comment on, as token kinds
    /// and texts, or none when nothing worth keeping is left after dropping
    /// redundant `@var`s
    comment_texts: std::vec::Vec<(TokenId, String)>,
    /// The `@var` type of an untyped property moving onto an untyped
    /// parameter, which the constructor's docblock takes as `@param`
    parameter_tag: String,
    /// The parameter's name before it takes the property's
    renamed_from: String,
}

/// Everything decided about one class before it changes.
struct Plan {
    constructor: usize,
    promotions: std::vec::Vec<Promotion>,
    class_indent: String,
}

impl ConstructorPropertyPromotion {
    fn plan(&self, node: &Node<'_>, imports: &Imports) -> Option<Plan> {
        let Node::StmtClass(class) = node else {
            return None;
        };
        let constructor_index = sole_constructor(class)?;
        let Node::StmtClassMethod(constructor) = &slice(&class.stmts)[constructor_index] else {
            return None;
        };
        let Some(Node::StmtStmtList(body)) = &constructor.stmt else {
            return None;
        };
        let statements = slice(&body.stmts);
        let promotions = self.planned_promotions(
            node,
            class,
            &slice(&class.stmts)[constructor_index],
            statements,
            imports,
        )?;
        if !keeps_property_order(slice(&class.stmts), constructor_index, &promotions) {
            return None;
        }
        if !can_lay_out(constructor) {
            return None;
        }
        Some(Plan {
            constructor: constructor_index,
            promotions,
            class_indent: close_brace_indentation(class),
        })
    }

    /// The first `$this->name = $param;` that can move into the signature, with its index.
    fn movable_assignment(
        &self,
        class: &StmtClass<'_>,
        statements: &[Node<'_>],
        name: &str,
    ) -> Option<(usize, String)> {
        statements.iter().enumerate().find_map(|(index, statement)| {
            let (property, parameter) = property_assignment(statement)?;
            (property == name && self.can_move(class, statements, index, name, &parameter))
                .then_some((index, parameter))
        })
    }

    /// Whether the assignment means the same once the property is set before the body runs and the later
    /// statements read it in place of the parameter.
    fn can_move(
        &self,
        class: &StmtClass<'_>,
        statements: &[Node<'_>],
        index: usize,
        name: &str,
        parameter: &str,
    ) -> bool {
        let variable = format!("${parameter}");
        let (before, after) = (&statements[..index], &statements[index + 1..]);
        before.iter().all(|statement| {
            count_variable(statement, &variable) == 0
                && !has_hidden_access(statement)
                && !mentions_property(statement, name)
                && !returns(statement)
                && (!is_parent_constructor_call(statement) || self.parent_leaves_property(class, name))
        }) && after.iter().all(|statement| {
            !self.writes_variable(statement, &variable)
                && !interpolates_by_name(statement, &variable)
                && (parameter == name
                    || (!has_hidden_access(statement) && count_variable(statement, &format!("${name}")) == 0))
        }) && !reads_after_property_write(after, name, &variable)
    }

    /// Whether no parent declares the property, which its constructor could write.
    /// Whether the property's native or `@var` type holds an object PHPStan reads as callable, one of a class or
    /// interface declaring or inheriting `__invoke()` but `Closure`: Rector leaves such a property alone.
    fn types_invokable(
        &self,
        property_list: &StmtPropertyList<'_>,
        comments: &[(TokenId, String)],
        imports: &Imports,
    ) -> bool {
        let Some(collector) = &self.collector else {
            return false;
        };
        let mut classes = std::vec::Vec::new();
        if let Some(type_node) = &property_list.r#type {
            inspect(type_node, &mut |node| {
                classes.extend(resolved_name(node).map(str::to_string));
                true
            });
        }
        for var_type in var_types(comments) {
            classes.extend(
                var_type
                    .split(['|', '&', '?', '(', ')'])
                    .filter_map(|member| imports.resolve(member.trim())),
            );
        }
        classes.iter().any(|class| {
            let class = class.trim_start_matches('\\');
            !class.eq_ignore_ascii_case("closure") && collector.is_invokable(class)
        })
    }

    fn parent_leaves_property(&self, class: &StmtClass<'_>, name: &str) -> bool {
        class.extends.as_ref().and_then(resolved_name).is_some_and(|parent| {
            self.collector
                .as_ref()
                .is_none_or(|collector| collector.property_type(parent, name, false).is_none())
        })
    }

    /// Whether a statement writes the variable, passing it by reference included.
    fn writes_variable(&self, statement: &Node<'_>, variable: &str) -> bool {
        let write_count = |node: &Node<'_>| {
            propertywrite::collect(node)
                .variables
                .get(variable)
                .copied()
                .unwrap_or(0)
        };
        let mut own_writes = write_count(statement);
        let mut written = false;
        inspect(statement, &mut |node| {
            let arguments = match node {
                Node::StmtForeach(foreach) if foreach.ampersand_tkn.is_some() => {
                    written |= variable_below_dimensions(foreach.expr.as_ref()) == Some(variable);
                    return true;
                }
                Node::ExprFunctionCall(call) => &call.args,
                Node::ExprMethodCall(call) => &call.args,
                Node::ExprNullsafeMethodCall(call) => &call.args,
                Node::ExprStaticCall(call) => &call.args,
                Node::ExprNew(new) => &new.args,
                // a closure writes its own variable, unless it binds this one by reference
                Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => {
                    own_writes -= write_count(node);
                    if let Node::ExprClosure(closure) = node {
                        written |= slice(&closure.uses).iter().any(|bound| {
                            matches!(bound, Node::ExprClosureUse(bound) if bound.ampersand_tkn.is_some()
                                && variable_below_dimensions(bound.var.as_ref()) == Some(variable))
                        });
                    }
                    return false;
                }
                _ => return true,
            };
            written |= slice(arguments).iter().enumerate().any(|(position, argument)| {
                let Node::Argument(argument) = argument else {
                    return false;
                };
                variable_below_dimensions(argument.expr.as_ref()) == Some(variable)
                    && self.takes_by_reference(node, position, identifier_name(argument.name.as_ref()))
            });
            true
        });
        written || own_writes > 0
    }

    fn takes_by_reference(&self, call: &Node<'_>, position: usize, argument_name: Option<&str>) -> bool {
        let method_name = match call {
            Node::ExprFunctionCall(call) => return self.function_takes_by_reference(call, position, argument_name),
            Node::ExprMethodCall(call) => identifier_name(call.method.as_ref()),
            Node::ExprNullsafeMethodCall(call) => identifier_name(call.method.as_ref()),
            Node::ExprStaticCall(call) => identifier_name(call.call.as_ref()),
            _ => Some("__construct"),
        };
        let position = argument_name.is_none().then_some(position);
        self.collector
            .as_ref()
            .zip(method_name)
            .is_some_and(|(collector, name)| collector.any_method_takes_by_reference(name, position))
    }

    fn function_takes_by_reference(
        &self,
        call: &ExprFunctionCall<'_>,
        position: usize,
        argument_name: Option<&str>,
    ) -> bool {
        let Some(function) = call.function.as_ref() else {
            return false;
        };
        let name = resolved_name(function).map_or_else(|| token_text(function), str::to_string);
        let own = self.collector.as_ref().and_then(|collector| collector.function(&name));
        if let Some(own) = own {
            return own.params.iter().enumerate().any(|(index, parameter)| {
                parameter.by_reference
                    && match argument_name {
                        Some(name) => parameter.name.trim_start_matches('$') == name,
                        None => index == position || (parameter.variadic && index < position),
                    }
            });
        }
        let short_name = name.rsplit('\\').next().unwrap_or(&name).to_lowercase();
        nativefunction::parameters(&short_name).is_some_and(|parameters| {
            parameters.iter().enumerate().any(|(index, parameter)| {
                parameter.by_reference
                    && match argument_name {
                        Some(name) => parameter.name.trim_start_matches('$') == name,
                        None => index == position || (parameter.variadic && index < position),
                    }
            })
        })
    }

    /// Pairs the constructor assignments with the parameter and property they
    /// fold together, or none when no property can be folded.
    fn planned_promotions(
        &self,
        node: &Node<'_>,
        class: &StmtClass<'_>,
        constructor_node: &Node<'_>,
        statements: &[Node<'_>],
        imports: &Imports,
    ) -> Option<std::vec::Vec<Promotion>> {
        let Node::StmtClassMethod(constructor) = constructor_node else {
            return None;
        };
        let parameters = slice(&constructor.params);
        let parameters_by_name = parameters_by_name(parameters);
        let class_statements = slice(&class.stmts);
        let properties = property_lists_by_name(class_statements);
        let constructor_docblock = token_comments(leading_token(constructor_node));
        let is_final = has_class_modifier(class, "final");
        let is_entity = is_doctrine_entity(node, class);
        if is_entity && self.disallow_model_based_classes {
            return None;
        }
        let sole_writer = constructor_sole_writer(node, class);

        let plan = |name: &String| -> Option<Promotion> {
            let (assignment, parameter_name) = self.movable_assignment(class, statements, name)?;
            let parameter_name = &parameter_name;
            if self.keep_parameter_names && parameter_name != name {
                return None;
            }
            let (&parameter_index, &property_index) = (parameters_by_name.get(parameter_name)?, properties.get(name)?);
            // like Rector, the parameter takes the property's name, unless
            // another parameter holds it already
            if parameter_name != name {
                let taken = parameters_by_name
                    .get(name)
                    .is_some_and(|&other| other != parameter_index);
                if taken {
                    return None;
                }
            }
            let Node::Parameter(parameter) = &parameters[parameter_index] else {
                return None;
            };
            let Node::StmtPropertyList(property_list) = &class_statements[property_index] else {
                return None;
            };
            let modifiers = slice(&property_list.modifiers);

            let narrowable = sole_writer(name)
                && class_scoped_writes(modifiers, is_final && class.extends.is_none(), self.inline_public);
            // a parent declaring the property untyped forbids typing it here
            let legal = is_legal_promotion(parameter, property_list, is_final, self.inline_public)
                && (class.extends.is_none() || has_modifier_keyword(modifiers, "private"));
            let (promoted_type, comments) = planned_promotion(
                parameter,
                property_list,
                leading_token(&class_statements[property_index]),
                narrowable,
                legal,
            )?;
            // a property cannot be typed as callable
            if property_list.r#type.is_none() && var_types(&comments).iter().any(|var_type| names_callable(var_type)) {
                return None;
            }
            if self.types_invokable(property_list, &comments, imports) {
                return None;
            }
            if has_serializer_type(&class_statements[property_index]) {
                return None;
            }
            if has_default(property_list) && restores_without_constructor(class_statements) {
                return None;
            }
            // a mock or a child class can skip the constructor and rely on the default
            if has_non_null_default(property_list) && class.name.is_some() && !has_class_modifier(class, "final") {
                return None;
            }
            let promoted_text = promoted_text(promoted_type, parameter, property_list);
            // Doctrine hydrates an entity's properties by reflection, so one
            // keeps exactly the type it declared
            if is_entity
                && (property_list.r#type.is_none() || promoted_text != written_text(property_list.r#type.as_ref()))
            {
                return None;
            }

            let mut has_parameter_tag = has_param_tag(&constructor_docblock, parameter_name);
            let mut parameter_tag = String::new();
            if parameter.r#type.is_none() && !has_parameter_tag {
                parameter_tag = movable_var_type(&comments)?;
                has_parameter_tag = !parameter_tag.is_empty();
            } else if !has_parameter_tag
                && let Some(var_type) = sole_var_type(&comments)
                && !same_type(&var_type, &promoted_text)
            {
                // a docblock holding only a bare @var reads better as @param
                parameter_tag = var_type;
                has_parameter_tag = true;
            }
            let comment_texts = kept_comments(&comments, name, &promoted_text, has_parameter_tag)?;
            Some(Promotion {
                parameter: parameter_index,
                property_list: property_index,
                assignment,
                name: name.clone(),
                promoted_type,
                comment_texts,
                parameter_tag,
                renamed_from: parameter_name.clone(),
            })
        };
        let mut names = std::vec::Vec::new();
        for (name, _) in statements.iter().filter_map(property_assignment) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        let mut promotions: std::vec::Vec<Promotion> = names
            .iter()
            .filter(|name| !assigns_null(node, name))
            .filter_map(plan)
            .collect();
        // Rector adds the tags in the order of the properties
        promotions.sort_by_key(|promotion| promotion.property_list);
        if promotions.iter().any(|promotion| !promotion.parameter_tag.is_empty())
            && !can_take_param_tags(constructor_node)
        {
            return None;
        }
        (!promotions.is_empty()).then_some(promotions)
    }
}

/// A promoted property is declared where the constructor stands, in parameter
/// order, so promotion must not move it past other instance properties:
/// `serialize()`, `var_export()` and array casts follow the declared order.
fn keeps_property_order(class_statements: &[Node<'_>], constructor_index: usize, promotions: &[Promotion]) -> bool {
    let mut before = std::vec::Vec::new();
    let mut after = std::vec::Vec::new();
    for (index, statement) in class_statements.iter().enumerate() {
        if index == constructor_index {
            let Node::StmtClassMethod(constructor) = statement else {
                return false;
            };
            for (parameter_index, parameter) in slice(&constructor.params).iter().enumerate() {
                let Node::Parameter(parameter) = parameter else {
                    continue;
                };
                if let Some(promotion) = promotions
                    .iter()
                    .find(|promotion| promotion.parameter == parameter_index)
                {
                    after.push(promotion.name.clone());
                } else if !slice(&parameter.modifiers).is_empty()
                    && let Some(name) = variable_name(parameter.var.as_ref())
                {
                    before.push(name.clone());
                    after.push(name);
                }
            }
            continue;
        }
        let Node::StmtPropertyList(property_list) = statement else {
            continue;
        };
        if has_modifier_keyword(slice(&property_list.modifiers), "static") {
            continue;
        }
        let promoted = promotions.iter().any(|promotion| promotion.property_list == index);
        for property in slice(&property_list.props) {
            let Node::StmtProperty(property) = property else {
                continue;
            };
            if let Some(name) = variable_name(property.var.as_ref()) {
                before.push(name.clone());
                if !promoted {
                    after.push(name);
                }
            }
        }
    }
    before == after
}

fn slice<'t, 'a>(nodes: &'t Option<Vec<'a, Node<'a>>>) -> &'t [Node<'a>] {
    nodes.as_deref().unwrap_or_default()
}

/// The indentation of the class's closing brace: an anonymous class opens in the middle of a line.
fn close_brace_indentation(class: &StmtClass<'_>) -> String {
    let trivia = class.close_curly_bracket_tkn.and_then(|close| close.free_floating);
    let text: std::vec::Vec<u8> = trivia
        .unwrap_or_default()
        .iter()
        .flat_map(|item| item.bytes().to_vec())
        .collect();
    let line = text.rsplit(|&byte| byte == b'\n').next().unwrap_or_default();
    String::from_utf8_lossy(line).into_owned()
}

fn promote_class<'a>(arena: &'a Arena, node: &mut Node<'a>, plan: Plan) {
    let Node::StmtClass(class) = node else {
        return;
    };
    let Some(statements) = class.stmts.as_mut() else {
        return;
    };

    let constructor_indent = indentation(&statements[plan.constructor]);
    let mut indent_unit = constructor_indent
        .strip_prefix(plan.class_indent.as_str())
        .unwrap_or(&constructor_indent)
        .to_string();
    if indent_unit.is_empty() {
        indent_unit = "    ".to_string();
    }
    // a constructor keeping its body keeps its signature too, unless comments move into it
    if let Node::StmtClassMethod(constructor) = &mut statements[plan.constructor]
        && (empties_body(constructor, &plan.promotions)
            || plan
                .promotions
                .iter()
                .any(|promotion| !promotion.comment_texts.is_empty()))
    {
        lay_out_parameters(arena, constructor, &constructor_indent, &indent_unit);
    }

    let property_lists: std::vec::Vec<Node<'a>> = plan
        .promotions
        .iter()
        .map(|promotion| clone(arena, &statements[promotion.property_list]))
        .collect();
    let property_indents: std::vec::Vec<String> = plan
        .promotions
        .iter()
        .map(|promotion| indentation(&statements[promotion.property_list]))
        .collect();
    let removed: HashSet<usize> = plan
        .promotions
        .iter()
        .map(|promotion| node_id(&statements[promotion.property_list]))
        .collect();
    let constructor_id = node_id(&statements[plan.constructor]);
    remove_statements(arena, statements, &mut |statement| {
        removed.contains(&node_id(statement))
    });

    let Some(constructor_node) = statements
        .iter_mut()
        .find(|statement| node_id(statement) == constructor_id)
    else {
        return;
    };
    rename_parameters(arena, constructor_node, &plan.promotions);
    add_param_tags(arena, constructor_node, &plan.promotions);
    let Node::StmtClassMethod(constructor) = constructor_node else {
        return;
    };
    for ((promotion, property_list), property_indent) in
        plan.promotions.iter().zip(property_lists).zip(property_indents)
    {
        if let Some(parameter) = constructor
            .params
            .as_mut()
            .and_then(|params| params.get_mut(promotion.parameter))
        {
            promote_parameter(arena, parameter, promotion, property_list, &property_indent);
        }
    }
    if let Some(Node::StmtStmtList(body)) = &mut constructor.stmt {
        let assignments: HashSet<usize> = plan.promotions.iter().map(|promotion| promotion.assignment).collect();
        let drops_last = assignments.contains(&slice(&body.stmts).len().wrapping_sub(1));
        if let Some(statements) = body.stmts.as_mut() {
            let mut index = 0;
            remove_statements(arena, statements, &mut |_| {
                index += 1;
                assignments.contains(&(index - 1))
            });
            for promotion in &plan.promotions {
                for statement in statements.iter_mut() {
                    read_property(arena, statement, &promotion.renamed_from, &promotion.name);
                }
            }
        }
        if drops_last && let Some(close) = body.close_curly_bracket_tkn {
            body.close_curly_bracket_tkn = Some(collapse_blank_lines(arena, close));
        }
    }
}

/// Reads `$this->name` in place of the promoted parameter. A closure keeps the variable it binds, under its new name.
fn read_property<'a>(arena: &'a Arena, node: &mut Node<'a>, parameter: &str, name: &str) {
    let variable = format!("${parameter}");
    inspect_mut(node, &mut |node| {
        match node {
            Node::ExprClosure(_) | Node::ExprArrowFunction(_) => {
                rename_bound_variable(arena, node, &variable, name);
                return false;
            }
            Node::StmtFunction(_) => return false,
            // only the arguments of an anonymous class belong to the constructor
            Node::StmtClass(class) => {
                for argument in class.args.iter_mut().flatten() {
                    read_property(arena, argument, parameter, name);
                }
                return false;
            }
            Node::ScalarEncapsed(string) => brace_parts(arena, &mut string.parts, &variable),
            Node::ScalarHeredoc(string) => brace_parts(arena, &mut string.parts, &variable),
            Node::ExprShellExec(command) => brace_parts(arena, &mut command.parts, &variable),
            Node::ExprVariable(read) if identifier_name(read.name.as_ref()) == Some(variable.as_str()) => {
                *node = this_property_fetch(arena, name, Some(node));
                return false;
            }
            _ => {}
        }
        true
    });
}

/// Renames the variable inside a closure, unless a parameter of the closure hides it.
fn rename_bound_variable<'a>(arena: &'a Arena, closure: &mut Node<'a>, variable: &str, name: &str) {
    let renamed = format!("${name}");
    if renamed == variable {
        return;
    }
    inspect_mut(closure, &mut |node| {
        let params = match node {
            Node::ExprClosure(closure) => slice(&closure.params),
            Node::ExprArrowFunction(function) => slice(&function.params),
            Node::StmtFunction(_) | Node::StmtClass(_) => return false,
            Node::ExprVariable(bound) => {
                if let Some(Node::Identifier(identifier)) = &mut bound.name
                    && text(identifier.value) == variable
                {
                    rename_identifier(arena, identifier, &renamed);
                }
                return true;
            }
            _ => return true,
        };
        !params.iter().any(|parameter| {
            matches!(parameter, Node::Parameter(parameter)
                if variable_below_dimensions(parameter.var.as_ref()) == Some(variable))
        })
    });
}

fn rename_identifier<'a>(arena: &'a Arena, identifier: &mut Identifier<'a>, renamed: &str) {
    let value: &'a str = arena.alloc_str(renamed);
    identifier.value = Some(value.as_bytes());
    if let Some(token) = identifier.identifier_tkn {
        identifier.identifier_tkn = Some(tokens::with_value(arena, token, renamed));
    }
}

/// Puts braces around the interpolations reading the variable: `"$name"` to `"{$name}"` and `"$name[key]"` to
/// `"{$name['key']}"`, as braces would read a bare key as a constant.
fn brace_parts<'a>(arena: &'a Arena, parts: &mut Option<Vec<'a, Node<'a>>>, variable: &str) {
    for part in parts.iter_mut().flatten() {
        if count_variable(part, variable) == 0 {
            continue;
        }
        match part {
            Node::ExprVariable(_) | Node::ExprPropertyFetch(_) | Node::ExprNullsafePropertyFetch(_) => {}
            Node::ExprArrayDimFetch(fetch) => {
                if let Some(Node::ScalarString(key)) = fetch.dim.as_mut() {
                    let quoted = format!("'{}'", text(key.value));
                    key.value = Some(arena.alloc_str(&quoted).as_bytes());
                    key.string_tkn = key.string_tkn.map(|token| tokens::with_value(arena, token, &quoted));
                }
            }
            _ => continue,
        }
        let var = std::mem::replace(part, Identifier::default().node(arena));
        *part = ScalarEncapsedStringBrackets {
            open_curly_bracket_tkn: Some(tokens::token(arena, TokenId::T_CURLY_OPEN, "{")),
            var: Some(var),
            close_curly_bracket_tkn: Some(tokens::char_token(arena, b'}')),
            ..Default::default()
        }
        .node(arena);
    }
}

/// Whether the body holds nothing but promoted assignments. Rector keeps the layout of the signature otherwise.
fn empties_body(constructor: &StmtClassMethod<'_>, promotions: &[Promotion]) -> bool {
    matches!(&constructor.stmt, Some(Node::StmtStmtList(body)) if slice(&body.stmts).len() == promotions.len())
}

/// Drops the blank lines left before the closing brace of a body emptied by
/// the rewrite, keeping only the brace's own indentation; a brace preceded by
/// a comment is left as written.
fn collapse_blank_lines<'a>(arena: &'a Arena, close_brace: &'a Token<'a>) -> &'a Token<'a> {
    let mut text = String::new();
    for trivia in close_brace.free_floating.unwrap_or_default() {
        if trivia.id != TokenId::T_WHITESPACE {
            return close_brace;
        }
        text.push_str(&String::from_utf8_lossy(trivia.bytes()));
    }
    let Some(newline) = text.rfind('\n') else {
        return close_brace;
    };
    tokens::with_trivia(
        arena,
        close_brace,
        tokens::whitespace(arena, &format!("\n{}", &text[newline + 1..])),
    )
}

/// The type of the property docblock's `@var` tag, which an untyped parameter
/// keeps as the constructor's `@param`, or "" when there is none; none for a
/// tag it cannot move as is: one with a description, a bare class name or a
/// callable.
fn movable_var_type(comments: &[(TokenId, String)]) -> Option<String> {
    let mut var_type = String::new();
    for (id, comment) in comments {
        if *id != TokenId::T_DOC_COMMENT {
            continue;
        }
        let lines: std::vec::Vec<&str> = comment.split('\n').collect();
        for tag in var_tags(&lines) {
            let tag_type = tag.type_text.as_str();
            if !var_type.is_empty()
                || !tag.rest.trim().is_empty()
                || is_class_name(tag_type)
                || names_callable(tag_type)
            {
                return None;
            }
            var_type = tag.type_text;
        }
    }
    Some(var_type)
}

/// The type of the `@var` tag when the comments are one docblock holding
/// nothing else: no description, no other text or tag; none for a bare class
/// name or a callable.
fn sole_var_type(comments: &[(TokenId, String)]) -> Option<String> {
    let mut docblocks = comments.iter().filter(|(id, _)| *id != TokenId::T_WHITESPACE);
    let (TokenId::T_DOC_COMMENT, docblock) = docblocks.next()? else {
        return None;
    };
    if docblocks.next().is_some() {
        return None;
    }
    let lines: std::vec::Vec<&str> = docblock.split('\n').collect();
    let mut tags = var_tags(&lines).into_iter();
    let tag = tags.next()?;
    if tags.next().is_some() || !tag.rest.trim().trim_end_matches("*/").trim().is_empty() {
        return None;
    }
    let other_text = lines.iter().enumerate().any(|(index, line)| {
        !(tag.first..=tag.last).contains(&index) && !line.trim().trim_matches(['/', '*']).trim().is_empty()
    });
    let tag_type = tag.type_text.as_str();
    if other_text || is_class_name(tag_type) || names_callable(tag_type) {
        return None;
    }
    Some(tag.type_text)
}

/// Whether `@param` lines can be added to the constructor: it has no
/// docblock, or a multi-line one whose closing `*/` sits on its own line.
fn can_take_param_tags(constructor: &Node<'_>) -> bool {
    let mut docblocks = 0;
    for trivia in leading_token(constructor)
        .and_then(|token| token.free_floating)
        .unwrap_or_default()
    {
        if trivia.id == TokenId::T_COMMENT {
            return false;
        }
        if trivia.id == TokenId::T_DOC_COMMENT {
            docblocks += 1;
            let value = String::from_utf8_lossy(trivia.bytes());
            let lines: std::vec::Vec<&str> = value.split('\n').collect();
            if lines.len() < 2 || lines.last().is_none_or(|last| last.trim() != "*/") {
                return false;
            }
        }
    }
    docblocks <= 1
}

/// Writes a `@param` line for every promotion that carries one into the
/// constructor's docblock, creating the docblock when there is none.
fn add_param_tags<'a>(arena: &'a Arena, constructor: &mut Node<'a>, promotions: &[Promotion]) {
    let indent = indentation(constructor);
    let tags: std::vec::Vec<String> = promotions
        .iter()
        .filter(|promotion| !promotion.parameter_tag.is_empty())
        .map(|promotion| format!("{indent} * @param {} ${}", promotion.parameter_tag, promotion.name))
        .collect();
    if tags.is_empty() {
        return;
    }
    let Some(leading) = leading_token(constructor) else {
        return;
    };
    let trivia = leading.free_floating.unwrap_or_default();
    let mut rewritten = trivia.to_vec();
    if let Some(index) = trivia.iter().position(|each| each.id == TokenId::T_DOC_COMMENT) {
        let value = String::from_utf8_lossy(trivia[index].bytes()).into_owned();
        let mut lines: std::vec::Vec<&str> = value.split('\n').collect();
        let last = lines.pop().unwrap_or_default();
        let mut joined: std::vec::Vec<String> = lines.iter().map(|line| line.to_string()).collect();
        joined.extend(tags);
        joined.push(last.to_string());
        rewritten[index] = *tokens::with_value(arena, &trivia[index], &joined.join("\n"));
    } else {
        if trivia.last().is_none_or(|last| last.id != TokenId::T_WHITESPACE) {
            return;
        }
        let docblock = tokens::token(
            arena,
            TokenId::T_DOC_COMMENT,
            &format!("/**\n{}\n{indent} */", tags.join("\n")),
        );
        rewritten.push(*docblock);
        rewritten.extend_from_slice(tokens::whitespace(arena, &format!("\n{indent}")).unwrap_or_default());
    }
    let rewritten: &'a [Token<'a>] = arena.alloc_slice_copy(&rewritten);
    set_leading_trivia(arena, constructor, Some(rewritten));
}

/// Gives each promoted parameter its property's name, and renames its
/// `@param` tag along, as Rector does.
fn rename_parameters<'a>(arena: &'a Arena, constructor_node: &mut Node<'a>, promotions: &[Promotion]) {
    for promotion in promotions {
        if promotion.name == promotion.renamed_from || promotion.renamed_from.is_empty() {
            continue;
        }
        let Node::StmtClassMethod(constructor) = &mut *constructor_node else {
            return;
        };
        if let Some(Node::Parameter(parameter)) = constructor
            .params
            .as_mut()
            .and_then(|params| params.get_mut(promotion.parameter))
            && let Some(Node::ExprVariable(variable)) = &mut parameter.var
            && let Some(Node::Identifier(identifier)) = &mut variable.name
        {
            rename_identifier(arena, identifier, &format!("${}", promotion.name));
        } else {
            continue;
        }

        let Some(leading) = leading_token(constructor_node) else {
            continue;
        };
        let trivia = leading.free_floating.unwrap_or_default();
        let mut changed = false;
        let mut rewritten = trivia.to_vec();
        for each in &mut rewritten {
            if each.id != TokenId::T_DOC_COMMENT {
                continue;
            }
            let value = String::from_utf8_lossy(each.bytes());
            let replaced = rename_param_tags(&value, &promotion.renamed_from, &promotion.name);
            if replaced != value {
                *each = *tokens::with_value(arena, each, &replaced);
                changed = true;
            }
        }
        if changed {
            let rewritten: &'a [Token<'a>] = arena.alloc_slice_copy(&rewritten);
            set_leading_trivia(arena, constructor_node, Some(rewritten));
        }
    }
}

fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// Where `\$name\b` first sits in the line of text after an `@param\b` tag
/// starting at tag, as the end of `@param\b[^\n]*?\$`.
fn param_tag_variable(docblock: &str, tag: usize, name: &str) -> Option<usize> {
    let bytes = docblock.as_bytes();
    let after_tag = tag + "@param".len();
    if bytes.get(after_tag).is_some_and(|&byte| is_word_byte(byte)) {
        return None;
    }
    // the tag runs to its line's end, or further while its type's brackets
    // stay open, as in a multi-line `@param array{...} $name`
    let mut line_end = after_tag;
    let mut depth = 0;
    loop {
        let next = docblock[line_end..]
            .find('\n')
            .map_or(docblock.len(), |offset| line_end + offset);
        depth += docblock[line_end..next]
            .chars()
            .map(|character| match character {
                '{' | '[' | '(' | '<' => 1,
                '}' | ']' | ')' | '>' => -1,
                _ => 0,
            })
            .sum::<i32>();
        line_end = next;
        if depth <= 0 || line_end >= docblock.len() {
            break;
        }
        line_end += 1;
    }
    let needle = format!("${name}");
    let mut from = after_tag;
    while let Some(offset) = docblock[from..line_end].find(&needle) {
        let start = from + offset;
        let end = start + needle.len();
        if !bytes.get(end).is_some_and(|&byte| is_word_byte(byte)) {
            return Some(start + 1);
        }
        from = start + 1;
    }
    None
}

/// Whether a docblock carries a `@param` tag for the named parameter.
fn has_param_tag(docblock: &str, name: &str) -> bool {
    docblock
        .match_indices("@param")
        .any(|(tag, _)| param_tag_variable(docblock, tag, name).is_some())
}

/// The types of the `@var` tags in the property's docblocks.
fn var_types(comments: &[(TokenId, String)]) -> std::vec::Vec<String> {
    comments
        .iter()
        .filter(|(id, _)| *id == TokenId::T_DOC_COMMENT)
        .flat_map(|(_, docblock)| var_tags(&docblock.split('\n').collect::<std::vec::Vec<_>>()))
        .map(|tag| tag.type_text)
        .collect()
}

/// Replaces `(@param\b[^\n]*?\$)old\b` with the tag naming new.
fn rename_param_tags(docblock: &str, old: &str, new: &str) -> String {
    let mut result = String::new();
    let mut copied = 0;
    let mut search = 0;
    while let Some(offset) = docblock[search..].find("@param") {
        let tag = search + offset;
        match param_tag_variable(docblock, tag, old) {
            Some(name_start) => {
                result.push_str(&docblock[copied..name_start]);
                result.push_str(new);
                copied = name_start + old.len();
                search = copied;
            }
            None => search = tag + 1,
        }
    }
    result.push_str(&docblock[copied..]);
    result
}

/// The index of the class's one and only `__construct` declaration with a
/// body; a class declaring the name twice, or abstract or static, is left
/// alone.
fn sole_constructor(class: &StmtClass<'_>) -> Option<usize> {
    let mut constructor = None;
    for (index, statement) in slice(&class.stmts).iter().enumerate() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        if !identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("__construct")) {
            continue;
        }
        if constructor.is_some()
            || method.stmt.is_none()
            || has_modifier(method, "abstract")
            || has_modifier(method, "static")
        {
            return None;
        }
        constructor = Some(index);
    }
    constructor
}

/// Matches `parent::__construct(...);`.
fn is_parent_constructor_call(statement: &Node<'_>) -> bool {
    let Node::StmtExpression(expression) = statement else {
        return false;
    };
    let Some(Node::ExprStaticCall(call)) = &expression.expr else {
        return false;
    };
    call.class
        .as_ref()
        .is_some_and(|class| token_text(class).trim().eq_ignore_ascii_case("parent"))
        && identifier_name(call.call.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("__construct"))
}

/// The property and variable of a plain `$this->name = $param;` statement.
fn property_assignment(statement: &Node<'_>) -> Option<(String, String)> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = &expression.expr else {
        return None;
    };
    Some((
        this_property_name(assign.var.as_ref())?.to_string(),
        variable_name(assign.expr.as_ref())?,
    ))
}

/// The variable, `$` included, an expression is or takes a dimension of.
fn variable_below_dimensions<'a>(expr: Option<&Node<'a>>) -> Option<&'a str> {
    match expr? {
        Node::ExprVariable(variable) => identifier_name(variable.name.as_ref()),
        Node::ExprArrayDimFetch(fetch) => variable_below_dimensions(fetch.var.as_ref()),
        _ => None,
    }
}

fn mentions_property(node: &Node<'_>, name: &str) -> bool {
    let mut found = false;
    inspect(node, &mut |node| {
        found |= this_property_name(Some(node)) == Some(name);
        !found
    });
    found
}

/// Whether a statement may leave the constructor early.
fn returns(statement: &Node<'_>) -> bool {
    let mut found = false;
    inspect(statement, &mut |node| {
        found |= matches!(node, Node::StmtReturn(_));
        !found && !matches!(node, Node::ExprClosure(_) | Node::StmtFunction(_) | Node::StmtClass(_))
    });
    found
}

/// Whether the class assigns null to the property, which the type of the parameter may not allow.
fn assigns_null(class: &Node<'_>, name: &str) -> bool {
    let mut found = false;
    inspect(class, &mut |node| {
        found |= matches!(node, Node::ExprAssign(assign)
            if this_property_name(assign.var.as_ref()) == Some(name) && is_null_constant(assign.expr.as_ref()));
        !found
    });
    found
}

/// Whether the variable is read once the property of the same value was written again.
fn reads_after_property_write(statements: &[Node<'_>], name: &str, variable: &str) -> bool {
    let (mut written, mut read) = (false, false);
    for statement in statements {
        let writes = propertywrite::collect(statement);
        if writes.computed || writes.counts.contains_key(name) {
            written = true;
        }
        read |= written && count_variable(statement, variable) > 0;
    }
    read
}

/// Whether a string reads the variable as `"${name}"`, a form no property has.
fn interpolates_by_name(statement: &Node<'_>, variable: &str) -> bool {
    let mut found = false;
    inspect(statement, &mut |node| {
        let parts = match node {
            Node::ScalarEncapsed(string) => &string.parts,
            Node::ScalarHeredoc(string) => &string.parts,
            Node::ExprShellExec(command) => &command.parts,
            _ => return !found,
        };
        found |= slice(parts)
            .iter()
            .any(|part| matches!(part, Node::ScalarEncapsedStringVar(_)) && count_variable(part, variable) > 0);
        !found
    });
    found
}

/// How a parameter and its property fold together: the promoted type and the
/// property's leading comments, or none when they cannot.
fn planned_promotion(
    parameter: &php_parser::ast::Parameter<'_>,
    property_list: &php_parser::ast::StmtPropertyList<'_>,
    property_leading: Option<&Token<'_>>,
    narrowable: bool,
    legal: bool,
) -> Option<(PromotedType, std::vec::Vec<(TokenId, String)>)> {
    if !slice(&parameter.modifiers).is_empty() {
        return None;
    }
    // an untyped parameter takes the property's type, which must accept its default
    if parameter.r#type.is_none()
        && let Some(property_type) = &property_list.r#type
        && parameter
            .default_value
            .as_ref()
            .is_some_and(|default| !may_accept(property_type, default))
    {
        return None;
    }
    if parameter.variadic_tkn.is_some() || parameter.ampersand_tkn.is_some() {
        return None;
    }
    if property_list.r#type.is_none()
        && parameter.r#type.is_some()
        && (!legal || names_callable(&written_text(parameter.r#type.as_ref())))
    {
        return None;
    }
    let props = slice(&property_list.props);
    if props.len() != 1 || !promotable_hooks(parameter, property_list) {
        return None;
    }
    // attributes moved onto the parameter make the signature hard to read
    if !slice(&property_list.attr_groups).is_empty() {
        return None;
    }
    if !has_promotable_modifiers(slice(&property_list.modifiers)) {
        return None;
    }

    let promoted_type = if parameter.r#type.is_none() && property_list.r#type.is_some() {
        PromotedType::Property
    } else if parameter.r#type.is_none() {
        PromotedType::Parameter
    } else if property_list.r#type.is_none() {
        // a `T $x = false` default widens the type to `T|false`; any other
        // constant default other than null is left alone
        if matches!(parameter.default_value, Some(Node::ExprConstFetch(_)))
            && !is_null_constant(parameter.default_value.as_ref())
        {
            with_false(parameter)?
        } else {
            explicitly_nullable(parameter)
        }
    } else {
        match same_or_nullable_type(parameter, property_list) {
            Some(promoted) => promoted,
            None if narrowable => narrowed_type(parameter, property_list)?,
            None => return None,
        }
    };
    Some((promoted_type, leading_comments(property_leading)))
}

/// Whether a property of the type may hold the literal default, as PHPStan's `accepts()` with strict types reads it:
/// false only when no member can, a default of unknown type may fit.
fn may_accept(property_type: &Node<'_>, default: &Node<'_>) -> bool {
    let kind = match default {
        Node::ScalarLnumber(_) => "int",
        Node::ScalarDnumber(_) => "float",
        Node::ScalarString(_) => "string",
        Node::ExprArray(_) => "array",
        Node::ExprConstFetch(_) if is_null_constant(Some(default)) => "null",
        Node::ExprConstFetch(_) => match written_text(Some(default))
            .trim_start_matches('\\')
            .to_ascii_lowercase()
            .as_str()
        {
            "true" => "true",
            "false" => "false",
            _ => return true,
        },
        _ => return true,
    };
    let written = written_text(Some(property_type)).to_ascii_lowercase();
    let (nullable, written) = match written.strip_prefix('?') {
        Some(inner) => (true, inner.to_string()),
        None => (false, written),
    };
    written.split('|').any(|member| {
        let member = member.trim_start_matches('\\');
        match member {
            "mixed" => true,
            "null" => kind == "null",
            "bool" => kind == "true" || kind == "false",
            "float" => kind == "float" || kind == "int",
            "iterable" => kind == "array",
            "int" | "string" | "array" | "true" | "false" => kind == member,
            // a class or an intersection holds no literal
            _ => false,
        }
    }) || (nullable && kind == "null")
}

/// Rector's MakePropertyPromotionGuard for an untyped property taking a typed
/// parameter.
fn is_legal_promotion(
    parameter: &php_parser::ast::Parameter<'_>,
    property_list: &php_parser::ast::StmtPropertyList<'_>,
    is_final: bool,
    inline_public: bool,
) -> bool {
    let modifiers = slice(&property_list.modifiers);
    let mut is_public = false;
    let mut is_private = false;
    for modifier in modifiers {
        match modifier_keyword(modifier).as_str() {
            "private" => is_private = true,
            "public" | "var" => is_public = true,
            _ => {}
        }
    }
    if !is_private && !is_public {
        is_public = !has_modifier_keyword(modifiers, "protected");
    }
    if (is_final && !is_public) || inline_public || is_private {
        return true;
    }
    parameter.r#type.is_none() || property_list.r#type.is_some()
}

fn has_modifier_keyword(modifiers: &[Node<'_>], keyword: &str) -> bool {
    modifiers.iter().any(|modifier| modifier_keyword(modifier) == keyword)
}

/// The shared type when both are written alike, and the property's when it
/// only differs by the null a parameter accepts.
fn same_or_nullable_type(
    parameter: &php_parser::ast::Parameter<'_>,
    property_list: &php_parser::ast::StmtPropertyList<'_>,
) -> Option<PromotedType> {
    let parameter_type = written_text(parameter.r#type.as_ref());
    let property_type = written_text(property_list.r#type.as_ref());
    if parameter_type == property_type {
        return Some(PromotedType::Parameter);
    }
    if property_type == format!("?{parameter_type}") && is_null_constant(parameter.default_value.as_ref()) {
        return Some(PromotedType::Property);
    }
    if parameter_type == format!("?{property_type}") && parameter.default_value.is_none() {
        return Some(PromotedType::Property);
    }
    None
}

/// The parameter's type for a property only the constructor writes, when the
/// parameter is the narrower of the two.
fn narrowed_type(
    parameter: &php_parser::ast::Parameter<'_>,
    property_list: &php_parser::ast::StmtPropertyList<'_>,
) -> Option<PromotedType> {
    let (parameter_core, core_path, parameter_nullable) = without_null(parameter.r#type.as_ref()?);
    let (property_core, _, property_nullable) = without_null(property_list.r#type.as_ref()?);
    let (parameter_core, property_core) = (parameter_core?, property_core?);

    let parameter_text = written_text(Some(parameter_core));
    let property_text = written_text(Some(property_core));
    if parameter_text != property_text
        && (!is_narrowable_class(&parameter_text) || !is_narrowable_class(&property_text))
    {
        return None;
    }
    if parameter_nullable && !property_nullable && parameter.default_value.is_none() {
        return Some(PromotedType::ParameterCore(core_path));
    }
    if parameter_nullable && !property_nullable {
        return None;
    }
    if is_null_constant(parameter.default_value.as_ref()) && !parameter_nullable {
        return Some(explicitly_nullable(parameter));
    }
    Some(PromotedType::Parameter)
}

/// Splits a `?T`, `null|T` or `T|null` type into T, where T sits (none for a
/// nullable's inner type, else the union member index) and true; any other
/// type comes back as is with false. A union of more members than T and null
/// gives no T.
fn without_null<'t, 'a>(type_node: &'t Node<'a>) -> (Option<&'t Node<'a>>, Option<usize>, bool) {
    match type_node {
        Node::Nullable(nullable) => (nullable.expr.as_ref(), None, true),
        Node::Union(union) => {
            let types = slice(&union.types);
            if types.len() != 2 {
                return (None, None, false);
            }
            for (index, member) in types.iter().enumerate() {
                if written_text(Some(member)).eq_ignore_ascii_case("null") {
                    return (Some(&types[1 - index]), Some(1 - index), true);
                }
            }
            (None, None, false)
        }
        _ => (Some(type_node), None, false),
    }
}

/// Whether a type names a class - not a builtin, `parent` or a union.
fn is_narrowable_class(type_text: &str) -> bool {
    is_class_name(type_text) && !type_text.eq_ignore_ascii_case("parent")
}

/// The parameter's type with a `T $x = null` default's implicit null spelled
/// out as `?T` - or `A|B|null` for a union - and the type as written otherwise.
fn explicitly_nullable(parameter: &php_parser::ast::Parameter<'_>) -> PromotedType {
    if !is_null_constant(parameter.default_value.as_ref()) {
        return PromotedType::Parameter;
    }
    match &parameter.r#type {
        Some(Node::Union(union)) => {
            if slice(&union.types)
                .iter()
                .any(|member| written_text(Some(member)).eq_ignore_ascii_case("null"))
            {
                PromotedType::Parameter
            } else {
                PromotedType::UnionWithNull
            }
        }
        Some(Node::Intersection(_) | Node::Nullable(_)) => PromotedType::Parameter,
        declared => {
            let text = written_text(declared.as_ref()).to_lowercase();
            if text == "mixed" || text == "null" {
                PromotedType::Parameter
            } else {
                PromotedType::NullableParameter
            }
        }
    }
}

/// `T|false` for a `T $x = false` parameter whose single scalar or class type
/// T cannot hold false.
fn with_false(parameter: &php_parser::ast::Parameter<'_>) -> Option<PromotedType> {
    let Some(constant @ Node::ExprConstFetch(_)) = &parameter.default_value else {
        return None;
    };
    if !written_text(Some(constant)).eq_ignore_ascii_case("false") {
        return None;
    }
    let written = written_text(parameter.r#type.as_ref());
    let type_text = written.to_lowercase();
    if !matches!(
        type_text.as_str(),
        "string" | "int" | "float" | "array" | "iterable" | "object"
    ) && (!is_narrowable_class(&written) || BUILTIN_TYPES.contains(&type_text.as_str()))
    {
        return None;
    }
    Some(PromotedType::UnionWithFalse)
}

/// The written text of the type a promotion declares.
fn promoted_text(
    promoted: PromotedType,
    parameter: &php_parser::ast::Parameter<'_>,
    property_list: &php_parser::ast::StmtPropertyList<'_>,
) -> String {
    let parameter_type = || written_text(parameter.r#type.as_ref());
    match promoted {
        PromotedType::Parameter => parameter_type(),
        PromotedType::Property => written_text(property_list.r#type.as_ref()),
        PromotedType::ParameterCore(_) => {
            let core = parameter.r#type.as_ref().and_then(|declared| without_null(declared).0);
            written_text(core)
        }
        PromotedType::NullableParameter => format!("?{}", parameter_type()),
        PromotedType::UnionWithNull => format!("{}|null", parameter_type()),
        PromotedType::UnionWithFalse => format!("{}|false", parameter_type()),
    }
}

/// Whether a property's hooks, if any, can move onto the parameter: every
/// hook body is a single expression or statement, and the parameter declares
/// the property's type as written.
fn promotable_hooks(
    parameter: &php_parser::ast::Parameter<'_>,
    property_list: &php_parser::ast::StmtPropertyList<'_>,
) -> bool {
    let Some(hooks) = &property_list.hooks else {
        return true;
    };
    if property_list.r#type.is_none()
        || written_text(parameter.r#type.as_ref()) != written_text(property_list.r#type.as_ref())
    {
        return false;
    }
    hooks.iter().all(|hook| {
        let Node::PropertyHook(hook) = hook else {
            return false;
        };
        !matches!(&hook.stmt, Some(Node::StmtStmtList(body)) if slice(&body.stmts).len() > 1)
    })
}

/// Whether a type text has a callable member.
fn names_callable(type_text: &str) -> bool {
    type_text
        .to_lowercase()
        .split(['?', '|', '&', '(', ')'])
        .any(|member| member.strip_prefix('\\').unwrap_or(member) == "callable")
}

/// Whether the constructor's assignment is the only write the class makes to
/// a property name: no other write to that name on any object, no write to a
/// computed name, and no used trait.
fn constructor_sole_writer(node: &Node<'_>, class: &StmtClass<'_>) -> impl Fn(&str) -> bool {
    let uses_trait = slice(&class.stmts)
        .iter()
        .any(|statement| matches!(statement, Node::StmtTraitUse(_)));
    let writes = (!uses_trait).then(|| propertywrite::collect(node));
    move |name: &str| {
        writes
            .as_ref()
            .is_some_and(|writes| !writes.computed && writes.counts.get(name) == Some(&1))
    }
}

/// Whether only the class itself can write a property: a private one or
/// `private(set)`, or a protected one in a final class with no parent; with
/// inline_public a public one in such a class counts too.
fn class_scoped_writes(modifiers: &[Node<'_>], is_final_root: bool, inline_public: bool) -> bool {
    let mut write_scope = "public".to_string();
    for modifier in modifiers {
        let keyword = modifier_keyword(modifier);
        if VISIBILITY_KEYWORDS.contains(&keyword.as_str()) && write_scope == "public" {
            write_scope = keyword.clone();
        }
        if let Some(scope) = keyword.strip_suffix("(set)") {
            write_scope = scope.to_string();
        }
    }
    write_scope == "private"
        || (write_scope == "protected" && is_final_root)
        || (write_scope == "public" && is_final_root && inline_public)
}

fn modifier_keyword(modifier: &Node<'_>) -> String {
    let Node::Identifier(identifier) = modifier else {
        return String::new();
    };
    text(identifier.value).to_lowercase().split_whitespace().collect()
}

/// Whether a property declares at most one visibility and one set
/// visibility, at least one of them, optionally with `readonly`.
fn has_promotable_modifiers(modifiers: &[Node<'_>]) -> bool {
    let (mut visibilities, mut set_visibilities, mut readonly) = (0, 0, 0);
    for modifier in modifiers {
        let keyword = modifier_keyword(modifier);
        if VISIBILITY_KEYWORDS.contains(&keyword.as_str()) {
            visibilities += 1;
        } else if keyword
            .strip_suffix("(set)")
            .is_some_and(|scope| VISIBILITY_KEYWORDS.contains(&scope))
        {
            set_visibilities += 1;
        } else if keyword == "readonly" {
            readonly += 1;
        } else {
            return false;
        }
    }
    visibilities <= 1 && set_visibilities <= 1 && visibilities + set_visibilities >= 1 && readonly <= 1
}

/// A token's leading trivia from its first comment on, with the whitespace
/// between and after the comments.
fn leading_comments(carrier: Option<&Token<'_>>) -> std::vec::Vec<(TokenId, String)> {
    let trivia = carrier.and_then(|carrier| carrier.free_floating).unwrap_or_default();
    let Some(first) = trivia
        .iter()
        .position(|each| each.id == TokenId::T_COMMENT || each.id == TokenId::T_DOC_COMMENT)
    else {
        return std::vec::Vec::new();
    };
    trivia[first..]
        .iter()
        .map(|each| (each.id, String::from_utf8_lossy(each.bytes()).into_owned()))
        .collect()
}

/// Drops the `@var` tags a promoted parameter no longer needs from the
/// property's docblocks; a docblock left empty goes along with the whitespace
/// after it. None for a `@var` naming another variable.
fn kept_comments(
    comments: &[(TokenId, String)],
    name: &str,
    native_type: &str,
    has_parameter_tag: bool,
) -> Option<std::vec::Vec<(TokenId, String)>> {
    let mut kept = std::vec::Vec::new();
    let mut skip_whitespace = false;
    for (id, comment) in comments {
        if *id == TokenId::T_WHITESPACE {
            if !skip_whitespace {
                kept.push((*id, comment.clone()));
            }
            continue;
        }
        skip_whitespace = false;
        if *id != TokenId::T_DOC_COMMENT {
            kept.push((*id, comment.clone()));
            continue;
        }
        let text = without_redundant_var_tags(comment, name, native_type, has_parameter_tag)?;
        if text.is_empty() {
            skip_whitespace = true;
            continue;
        }
        kept.push((*id, text));
    }
    if kept.iter().all(|(id, _)| *id == TokenId::T_WHITESPACE) {
        return Some(std::vec::Vec::new());
    }
    Some(kept)
}

/// Matches `@var\s+(\S+)(.*)$` on one line: the tag's type and the rest,
/// and the bracket depth the type leaves open at the line's end.
fn var_tag(line: &str) -> Option<(&str, &str, i32)> {
    let is_space = |character: char| matches!(character, ' ' | '\t' | '\n' | '\x0c' | '\r');
    for (start, _) in line.match_indices("@var") {
        let after = &line[start + 4..];
        let type_start = after.trim_start_matches(is_space);
        if type_start.len() == after.len() || type_start.is_empty() {
            continue;
        }
        return Some(split_type(type_start, 0));
    }
    None
}

/// Splits text at the end of its leading type: the first whitespace outside
/// brackets, so a shape like `array{a: int}` stays whole. Returns the type,
/// the rest and the bracket depth still open when the text ends.
fn split_type(text: &str, mut depth: i32) -> (&str, &str, i32) {
    for (index, character) in text.char_indices() {
        match character {
            '{' | '[' | '(' | '<' => depth += 1,
            '}' | ']' | ')' | '>' => depth -= 1,
            _ if character.is_whitespace() && depth <= 0 => return (&text[..index], &text[index..], 0),
            _ => {}
        }
    }
    (text, "", depth.max(0))
}

/// A `@var` tag of a docblock: its type on one line, as Rector prints it, the
/// text after the type, and the first and last line it spans.
struct VarTag {
    type_text: String,
    rest: String,
    first: usize,
    last: usize,
}

/// The `@var` tags of a docblock's lines, each followed across the lines its
/// type spans while its brackets stay open.
fn var_tags(lines: &[&str]) -> std::vec::Vec<VarTag> {
    let mut tags = std::vec::Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let trimmed = lines[index].trim();
        let Some((tag_type, rest, mut depth)) = var_tag(trimmed.strip_suffix("*/").unwrap_or(trimmed)) else {
            index += 1;
            continue;
        };
        let first = index;
        let mut parts = vec![tag_type];
        let mut rest = rest;
        while depth > 0 && index + 1 < lines.len() {
            index += 1;
            let line = lines[index].trim();
            let line = line.strip_suffix("*/").unwrap_or(line).trim_end();
            let line = line.strip_prefix('*').unwrap_or(line).trim();
            let (part, after, open) = split_type(line, depth);
            parts.push(part);
            rest = after;
            depth = open;
        }
        tags.push(VarTag {
            type_text: one_line_type(&parts),
            rest: rest.to_string(),
            first,
            last: index,
        });
        index += 1;
    }
    tags
}

/// Joins the lines of a type spanning several, the way Rector prints it:
/// `array{a: int, b: string}`, without a trailing comma.
fn one_line_type(parts: &[&str]) -> String {
    let mut joined = String::new();
    for part in parts.iter().map(|part| part.trim()).filter(|part| !part.is_empty()) {
        if part.starts_with(['}', ']', ')', '>']) {
            if joined.ends_with(',') {
                joined.pop();
            }
        } else if !joined.is_empty() && !joined.ends_with(['{', '[', '(', '<']) {
            joined.push(' ');
        }
        joined.push_str(part);
    }
    joined
}

/// A docblock without the `@var` lines a promoted parameter no longer needs,
/// or "" when nothing else is left in it.
fn without_redundant_var_tags(
    docblock: &str,
    name: &str,
    native_type: &str,
    has_parameter_tag: bool,
) -> Option<String> {
    let lines: std::vec::Vec<&str> = docblock.split('\n').collect();
    let mut dropped = vec![false; lines.len()];
    for tag in var_tags(&lines) {
        let (first, last) = (lines[tag.first].trim(), lines[tag.last].trim());
        // only whole tag lines can go; one sharing a line with the
        // docblock's opening or closing stays
        let own_lines = first.starts_with('*') && !first.contains("*/") && !last.contains("*/");
        if !own_lines && lines.len() > 1 {
            continue;
        }

        let mut description = tag.rest.trim();
        if let Some(variable) = description.strip_prefix('$') {
            if variable.split_whitespace().next() != Some(name) {
                return None;
            }
            description = variable.strip_prefix(name).unwrap_or(variable).trim();
        }

        let tag_type = tag.type_text.as_str();
        let redundant = has_parameter_tag || (same_type(tag_type, native_type) && description.is_empty());
        // a bare class @var narrower than the native type is what a reader
        // relies on, and Rector leaves such a property alone too
        if !redundant && description.is_empty() && is_class_name(tag_type) {
            return None;
        }
        if !redundant {
            continue;
        }
        // a one-line docblock holds nothing but the tag
        if lines.len() == 1 {
            return Some(String::new());
        }
        dropped[tag.first..=tag.last].fill(true);
    }
    let mut kept: std::vec::Vec<&str> = lines
        .iter()
        .zip(&dropped)
        .filter(|(_, dropped)| !**dropped)
        .map(|(line, _)| *line)
        .collect();
    // a blank line that separated the dropped tag goes along
    while dropped.contains(&true) && kept.len() > 2 && kept[kept.len() - 2].trim() == "*" {
        kept.remove(kept.len() - 2);
    }
    let has_content = kept
        .iter()
        .any(|line| !line.trim().trim_matches(['/', '*']).trim().is_empty());
    Some(if has_content { kept.join("\n") } else { String::new() })
}

/// Whether two type texts name the same type, `?int` and `int|null` alike.
fn same_type(left: &str, right: &str) -> bool {
    let members = |type_text: &str| {
        let (inner, nullable) = match type_text.strip_prefix('?') {
            Some(inner) => (inner, true),
            None => (type_text, false),
        };
        let mut members: std::vec::Vec<String> = inner
            .split('|')
            .map(|member| member.trim().trim_start_matches('\\').to_lowercase())
            .chain(nullable.then(|| "null".to_string()))
            .collect();
        members.sort();
        members.dedup();
        members
    };
    members(left) == members(right)
}

/// Whether no parameter carries a comment on the signature's line, which the
/// layout would have to place.
fn can_lay_out(constructor: &StmtClassMethod<'_>) -> bool {
    slice(&constructor.params).iter().all(|parameter| {
        let leading = leading_token(parameter);
        if token_comments(leading).is_empty() {
            return true;
        }
        leading
            .and_then(|token| token.free_floating)
            .and_then(<[_]>::first)
            .is_some_and(|first| first.id == TokenId::T_WHITESPACE && first.bytes().contains(&b'\n'))
    })
}

/// Reprints the constructor signature the way Rector's printer does: each
/// parameter on its own line one level deeper than the constructor, with a
/// trailing comma. The opening brace follows the closing parenthesis, as PSR-12 asks for.
fn lay_out_parameters<'a>(
    arena: &'a Arena,
    constructor: &mut StmtClassMethod<'a>,
    constructor_indent: &str,
    indent_unit: &str,
) {
    let line = format!("\n{constructor_indent}{indent_unit}");
    let count = slice(&constructor.params).len();
    for parameter in constructor.params.iter_mut().flatten() {
        let trivia = leading_token(parameter)
            .and_then(|token| token.free_floating)
            .unwrap_or_default();
        let rest = match trivia.first() {
            Some(first) if first.id == TokenId::T_WHITESPACE => &trivia[1..],
            _ => trivia,
        };
        let mut rewritten = tokens::whitespace(arena, &line).unwrap_or_default().to_vec();
        rewritten.extend_from_slice(rest);
        set_leading_trivia(arena, parameter, Some(arena.alloc_slice_copy(&rewritten)));
    }

    if count > 0 {
        let separators = constructor.separator_tkns.get_or_insert_with(|| Vec::new_in(arena));
        separators.truncate(count);
        for separator in separators.iter_mut() {
            if token_comments(Some(separator)).is_empty() {
                *separator = tokens::with_trivia(arena, separator, None);
            }
        }
        // a comment after the last parameter would part it from an added comma
        let commas = if token_comments(constructor.close_parenthesis_tkn).is_empty() {
            count
        } else {
            count - 1
        };
        while separators.len() < commas {
            separators.push(tokens::char_token(arena, b','));
        }
    }
    if let Some(close) = constructor.close_parenthesis_tkn {
        let trivia = close.free_floating.unwrap_or_default();
        let kept = trivia
            .iter()
            .rposition(|each| each.id != TokenId::T_WHITESPACE)
            .map_or(0, |last| last + 1);
        let mut rewritten = trivia[..kept].to_vec();
        let ends_line = rewritten.last().is_some_and(|comment| comment.bytes().ends_with(b"\n"));
        let line = format!("{}{constructor_indent}", if ends_line { "" } else { "\n" });
        rewritten.extend_from_slice(tokens::whitespace(arena, &line).unwrap_or_default());
        constructor.close_parenthesis_tkn = Some(tokens::with_trivia(
            arena,
            close,
            Some(arena.alloc_slice_copy(&rewritten)),
        ));
    }
    if let Some(Node::StmtStmtList(body)) = &mut constructor.stmt
        && let Some(open) = body.open_curly_bracket_tkn
    {
        body.open_curly_bracket_tkn = Some(tokens::with_trivia(arena, open, tokens::whitespace(arena, " ")));
    }
}

/// Moves a property's comments, attributes and modifiers onto its parameter,
/// which takes the promoted type. The parameter keeps its own leading
/// whitespace; the moved lines are reindented to the parameter's level.
fn promote_parameter<'a>(
    arena: &'a Arena,
    parameter_node: &mut Node<'a>,
    promotion: &Promotion,
    mut property_list_node: Node<'a>,
    property_indent: &str,
) {
    let parameter_whitespace = leading_token(parameter_node)
        .and_then(|token| token.free_floating)
        .unwrap_or_default();
    let parameter_indent = indentation(parameter_node);
    let Node::Parameter(parameter) = parameter_node else {
        return;
    };
    let Node::StmtPropertyList(property_list) = &mut property_list_node else {
        return;
    };

    let was_untyped = parameter.r#type.is_none();
    if promotion.promoted_type != PromotedType::Parameter
        && let Some(promoted) = promoted_type_node(arena, promotion.promoted_type, &mut parameter.r#type, property_list)
    {
        parameter.r#type = Some(promoted);
    }
    // a type put in front of an untyped parameter takes over the leading trivia of its name
    if was_untyped && let (Some(typed), Some(var)) = (&mut parameter.r#type, &mut parameter.var) {
        let trivia = leading_token(var).and_then(|token| token.free_floating);
        set_leading_trivia(arena, typed, trivia);
        set_leading_trivia(arena, var, tokens::whitespace(arena, " "));
    }

    let mut attr_groups = property_list.attr_groups.take();
    let mut modifiers = property_list.modifiers.take();
    // the hooks, all that is left to move
    reindent(arena, &mut property_list_node, property_indent, &parameter_indent);
    let Node::StmtPropertyList(property_list) = &mut property_list_node else {
        return;
    };
    // the property's leading trivia is rebuilt below, so the reindent skips it
    let first = match attr_groups.as_mut().and_then(|groups| groups.first_mut()) {
        Some(first) => Some(first),
        None => modifiers.as_mut().and_then(|modifiers| modifiers.first_mut()),
    };
    if let Some(first) = first {
        set_leading_trivia(arena, first, None);
    }
    for moved in attr_groups.iter_mut().flatten().chain(modifiers.iter_mut().flatten()) {
        reindent(arena, moved, property_indent, &parameter_indent);
    }

    let typed = if parameter.r#type.is_some() {
        &mut parameter.r#type
    } else {
        &mut parameter.var
    };
    let type_trivia = typed
        .as_ref()
        .and_then(leading_token)
        .and_then(|token| token.free_floating);
    if let Some(typed) = typed {
        set_leading_trivia(arena, typed, tokens::whitespace(arena, " "));
    }

    let has_own_attributes = !slice(&parameter.attr_groups).is_empty();
    if has_own_attributes {
        // the modifiers go between the parameter's own attributes and its type
        if let Some(first) = modifiers.as_mut().and_then(|modifiers| modifiers.first_mut()) {
            set_leading_trivia(arena, first, type_trivia);
        }
        parameter.modifiers = modifiers;
    } else {
        parameter.attr_groups = attr_groups;
        parameter.modifiers = modifiers;
    }
    if !has_own_attributes || !promotion.comment_texts.is_empty() {
        let comments = reindented_comments(arena, &promotion.comment_texts, property_indent, &parameter_indent);
        let mut trivia = parameter_whitespace.to_vec();
        trivia.extend(comments);
        let trivia: &'a [Token<'a>] = arena.alloc_slice_copy(&trivia);
        set_leading_trivia(arena, parameter_node, (!trivia.is_empty()).then_some(trivia));
        let Node::Parameter(parameter) = parameter_node else {
            return;
        };
        move_hooks(parameter, property_list);
        return;
    }
    move_hooks(parameter, property_list);
}

fn move_hooks<'a>(
    parameter: &mut php_parser::ast::Parameter<'a>,
    property_list: &mut php_parser::ast::StmtPropertyList<'a>,
) {
    if property_list.hooks.is_some() {
        parameter.open_curly_bracket_tkn = property_list.open_curly_bracket_tkn;
        parameter.hooks = property_list.hooks.take();
        parameter.close_curly_bracket_tkn = property_list.close_curly_bracket_tkn;
    }
}

/// The comment trivia, moved from the property's indentation to the
/// parameter's.
fn reindented_comments<'a>(
    arena: &'a Arena,
    comments: &[(TokenId, String)],
    from_indent: &str,
    to_indent: &str,
) -> std::vec::Vec<Token<'a>> {
    if comments.is_empty() {
        return std::vec::Vec::new();
    }
    let trivia: std::vec::Vec<Token<'a>> = comments
        .iter()
        .map(|(id, value)| *tokens::token(arena, *id, value))
        .collect();
    let carrier = tokens::with_trivia(
        arena,
        tokens::token(arena, TokenId::T_STRING, ""),
        Some(arena.alloc_slice_copy(&trivia)),
    );
    let mut holder = Identifier {
        identifier_tkn: Some(carrier),
        ..Default::default()
    }
    .node(arena);
    reindent(arena, &mut holder, from_indent, to_indent);
    leading_token(&holder)
        .and_then(|token| token.free_floating)
        .unwrap_or_default()
        .to_vec()
}

/// Builds the promoted type node out of the parameter's type or the
/// property's, its leading trivia taken from the parameter's type; a type
/// derived from the parameter's has its class names fully qualified.
fn promoted_type_node<'a>(
    arena: &'a Arena,
    promoted: PromotedType,
    parameter_type: &mut Option<Node<'a>>,
    property_list: &mut php_parser::ast::StmtPropertyList<'a>,
) -> Option<Node<'a>> {
    let previous = parameter_type
        .as_ref()
        .and_then(leading_token)
        .and_then(|token| token.free_floating);
    let mut node = match promoted {
        PromotedType::Parameter => return None,
        PromotedType::Property => property_list.r#type.take()?,
        PromotedType::ParameterCore(path) => {
            let mut declared = parameter_type.take()?;
            let core = match (&mut declared, path) {
                (Node::Nullable(nullable), _) => nullable.expr.take()?,
                (Node::Union(union), Some(index)) => {
                    let types = union.types.as_mut()?;
                    if index >= types.len() {
                        return None;
                    }
                    types.remove(index)
                }
                _ => return None,
            };
            fully_qualified_type(arena, core)
        }
        PromotedType::NullableParameter => {
            let inner = parameter_type.take()?;
            let mut inner = fully_qualified_type(arena, inner);
            // the `?` leads now, a rebuilt name keeps the old token's trivia
            set_leading_trivia(arena, &mut inner, None);
            Nullable {
                question_tkn: Some(tokens::char_token(arena, b'?')),
                expr: Some(inner),
                ..Default::default()
            }
            .node(arena)
        }
        PromotedType::UnionWithNull => {
            let Node::Union(union) = parameter_type.take()? else {
                return None;
            };
            let mut types = Vec::new_in(arena);
            for member in union.types.take().into_iter().flatten() {
                types.push(fully_qualified_type(arena, member));
            }
            types.push(identifier_node(arena, "null"));
            let mut separators = Vec::new_in(arena);
            separators.extend(union.separator_tkns.take().into_iter().flatten());
            separators.push(tokens::char_token(arena, b'|'));
            Union {
                types: Some(types),
                separator_tkns: Some(separators),
                ..Default::default()
            }
            .node(arena)
        }
        PromotedType::UnionWithFalse => {
            let mut types = Vec::new_in(arena);
            types.push(fully_qualified_type(arena, parameter_type.take()?));
            types.push(identifier_node(arena, "false"));
            let mut separators = Vec::new_in(arena);
            separators.push(tokens::char_token(arena, b'|'));
            Union {
                types: Some(types),
                separator_tkns: Some(separators),
                ..Default::default()
            }
            .node(arena)
        }
    };
    set_leading_trivia(arena, &mut node, previous);
    Some(node)
}

fn identifier_node<'a>(arena: &'a Arena, value: &str) -> Node<'a> {
    rustor_base::rule::internal::nodeutil::identifier(arena, TokenId::T_STRING, value)
}

/// Spells the class name of a type the rule derived fully qualified, the way
/// Rector prints a type it rebuilt rather than kept.
fn fully_qualified_type<'a>(arena: &'a Arena, mut type_node: Node<'a>) -> Node<'a> {
    match &mut type_node {
        Node::Nullable(nullable) => {
            if let Some(inner) = nullable.expr.take() {
                nullable.expr = Some(fully_qualified_type(arena, inner));
            }
            return type_node;
        }
        Node::Union(union) => {
            if let Some(types) = union.types.as_mut() {
                let members = std::mem::replace(types, Vec::new_in(arena));
                for member in members {
                    types.push(fully_qualified_type(arena, member));
                }
            }
            return type_node;
        }
        Node::Name(_) | Node::NameRelative(_) => {}
        _ => return type_node,
    }
    let Some(name) = resolved_name(&type_node) else {
        return type_node;
    };
    if !is_narrowable_class(&written_text(Some(&type_node)))
        || matches!(name.to_lowercase().as_str(), "self" | "static")
    {
        return type_node;
    }
    let trivia = leading_token(&type_node).and_then(|token| token.free_floating);
    fully_qualified_name(arena, name, trivia)
}

/// Matches `^\\?[A-Za-z_][A-Za-z0-9_]*(\\[A-Za-z_][A-Za-z0-9_]*)*$` outside the
/// builtin type keywords.
fn is_class_name(type_text: &str) -> bool {
    let name = type_text.strip_prefix('\\').unwrap_or(type_text);
    let valid = name.split('\\').all(|segment| {
        let bytes = segment.as_bytes();
        bytes
            .first()
            .is_some_and(|first| first.is_ascii_alphabetic() || *first == b'_')
            && bytes.iter().all(|byte| is_word_byte(*byte))
    });
    valid && !BUILTIN_TYPES.contains(&type_text.to_lowercase().as_str())
}

/// Whether the text holds `@` and one of the prefixes, then the word, ending
/// at a word boundary.
fn has_tag(text: &str, prefixes: &[&str], word: &str) -> bool {
    text.match_indices('@').any(|(at, _)| {
        let rest = &text[at + 1..];
        prefixes.iter().any(|prefix| {
            rest.strip_prefix(prefix)
                .and_then(|rest| rest.strip_prefix(word))
                .is_some_and(|after| !after.bytes().next().is_some_and(is_word_byte))
        })
    })
}

/// Whether a class is mapped as a Doctrine entity, by annotation or attribute.
fn is_doctrine_entity(node: &Node<'_>, class: &StmtClass<'_>) -> bool {
    if has_tag(&token_comments(leading_token(node)), &["", "ORM\\"], "Entity") {
        return true;
    }
    has_attribute_ending_with(slice(&class.attr_groups), "Entity")
}

/// Whether a property carries a JMS serializer type.
fn has_serializer_type(property_list_node: &Node<'_>) -> bool {
    if has_tag(
        &token_comments(leading_token(property_list_node)),
        &["JMS\\", "Serializer\\"],
        "Type",
    ) {
        return true;
    }
    let Node::StmtPropertyList(property_list) = property_list_node else {
        return false;
    };
    has_attribute_ending_with(slice(&property_list.attr_groups), "JMS\\Type")
}

/// Whether the single property in a list declares a default value.
fn has_default(property_list: &php_parser::ast::StmtPropertyList<'_>) -> bool {
    matches!(slice(&property_list.props), [Node::StmtProperty(property)] if property.expr.is_some())
}

/// Whether the single property in a list declares a default value other than null.
fn has_non_null_default(property_list: &php_parser::ast::StmtPropertyList<'_>) -> bool {
    matches!(slice(&property_list.props), [Node::StmtProperty(property)]
        if property.expr.is_some() && !is_null_constant(property.expr.as_ref()))
}

/// Unserialization skips the constructor, so a property left out by
/// `__sleep()` or `__unserialize()` keeps only its default.
fn restores_without_constructor(class_statements: &[Node<'_>]) -> bool {
    class_statements.iter().any(|statement| {
        let Node::StmtClassMethod(method) = statement else {
            return false;
        };
        identifier_name(method.name.as_ref())
            .is_some_and(|name| name.eq_ignore_ascii_case("__sleep") || name.eq_ignore_ascii_case("__unserialize"))
    })
}

fn has_attribute_ending_with(attribute_groups: &[Node<'_>], suffix: &str) -> bool {
    attribute_groups.iter().any(|group| {
        let Node::AttributeGroup(group) = group else {
            return false;
        };
        slice(&group.attrs).iter().any(|attribute| {
            let Node::Attribute(attribute) = attribute else {
                return false;
            };
            let name = written_text(attribute.name.as_ref());
            name == suffix || name.ends_with(&format!("\\{suffix}"))
        })
    })
}

fn has_class_modifier(class: &StmtClass<'_>, name: &str) -> bool {
    slice(&class.modifiers)
        .iter()
        .any(|modifier| matches!(modifier, Node::Identifier(identifier) if text(identifier.value).eq_ignore_ascii_case(name)))
}

/// A node printed as written, without whitespace, so `A|B` and `A&B` or
/// `Foo\Bar` and `FooBar` stay apart.
fn written_text(node: Option<&Node<'_>>) -> String {
    let Some(node) = node else {
        return String::new();
    };
    let mut printer = Printer::new(std::vec::Vec::new()).with_state(PrinterState::Php);
    if printer.print(node).is_err() {
        return String::new();
    }
    String::from_utf8_lossy(&printer.into_inner())
        .split_whitespace()
        .collect()
}

fn is_null_constant(node: Option<&Node<'_>>) -> bool {
    matches!(node, Some(constant @ Node::ExprConstFetch(_)) if token_text(constant).eq_ignore_ascii_case("null"))
}

/// Each plain parameter variable name, mapped to the parameter's index.
fn parameters_by_name(params: &[Node<'_>]) -> HashMap<String, usize> {
    let mut by_name = HashMap::new();
    for (index, parameter) in params.iter().enumerate() {
        if let Node::Parameter(parameter) = parameter
            && let Some(name) = variable_name(parameter.var.as_ref())
        {
            by_name.insert(name, index);
        }
    }
    by_name
}

/// Each property name declared alone in a class body, mapped to the index of
/// the list declaring it.
fn property_lists_by_name(statements: &[Node<'_>]) -> HashMap<String, usize> {
    let mut by_name = HashMap::new();
    for (index, statement) in statements.iter().enumerate() {
        let Node::StmtPropertyList(property_list) = statement else {
            continue;
        };
        let [Node::StmtProperty(property)] = slice(&property_list.props) else {
            continue;
        };
        if let Some(name) = variable_name(property.var.as_ref()) {
            by_name.insert(name, index);
        }
    }
    by_name
}

/// A variable's name without its `$` sigil.
fn variable_name(node: Option<&Node<'_>>) -> Option<String> {
    let Some(Node::ExprVariable(variable)) = node else {
        return None;
    };
    let name = identifier_name(variable.name.as_ref())?;
    Some(name.strip_prefix('$').unwrap_or(name).to_string())
}

fn node_id(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn promotes_a_single_property() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class Repository
{
    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#,
            r#"<?php
class Repository
{
    public function __construct(
        private string $name,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn skips_a_default_in_a_non_final_class() {
        let source = r#"<?php
class SkipDefaultInNonFinalClass
{
    protected $prefix = '';

    public function __construct($prefix = '')
    {
        $this->prefix = $prefix;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn promotes_a_default_in_a_final_class() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
final class DefaultInFinalClass
{
    protected $prefix = '';

    public function __construct($prefix = '')
    {
        $this->prefix = $prefix;
    }
}"#,
            r#"<?php
final class DefaultInFinalClass
{
    public function __construct(
        protected $prefix = '',
    ) {
    }
}"#,
        );
    }

    #[test]
    fn promotes_in_an_anonymous_class() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class Factory
{
    public function create(bool $ok): object
    {
        return new class ($ok) {
            private bool $ok;

            public function __construct(bool $ok)
            {
                $this->ok = $ok;
            }
        };
    }
}"#,
            r#"<?php
class Factory
{
    public function create(bool $ok): object
    {
        return new class ($ok) {
            public function __construct(
                private bool $ok,
            ) {
            }
        };
    }
}"#,
        );
    }

    #[test]
    fn promotes_several_properties() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class Repository
{
    private string $name;

    protected int $limit;

    public function __construct(string $name, int $limit)
    {
        $this->name = $name;
        $this->limit = $limit;
    }
}"#,
            r#"<?php
class Repository
{
    public function __construct(
        private string $name,
        protected int $limit,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn drops_the_blank_line_left_in_the_emptied_body() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class Repository
{
    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;

    }
}"#,
            r#"<?php
class Repository
{
    public function __construct(
        private string $name,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_comment_left_before_the_closing_brace() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class Repository
{
    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
        // name is set
    }
}"#,
            r#"<?php
class Repository
{
    public function __construct(
        private string $name,
    ) {
        // name is set
    }
}"#,
        );
    }

    #[test]
    fn promotes_a_multiline_signature_with_a_trailing_comma() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class Repository
{
    private string $name;

    public function __construct(
        string $name
    ) {
        $this->name = $name;
    }
}"#,
            r#"<?php
class Repository
{
    public function __construct(
        private string $name,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_method_declared_after_the_constructor() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class Repository
{
    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }

    public function getName(): string
    {
        return $this->name;
    }
}"#,
            r#"<?php
class Repository
{
    public function __construct(
        private string $name,
    ) {
    }

    public function getName(): string
    {
        return $this->name;
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_property_the_constructor_never_assigns() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class Repository
{
    private array $cache = [];

    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#,
            r#"<?php
class Repository
{
    private array $cache = [];

    public function __construct(
        private string $name,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn skips_a_property_kept_between_promoted_ones() {
        let source = r#"<?php
class Repository
{
    private string $name;

    private array $cache = [];

    private int $limit;

    public function __construct(string $name, int $limit)
    {
        $this->name = $name;
        $this->limit = $limit;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn skips_parameters_in_other_order_than_properties() {
        let source = r#"<?php
class Repository
{
    private string $name;

    private int $limit;

    public function __construct(int $limit, string $name)
    {
        $this->name = $name;
        $this->limit = $limit;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn promotes_properties_declared_after_static_ones() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class Repository
{
    private string $name;

    private static array $instances = [];

    private int $limit;

    public function __construct(string $name, int $limit)
    {
        $this->name = $name;
        $this->limit = $limit;
    }
}"#,
            r#"<?php
class Repository
{
    private static array $instances = [];

    public function __construct(
        private string $name,
        private int $limit,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn promotes_an_untyped_parameter_into_an_untyped_property() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class Repository
{
    private $name;

    public function __construct($name)
    {
        $this->name = $name;
    }
}"#,
            r#"<?php
class Repository
{
    public function __construct(
        private $name,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn moves_the_var_of_an_untyped_property_onto_the_constructor_as_param() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class Repository
{
    /**
     * @var string
     * @Id
     */
    public $name;

    public function __construct($name)
    {
        $this->name = $name;
    }
}"#,
            r#"<?php
class Repository
{
    /**
     * @param string $name
     */
    public function __construct(
        /**
         * @Id
         */
        public $name,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn adds_the_moved_param_to_an_existing_constructor_docblock() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class Repository
{
    /** @var int[] */
    private $ids;

    /**
     * Builds it.
     */
    public function __construct($ids)
    {
        $this->ids = $ids;
    }
}"#,
            r#"<?php
class Repository
{
    /**
     * Builds it.
     * @param int[] $ids
     */
    public function __construct(
        private $ids,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn types_an_untyped_parameter_by_its_typed_property() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class Repository
{
    private string $name;

    public function __construct($name)
    {
        $this->name = $name;
    }
}"#,
            r#"<?php
class Repository
{
    public function __construct(
        private string $name,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn leaves_an_untyped_parameter_untouched_for_a_callable_var() {
        let source = r#"<?php
final class Repository
{
    /** @var callable|null */
    public $callback;

    public function __construct($callback = null)
    {
        $this->callback = $callback;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn leaves_a_mismatched_type_untouched() {
        let source = r#"<?php
class Repository
{
    private string $name;

    public function __construct(int $name)
    {
        $this->name = $name;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn promotes_after_a_parent_constructor_call() {
        let source = r#"<?php
class FormulaException extends Exception
{
    protected ?int $position;
    protected string $errorType;

    public function __construct(string $message, ?int $position = null, string $type = 'error')
    {
        parent::__construct($message);
        $this->position = $position;
        $this->errorType = $type;
    }
}"#;
        let expected = r#"<?php
class FormulaException extends Exception
{
    public function __construct(string $message, protected ?int $position = null, protected string $errorType = 'error')
    {
        parent::__construct($message);
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, expected);
    }

    #[test]
    fn leaves_a_parameter_the_parent_call_reads_untouched() {
        let source = r#"<?php
class FormulaException extends Exception
{
    private string $name;

    public function __construct(string $name)
    {
        parent::__construct($name);
        $this->name = $name;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn leaves_a_property_the_parent_declares_untouched() {
        let source = r#"<?php
class Base
{
    protected string $name;

    public function __construct()
    {
        $this->name = 'base';
    }
}

class Child extends Base
{
    protected string $name;

    public function __construct(string $name)
    {
        parent::__construct();
        $this->name = $name;
    }
}"#;
        let mut collector = Collector::new();
        rustor_base::testing::with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &ConstructorPropertyPromotion::with_collector(None, Arc::new(collector)),
            source,
            source,
        );
    }

    #[test]
    fn leaves_a_property_of_an_invokable_type_untouched() {
        let head = r#"<?php

namespace App;

interface Invokable
{
    public function __invoke();
}

interface Rule extends Invokable
{
}

final class Rules
{
    /**
     * @var Rule|string
     */
    private $rule;

    private Invokable $handler;
"#;
        let source = format!(
            r#"{head}
    /**
     * @var \Closure|string
     */
    private $fallback;

    public function __construct($rule, Invokable $handler, $fallback)
    {{
        $this->rule = $rule;
        $this->handler = $handler;
        $this->fallback = $fallback;
    }}
}}
"#
        );
        let expected = format!(
            r#"{head}
    /**
     * @param \Closure|string $fallback
     */
    public function __construct($rule, Invokable $handler, private $fallback)
    {{
        $this->rule = $rule;
        $this->handler = $handler;
    }}
}}
"#
        );
        let mut collector = Collector::new();
        rustor_base::testing::with_root(&source, |_, root| collector.collect(root));
        assert_rule(
            &ConstructorPropertyPromotion::with_collector(None, Arc::new(collector)),
            &source,
            &expected,
        );
    }

    #[test]
    fn leaves_a_constructor_with_another_statement_untouched() {
        let source = r#"<?php
class Repository
{
    private string $name;

    public function __construct(string $name)
    {
        parent::__construct();
        $this->name = $name;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn leaves_a_computed_assignment_untouched() {
        let source = r#"<?php
class Repository
{
    private string $name;

    public function __construct(string $name)
    {
        $this->name = strtolower($name);
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn leaves_a_parameter_changed_after_the_assign_untouched() {
        let source = r#"<?php
final class SkipParamChangedAfterAssign
{
    private string $slug;

    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;

        $name = strtolower($name);
        $this->slug = str_replace(' ', '-', $name);
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn leaves_a_parameter_changed_by_reference_after_the_assign_untouched() {
        let source = r#"<?php
final class SkipParamChangedByRef
{
    private int $lowest;

    private array $prices;

    public function __construct(array $prices)
    {
        $this->prices = $prices;

        sort($prices);
        $this->lowest = $prices[0];
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn leaves_a_parameter_incremented_after_the_assign_untouched() {
        let source = r#"<?php
final class SkipParamIncremented
{
    private int $next;

    private int $page;

    public function __construct(int $page)
    {
        $this->page = $page;

        ++$page;
        $this->next = $page;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn leaves_a_parameter_changed_in_a_loop_after_the_assign_untouched() {
        let source = r#"<?php
final class SkipParamChangedInLoop
{
    private array $names = [];

    private array $items;

    public function __construct(array $items)
    {
        $this->items = $items;

        while ($items !== []) {
            [$this->names[], $items['rest']] = ['name', null];
            unset($items['rest']);
        }
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn leaves_a_parameter_changed_by_a_named_reference_argument_untouched() {
        let source = r#"<?php
final class SkipParamChangedByNamedRefArg
{
    private array $matches;

    public function __construct(array $matches, string $subject)
    {
        $this->matches = $matches;

        preg_match(matches: $matches, pattern: '#a#', subject: $subject);
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn leaves_a_parameter_changed_by_a_variadic_reference_argument_untouched() {
        let source = r#"<?php
final class SkipParamChangedByVariadicRefArg
{
    private string $city;

    public function __construct(string $city, string $address)
    {
        $this->city = $city;

        sscanf($address, '%d %s %s', $number, $street, $city);
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn leaves_a_by_reference_parameter_untouched() {
        let source = r#"<?php
final class SkipByRefParam
{
    private array $data;

    public function __construct(array &$data)
    {
        $this->data = $data;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn renames_the_parameter_to_the_property_as_rector_does() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class Repository
{
    private string $name;

    public function __construct(string $value)
    {
        $this->name = $value;
    }
}"#,
            r#"<?php
class Repository
{
    public function __construct(
        private string $name,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_static_property_untouched() {
        let source = r#"<?php
class Repository
{
    private static string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn keeps_a_private_property_default_in_a_non_final_class() {
        let source = r#"<?php
class Repository
{
    private string $name = 'anonymous';

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn moves_a_one_line_var_to_the_param_tag() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class Repository
{
    /** @var non-empty-string */
    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#,
            r#"<?php
class Repository
{
    /**
     * @param non-empty-string $name
     */
    public function __construct(
        private string $name,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn drops_a_var_tag_the_constructor_param_already_states() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class Repository
{
    /**
     * @var list<string>
     * @Assert\NotBlank()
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
            r#"<?php
class Repository
{
    /**
     * @param list<string> $names
     */
    public function __construct(
        /**
         * @Assert\NotBlank()
         */
        private array $names,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn drops_a_var_tag_that_restates_the_native_type() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class Repository
{
    /**
     * @var string
     */
    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#,
            r#"<?php
class Repository
{
    public function __construct(
        private string $name,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_var_tag_naming_another_variable_untouched() {
        let source = r#"<?php
class Repository
{
    /** @var string $other */
    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn keeps_the_parameters_on_their_lines_when_already_multiline() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class Repository
{
    /** The repository name */
    private string $name;

    public function __construct(
        string $name,
        int $limit
    ) {
        $this->name = $name;
    }
}"#,
            r#"<?php
class Repository
{
    public function __construct(
        /** The repository name */
        private string $name,
        int $limit,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_union_parameter_untouched_when_the_property_is_an_intersection() {
        let source = r#"<?php
class Repository
{
    private Countable&Traversable $items;

    public function __construct(Countable|Traversable $items)
    {
        $this->items = $items;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn leaves_a_property_whose_var_narrows_it_to_a_class_untouched() {
        let source = r#"<?php
class Repository
{
    /** @var FileCache */
    private Cache $cache;

    public function __construct(Cache $cache)
    {
        $this->cache = $cache;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn promotes_a_doctrine_entity_property_keeping_its_type() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
#[ORM\Entity]
class Article
{
    private string $content;

    public function __construct(string $content)
    {
        $this->content = $content;
    }
}"#,
            r#"<?php
#[ORM\Entity]
class Article
{
    public function __construct(
        private string $content,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_doctrine_entity_property_untouched_when_promotion_would_change_its_type() {
        let source = r#"<?php
#[ORM\Entity]
final class Article
{
    private ?string $content;

    public function __construct(string $content)
    {
        $this->content = $content;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn leaves_a_property_with_a_jms_serializer_type_untouched() {
        let source = r#"<?php
class Article
{
    #[JMS\Type('string')]
    private string $content;

    public function __construct(string $content)
    {
        $this->content = $content;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn promotes_a_readonly_property() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class Repository
{
    private readonly string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#,
            r#"<?php
class Repository
{
    public function __construct(
        private readonly string $name,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn takes_the_nullable_property_type_for_an_implicitly_nullable_parameter() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class Repository
{
    private ?string $name;

    public function __construct(string $name = null)
    {
        $this->name = $name;
    }
}"#,
            r#"<?php
class Repository
{
    public function __construct(
        private ?string $name = null,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn takes_the_non_nullable_property_type_for_a_nullable_parameter_without_default() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class Repository
{
    private object $entity;

    public function __construct(?object $entity)
    {
        $this->entity = $entity;
    }
}"#,
            r#"<?php
class Repository
{
    public function __construct(
        private object $entity,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_nullable_parameter_defaulting_to_null_untouched_when_the_property_is_not_nullable() {
        let source = r#"<?php
class Repository
{
    private object $entity;

    public function __construct(?object $entity = null)
    {
        $this->entity = $entity;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn narrows_a_nullable_property_only_the_constructor_writes() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class Repository
{
    private ?string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#,
            r#"<?php
class Repository
{
    public function __construct(
        private string $name,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn narrows_a_private_set_property_only_the_constructor_writes() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
final class Repository
{
    private(set) ?object $entity;

    public function __construct(object $entity)
    {
        $this->entity = $entity;
    }
}"#,
            r#"<?php
final class Repository
{
    public function __construct(
        private(set) object $entity,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_nullable_property_untouched_when_another_method_writes_it() {
        let source = r#"<?php
class Repository
{
    private ?string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }

    public function clear(): void
    {
        $this->name = null;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn leaves_a_nullable_property_untouched_when_another_object_of_the_class_writes_it() {
        let source = r#"<?php
class Repository
{
    private ?string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }

    public function reset(self $other): void
    {
        $other->name = null;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn leaves_a_nullable_property_untouched_when_a_computed_name_is_written() {
        let source = r#"<?php
class Repository
{
    private ?string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }

    public function set(string $property): void
    {
        $this->$property = null;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn leaves_a_nullable_property_untouched_in_a_class_using_a_trait() {
        let source = r#"<?php
class Repository
{
    use ClearsName;

    private ?string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn leaves_a_protected_nullable_property_untouched_in_a_non_final_class() {
        let source = r#"<?php
class Repository
{
    protected ?string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn narrows_an_interface_property_to_the_implementation_the_constructor_takes() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class Repository
{
    private Storage $storage;

    public function __construct(FileStorage $storage)
    {
        $this->storage = $storage;
    }
}"#,
            r#"<?php
class Repository
{
    public function __construct(
        private FileStorage $storage,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn narrows_to_the_implementation_and_drops_a_null_the_property_rejected() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class Repository
{
    private Storage $storage;

    public function __construct(null|FileStorage $storage)
    {
        $this->storage = $storage;
    }
}"#,
            r#"<?php
class Repository
{
    public function __construct(
        private \FileStorage $storage,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn narrows_to_the_implementation_and_spells_out_a_null_default() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class Repository
{
    private ?Storage $storage;

    public function __construct(FileStorage $storage = null)
    {
        $this->storage = $storage;
    }
}"#,
            r#"<?php
class Repository
{
    public function __construct(
        private ?\FileStorage $storage = null,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_builtin_property_type_untouched_for_another_class_parameter() {
        let source = r#"<?php
class Repository
{
    private string $name;

    public function __construct(Name $name)
    {
        $this->name = $name;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn leaves_an_interface_property_untouched_when_another_method_writes_it() {
        let source = r#"<?php
class Repository
{
    private Storage $storage;

    public function __construct(FileStorage $storage)
    {
        $this->storage = $storage;
    }

    public function change(Storage $storage): void
    {
        $this->storage = $storage;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn types_an_untyped_private_property_of_a_final_class_from_its_parameter() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
final class Repository
{
    private $name;

    public function __construct(string $name = null)
    {
        $this->name = $name;
    }
}"#,
            r#"<?php
final class Repository
{
    public function __construct(
        private ?string $name = null,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn types_an_untyped_protected_property_of_a_final_class_with_no_parent() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
final class Repository
{
    /**
     * @var object
     */
    protected $entity;

    public function __construct(object $entity)
    {
        $this->entity = $entity;
    }
}"#,
            r#"<?php
final class Repository
{
    public function __construct(
        protected object $entity,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn leaves_an_untyped_protected_property_untouched_when_a_parent_may_declare_it() {
        let source = r#"<?php
final class Repository extends BaseRepository
{
    protected $entity;

    public function __construct(object $entity)
    {
        $this->entity = $entity;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn types_a_private_untyped_property_in_a_non_final_class_as_rector_does() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class Repository
{
    private $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#,
            r#"<?php
class Repository
{
    public function __construct(
        private string $name,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn leaves_an_untyped_public_property_untouched() {
        let source = r#"<?php
final class Repository
{
    public $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn leaves_an_untyped_property_untouched_for_a_callable_parameter() {
        let source = r#"<?php
final class Repository
{
    private $callback;

    public function __construct(?callable $callback)
    {
        $this->callback = $callback;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn widens_an_untyped_property_s_type_with_false_for_a_false_default() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
final class Repository
{
    private $name;

    public function __construct(string $name = false)
    {
        $this->name = $name;
    }
}"#,
            r#"<?php
final class Repository
{
    public function __construct(
        private string|false $name = false,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn spells_out_the_null_of_a_union_parameter_s_null_default() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
final class Repository
{
    private $name;

    public function __construct(string|false $name = null)
    {
        $this->name = $name;
    }
}"#,
            r#"<?php
final class Repository
{
    public function __construct(
        private string|false|null $name = null,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn leaves_an_untyped_property_untouched_for_a_true_default_of_another_type() {
        let source = r#"<?php
final class Repository
{
    private $name;

    public function __construct(string $name = true)
    {
        $this->name = $name;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn drops_a_property_default_in_a_final_class() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
final class Repository
{
    private array $names = [];

    public function __construct(array $names = [])
    {
        $this->names = $names;
    }
}"#,
            r#"<?php
final class Repository
{
    public function __construct(
        private array $names = [],
    ) {
    }
}"#,
        );
    }

    #[test]
    fn leaves_an_already_promoted_constructor_untouched() {
        let source = r#"<?php
class Repository
{
    public function __construct(private string $name)
    {
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn leaves_an_undeclared_property_untouched() {
        let source = r#"<?php
class Repository
{
    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn promotes_next_to_an_undeclared_property() {
        let source = r#"<?php
class Repository
{
    private string $name;

    public function __construct(string $name, int $limit)
    {
        $this->name = $name;
        $this->limit = $limit;
    }
}"#;
        let expected = r#"<?php
class Repository
{
    public function __construct(private string $name, int $limit)
    {
        $this->limit = $limit;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, expected);
    }

    #[test]
    fn leaves_a_property_with_attributes_alone() {
        let source = r#"<?php
final class Badge
{
    #[Expose]
    #[Groups(['fullView'])]
    private string $routeName;

    public function __construct(string $routeName)
    {
        $this->routeName = $routeName;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn drops_a_multiline_var_covered_by_a_multiline_param_tag() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class CopyLocaleMessage
{
    /**
     * @var array{
     *     uuid?: string
     * }
     */
    private array $identifier;

    /**
     * @param array{
     *     uuid?: string
     * } $identifier
     */
    public function __construct(array $identifier)
    {
        $this->identifier = $identifier;
    }
}"#,
            r#"<?php
class CopyLocaleMessage
{
    /**
     * @param array{
     *     uuid?: string
     * } $identifier
     */
    public function __construct(
        private array $identifier,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn drops_the_blank_line_before_a_dropped_var() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class NavigationItem
{
    /**
     * The name being displayed in the navigation.
     *
     * @var string
     */
    protected $name;

    /**
     * @param string $name
     */
    public function __construct($name)
    {
        $this->name = $name;
    }
}"#,
            r#"<?php
class NavigationItem
{
    /**
     * @param string $name
     */
    public function __construct(
        /**
         * The name being displayed in the navigation.
         */
        protected $name,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn drops_a_nullable_var_matching_the_native_type() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class ArrayMetadata
{
    /**
     * @var int|null
     */
    private ?int $minItems;

    public function __construct(?int $minItems)
    {
        $this->minItems = $minItems;
    }
}"#,
            r#"<?php
class ArrayMetadata
{
    public function __construct(
        private ?int $minItems,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn moves_a_bare_var_of_a_typed_property_to_the_param_tag() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class SingleSelection
{
    /**
     * @var string[]
     */
    private array $displayProperties;

    /**
     * @var array{
     *     uuid?: string,
     *     locale: string
     * }
     */
    private array $identifier;

    public function __construct(array $displayProperties, array $identifier)
    {
        $this->displayProperties = $displayProperties;
        $this->identifier = $identifier;
    }
}"#,
            r#"<?php
class SingleSelection
{
    /**
     * @param string[] $displayProperties
     * @param array{uuid?: string, locale: string} $identifier
     */
    public function __construct(
        private array $displayProperties,
        private array $identifier,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_var_with_a_description_on_the_parameter() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class SingleSelection
{
    /**
     * @var string[] The listed columns
     */
    private array $displayProperties;

    public function __construct(array $displayProperties)
    {
        $this->displayProperties = $displayProperties;
    }
}"#,
            r#"<?php
class SingleSelection
{
    public function __construct(
        /**
         * @var string[] The listed columns
         */
        private array $displayProperties,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_property_alone_when_both_it_and_the_parameter_carry_attributes() {
        let source = r#"<?php
final class Article
{
    #[ORM\Column(type: 'text')]
    private string $content;

    public function __construct(#[SensitiveParameter] string $content)
    {
        $this->content = $content;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn keeps_a_comment_after_the_last_parameter() {
        let source = |separator: &str| {
            format!(
                "<?php\nfinal class Setting\n{{\n    private string $value;\n\n    public function __construct(\n        string $value{separator} // some note\n    ) {{\n        $this->value = $value;\n    }}\n}}"
            )
        };
        for separator in ["", ","] {
            assert_rule(
                &ConstructorPropertyPromotion::default(),
                &source(separator),
                &format!(
                    "<?php\nfinal class Setting\n{{\n    public function __construct(\n        private string $value{separator} // some note\n    ) {{\n    }}\n}}"
                ),
            );
        }
    }

    #[test]
    fn moves_the_hooks_of_a_hooked_property_onto_the_parameter() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
final class Setting
{
    public mixed $value {
        set {
            $this->value = $value;
        }
    }

    public function __construct(mixed $value)
    {
        $this->value = $value;
    }
}"#,
            r#"<?php
final class Setting
{
    public function __construct(
        public mixed $value {
            set {
                $this->value = $value;
            }
        },
    ) {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_hooked_property_alone_when_a_hook_body_runs_several_statements() {
        let source = r#"<?php
final class Setting
{
    public mixed $value {
        set {
            log($value);
            $this->value = $value;
        }
    }

    public function __construct(mixed $value)
    {
        $this->value = $value;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn configured_leaves_a_doctrine_entity_untouched_when_model_based_classes_are_disallowed() {
        let mut rule = ConstructorPropertyPromotion::default();
        rule.configure(r#"{"allow_model_based_classes": false}"#)
            .expect("configure");
        assert_rule(
            &rule,
            r#"<?php
#[ORM\Entity]
class Article
{
    private string $content;

    public function __construct(string $content)
    {
        $this->content = $content;
    }
}"#,
            r#"<?php
#[ORM\Entity]
class Article
{
    private string $content;

    public function __construct(string $content)
    {
        $this->content = $content;
    }
}"#,
        );
    }

    #[test]
    fn configured_types_an_untyped_public_property_of_a_final_class_with_inline_public() {
        let mut rule = ConstructorPropertyPromotion::default();
        rule.configure(r#"{"inline_public": true}"#).expect("configure");
        assert_rule(
            &rule,
            r#"<?php
final class Article
{
    public $content;

    public function __construct(string $content = '')
    {
        $this->content = $content;
    }
}"#,
            r#"<?php
final class Article
{
    public function __construct(
        public string $content = '',
    ) {
    }
}"#,
        );
    }

    #[test]
    fn configured_leaves_an_untyped_public_property_alone_without_inline_public() {
        let mut rule = ConstructorPropertyPromotion::default();
        rule.configure(r#"null"#).expect("configure");
        assert_rule(
            &rule,
            r#"<?php
final class Article
{
    public $content;

    public function __construct(string $content = '')
    {
        $this->content = $content;
    }
}"#,
            r#"<?php
final class Article
{
    public $content;

    public function __construct(string $content = '')
    {
        $this->content = $content;
    }
}"#,
        );
    }

    #[test]
    fn configured_leaves_a_parameter_named_other_than_its_property_alone_with_rename_property_off() {
        let mut rule = ConstructorPropertyPromotion::default();
        rule.configure(r#"{"rename_property": false}"#).expect("configure");
        assert_rule(
            &rule,
            r#"<?php
final class Article
{
    private string $content;

    public function __construct(string $text)
    {
        $this->content = $text;
    }
}"#,
            r#"<?php
final class Article
{
    private string $content;

    public function __construct(string $text)
    {
        $this->content = $text;
    }
}"#,
        );
    }

    #[test]
    fn configured_promotes_the_other_properties_with_rename_property_off() {
        let mut rule = ConstructorPropertyPromotion::default();
        rule.configure(r#"{"rename_property": false}"#).expect("configure");
        assert_rule(
            &rule,
            r#"<?php
final class Article
{
    private string $content;

    private int $id;

    public function __construct(int $id, string $text)
    {
        $this->id = $id;
        $this->content = $text;
    }
}"#,
            r#"<?php
final class Article
{
    private string $content;

    public function __construct(private int $id, string $text)
    {
        $this->content = $text;
    }
}"#,
        );
    }

    #[test]
    fn configured_promotes_after_a_parent_call_with_rename_property_off() {
        let mut rule = ConstructorPropertyPromotion::default();
        rule.configure(r#"{"rename_property": false}"#).expect("configure");
        assert_rule(
            &rule,
            r#"<?php
final class Article extends Model
{
    private string $content;

    private int $id;

    public function __construct(int $id, string $text)
    {
        parent::__construct();
        $this->id = $id;
        $this->content = $text;
    }
}"#,
            r#"<?php
final class Article extends Model
{
    private string $content;

    public function __construct(private int $id, string $text)
    {
        parent::__construct();
        $this->content = $text;
    }
}"#,
        );
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php\nclass Repository\n{\n    private string $name;\n\n    public function __construct(string $name)\n    {\n        $this->name = $name;\n    }\n}";
        assert_rule(
            &ConstructorPropertyPromotion::new(Some(Version::new(7, 4))),
            source,
            source,
        );
    }

    #[test]
    fn drops_a_var_narrower_than_the_constructor_param() {
        let source = r#"<?php
class Response
{
    /**
     * The underlying PSR response.
     *
     * @var \Psr\Http\Message\ResponseInterface
     */
    protected $response;

    /**
     * Create a new response instance.
     *
     * @param  \Psr\Http\Message\MessageInterface  $response
     */
    public function __construct($response)
    {
        $this->response = $response;
    }
}"#;
        let expected = r#"<?php
class Response
{
    /**
     * Create a new response instance.
     *
     * @param  \Psr\Http\Message\MessageInterface  $response
     */
    public function __construct(
        /**
         * The underlying PSR response.
         */
        protected $response,
    ) {
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, expected);
    }

    #[test]
    fn drops_a_var_other_than_the_constructor_param() {
        let source = r#"<?php
class ConcurrencyLimiterBuilder
{
    /**
     * The Redis connection.
     *
     * @var \Illuminate\Cache\Repository
     */
    public $connection;

    /**
     * The name of the lock.
     *
     * @var string
     */
    public $name;

    /**
     * Create a new builder instance.
     *
     * @param  mixed  $connection
     * @param  string  $name
     */
    public function __construct($connection, $name)
    {
        $this->name = $name;
        $this->connection = $connection;
    }
}"#;
        let expected = r#"<?php
class ConcurrencyLimiterBuilder
{
    /**
     * Create a new builder instance.
     *
     * @param  mixed  $connection
     * @param  string  $name
     */
    public function __construct(
        /**
         * The Redis connection.
         */
        public $connection,
        /**
         * The name of the lock.
         */
        public $name,
    ) {
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, expected);
    }

    #[test]
    fn drops_a_var_the_constructor_param_states_in_its_own_spacing() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class Repository
{
    /** @var \Psr\Http\Message\ResponseInterface */
    private $response;

    /**
     * @param  \Psr\Http\Message\ResponseInterface  $response
     */
    public function __construct($response)
    {
        $this->response = $response;
    }
}"#,
            r#"<?php
class Repository
{
    /**
     * @param  \Psr\Http\Message\ResponseInterface  $response
     */
    public function __construct(
        private $response,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn skips_a_default_restored_by_sleep() {
        let source = r#"<?php
final class ElementQueryTagDependency
{
    private ?ElementQuery $elementQuery = null;

    public function __construct(ElementQuery $elementQuery)
    {
        $this->elementQuery = $elementQuery;
    }

    public function __sleep(): array
    {
        return ['tags'];
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn skips_a_default_restored_by_unserialize() {
        let source = r#"<?php
final class ElementQueryTagDependency
{
    private ?ElementQuery $elementQuery = null;

    public function __construct(ElementQuery $elementQuery)
    {
        $this->elementQuery = $elementQuery;
    }

    public function __unserialize(array $data): void
    {
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn promotes_between_other_statements() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class Repository
{
    private string $name;

    public function __construct(string $name)
    {
        $this->boot();

        $this->name = $name;

        $this->run($name);
    }
}"#,
            r#"<?php
class Repository
{
    public function __construct(private string $name)
    {
        $this->boot();

        $this->run($this->name);
    }
}"#,
        );
    }

    #[test]
    fn reads_the_property_in_a_string_but_not_in_a_closure() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class Repository
{
    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
        $this->run("a $name b", function () use ($name) {
            return $name;
        });
    }
}"#,
            r#"<?php
class Repository
{
    public function __construct(private string $name)
    {
        $this->run("a {$this->name} b", function () use ($name) {
            return $name;
        });
    }
}"#,
        );
    }

    #[test]
    fn renames_the_parameter_a_closure_binds() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class Repository
{
    private string $title;

    public function __construct(string $name)
    {
        $this->title = $name;
        $this->run(fn () => $name);
    }
}"#,
            r#"<?php
class Repository
{
    public function __construct(private string $title)
    {
        $this->run(fn () => $title);
    }
}"#,
        );
    }

    #[test]
    fn promotes_when_a_closure_writes_its_own_parameter() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class Repository
{
    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
        $this->run(function ($name) {
            $name = 1;
        });
    }
}"#,
            r#"<?php
class Repository
{
    public function __construct(private string $name)
    {
        $this->run(function ($name) {
            $name = 1;
        });
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_parameter_a_closure_binds_by_reference_untouched() {
        let source = r#"<?php
class Repository
{
    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
        $this->run(function () use (&$name) {
            $name = 'a';
        });
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn leaves_a_property_read_before_the_assign_untouched() {
        let source = r#"<?php
class Repository
{
    private string $name;

    public function __construct(string $name)
    {
        echo $this->name;
        $this->name = $name;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn leaves_an_assign_after_an_early_return_untouched() {
        let source = r#"<?php
class Repository
{
    private string $name;

    public function __construct(string $name, bool $skip)
    {
        if ($skip) {
            return;
        }

        $this->name = $name;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn leaves_a_parameter_read_after_the_property_changes_untouched() {
        let source = r#"<?php
class Repository
{
    private array $items;

    public function __construct(array $items)
    {
        $this->items = $items;
        $this->items['a'] = 1;
        $this->run($items);
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn leaves_a_parameter_iterated_by_reference_untouched() {
        let source = r#"<?php
class Repository
{
    private array $items;

    public function __construct(array $items)
    {
        $this->items = $items;
        foreach ($items as &$item) {
            $item = 1;
        }
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn braces_the_items_of_a_parameter_read_in_a_string() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class Repository
{
    private array $items;

    public function __construct(array $items)
    {
        $this->items = $items;
        $this->run("a $items[0] $items[key] {$items['key']} $items[-1]");
    }
}"#,
            r#"<?php
class Repository
{
    public function __construct(private array $items)
    {
        $this->run("a {$this->items[0]} {$this->items['key']} {$this->items['key']} {$this->items[-1]}");
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_property_set_to_null_elsewhere_untouched() {
        let source = r#"<?php
class Repository
{
    private ?string $name;

    public function reset()
    {
        $this->name = null;
    }

    public function __construct(?string $name)
    {
        $this->name = $name;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn leaves_a_property_documented_as_callable_untouched() {
        let source = r#"<?php
class Repository
{
    /**
     * @var callable|int
     */
    private $count;

    public function __construct($count)
    {
        $this->count = $count;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }

    #[test]
    fn braces_a_nullsafe_fetch_of_a_parameter_read_in_a_string() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
class Greeting
{
    private ?User $user;

    public function __construct(?User $user)
    {
        $this->user = $user;
        $this->run("Hello $user?->name");
    }
}"#,
            r#"<?php
class Greeting
{
    public function __construct(private ?User $user)
    {
        $this->run("Hello {$this->user?->name}");
    }
}"#,
        );
    }

    #[test]
    fn types_an_untyped_parameter_by_the_property_accepting_its_default() {
        assert_rule(
            &ConstructorPropertyPromotion::default(),
            r#"<?php
final class IntDefaultOnFloatProperty
{
    private float $price;

    public function __construct($price = 0)
    {
        $this->price = $price;
    }
}"#,
            r#"<?php
final class IntDefaultOnFloatProperty
{
    public function __construct(
        private float $price = 0,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn skips_a_default_the_property_type_never_accepts() {
        let source = r#"<?php
final class SkipDefaultNotAcceptedByPropertyType
{
    private string $name;

    private string $port;

    private array $options;

    private string $label;

    public function __construct(string $name = null, $port = 8080, $options = null, ?string $label = null)
    {
        $this->name = $name;
        $this->port = $port;
        $this->options = $options;
        $this->label = $label;
    }
}"#;
        assert_rule(&ConstructorPropertyPromotion::default(), source, source);
    }
}
