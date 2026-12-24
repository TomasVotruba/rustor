//! Turns a console command into an invokable one, Symfony 7.3 style: execute() becomes __invoke() taking its
//! arguments and options as #[Argument]/#[Option] parameters.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Arena, ExprMethodCall, ExprVariable, Identifier, IntoNode, Node, StmtClass, StmtClassMethod};
use php_parser::token::TokenId;
use php_parser::visitor::leading::leading_token_mut;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::positional_arguments;
use rustor_base::rule::internal::classmember::parse_members;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::localvalue::assigned_values;
use rustor_base::rule::internal::nodeutil::{has_attribute, identifier_name, is_boolean_constant, text};
use rustor_base::rule::internal::nodewalk::{
    comment_text, indentation, inspect, inspect_mut, leading_token, remove_statements, replace,
};
use rustor_base::rule::internal::phpstring::decode;
use rustor_base::rule::internal::samefile::find_method;
use rustor_base::rule::internal::symfony::{AS_COMMAND_ATTRIBUTE, COMMAND_CLASS, is_name, print_node};
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::variablescope::{count_variable, has_hidden_access};

const ARGUMENT_ATTRIBUTE: &str = "Symfony\\Component\\Console\\Attribute\\Argument";
const OPTION_ATTRIBUTE: &str = "Symfony\\Component\\Console\\Attribute\\Option";
const SYMFONY_STYLE_CLASS: &str = "Symfony\\Component\\Console\\Style\\SymfonyStyle";
const INPUT_ARGUMENT_CLASS: &str = "symfony\\component\\console\\input\\inputargument";
const INPUT_OPTION_CLASS: &str = "symfony\\component\\console\\input\\inputoption";

const OPTION_PARAMETERS: &[&str] = &["name", "shortcut", "mode", "description", "default"];

/// Rewrites a command extending Command directly and carrying #[AsCommand]: the addArgument()/addOption() calls of
/// configure() become attributed parameters of a public __invoke() replacing execute(), `$input->getArgument()` and
/// `->getOption()` become those parameters, a `new SymfonyStyle($input, $output)` becomes a SymfonyStyle parameter,
/// and `extends Command` goes.
///
/// Unlike Rector, the command changes only when the result works without the parent: configure() holds nothing but
/// those calls, every input read is a declared argument or option, `$input` is used no other way, a generated
/// parameter clashes with no other local variable, and the class reaches no member it inherits from Command.
pub struct InvokableCommandInputAttribute;

impl Rule for InvokableCommandInputAttribute {
    fn name(&self) -> &'static str {
        "invokable-command-input-attribute"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut plans: HashMap<usize, Plan> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            inspect(tree, &mut |node| {
                let Node::StmtClass(class) = node else {
                    return true;
                };
                let extends_command = class
                    .extends
                    .as_ref()
                    .and_then(resolved_name)
                    .is_some_and(|name| is_name(name, COMMAND_CLASS));
                if !extends_command
                    || !has_attribute(class.attr_groups.as_deref().unwrap_or_default(), AS_COMMAND_ATTRIBUTE)
                {
                    return true;
                }
                if find_method(Some(class), "interact").is_some() || find_method(Some(class), "initialize").is_some() {
                    return true;
                }
                if let Some(plan) = plan(class) {
                    plans.insert(node_address(node), plan);
                }
                true
            });
        }
        if plans.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            if let Some(plan) = plans.remove(&node_address(node)) {
                refactor(arena, node, &plan);
            }
            true
        });
        true
    }
}

/// What the read pass decides for one command.
struct Plan {
    execute: usize,
    configure: Option<usize>,
    /// The `$input->getArgument()`/`->getOption()` calls to replace, with their variable.
    reads: HashMap<usize, String>,
    style_statement: Option<usize>,
    invoke: String,
}

/// One addArgument() or addOption() of configure().
struct Definition<'t, 'a> {
    option: bool,
    name: &'t Node<'a>,
    name_value: String,
    variable: String,
    shortcut: Option<&'t Node<'a>>,
    mode: Option<&'t Node<'a>>,
    description: Option<&'t Node<'a>>,
    fallback: Option<&'t Node<'a>>,
    /// The parameter type, "" for none.
    type_name: String,
}

fn plan(class: &StmtClass<'_>) -> Option<Plan> {
    let execute = find_method(Some(class), "execute")?;
    let parameters = execute.params.as_deref().unwrap_or_default();
    if parameters.len() != 2 {
        return None;
    }
    let body_node = execute.stmt.as_ref()?;
    let Node::StmtStmtList(body) = body_node else {
        return None;
    };
    if has_hidden_access(body_node) {
        return None;
    }
    let (Node::Parameter(input_parameter), Node::Parameter(output_parameter)) = (&parameters[0], &parameters[1]) else {
        return None;
    };
    if !plain_parameter(input_parameter) || !plain_parameter(output_parameter) {
        return None;
    }
    if variable_name(input_parameter.var.as_ref()) != "$input"
        || variable_name(output_parameter.var.as_ref()) != "$output"
    {
        return None;
    }
    let configure = find_method(Some(class), "configure");
    let definitions = read_definitions(configure, class)?;
    if !unique_variables(&definitions) || uses_inherited_members(class, configure) {
        return None;
    }
    let reads = input_reads(body_node, &definitions, class)?;
    let (style_statement, style_variable) = symfony_style(body.stmts.as_deref().unwrap_or_default(), body_node)?;
    if !keeps_locals_apart(body_node, &definitions, &reads, &style_variable) {
        return None;
    }
    let mut accounted_input = reads.len();
    let mut accounted_output = 0;
    if style_statement.is_some() {
        accounted_input += 1;
        accounted_output += 1;
    }
    if count_variable(body_node, "$input") != accounted_input {
        return None;
    }
    let keep_output = count_variable(body_node, "$output") > accounted_output;
    let output_text = if keep_output {
        printed(&parameters[1])?
    } else {
        String::new()
    };
    let invoke = build_invoke(
        &definitions,
        &output_text,
        &style_variable,
        &indentation(class_statement(class, execute)?),
    )?;
    Some(Plan {
        execute: std::ptr::from_ref(&execute.attributes) as usize,
        configure: configure.map(|configure| std::ptr::from_ref(&configure.attributes) as usize),
        reads: reads.into_iter().collect(),
        style_statement,
        invoke,
    })
}

/// The class statement holding the method.
fn class_statement<'t, 'a>(class: &'t StmtClass<'a>, method: &StmtClassMethod<'a>) -> Option<&'t Node<'a>> {
    class
        .stmts
        .iter()
        .flatten()
        .find(|statement| matches!(statement, Node::StmtClassMethod(own) if std::ptr::eq(&**own, method)))
}

fn refactor<'a>(arena: &'a Arena, node: &mut Node<'a>, plan: &Plan) {
    let Node::StmtClass(class) = node else {
        return;
    };
    let Some(mut members) = parse_members(arena, &plan.invoke) else {
        return;
    };
    if members.len() != 1 {
        return;
    }
    let Some(mut invoke) = members.pop() else {
        return;
    };
    let Some(statements) = class.stmts.as_mut() else {
        return;
    };
    let Some(index) = statements
        .iter()
        .position(|statement| node_address(statement) == plan.execute)
    else {
        return;
    };
    let (Node::StmtClassMethod(execute), Node::StmtClassMethod(method)) = (&mut statements[index], &mut invoke) else {
        return;
    };
    let Some(mut body) = execute.stmt.take() else {
        return;
    };

    replace(&mut body, &mut |child| {
        let name = plan.reads.get(&node_address(child))?;
        let trivia = leading_token(child).and_then(|leading| leading.free_floating);
        let value = format!("${name}");
        let token = tokens::with_trivia(arena, tokens::token(arena, TokenId::T_VARIABLE, &value), trivia);
        Some(
            ExprVariable {
                name: Some(
                    Identifier {
                        identifier_tkn: Some(token),
                        value: token.value,
                        ..Default::default()
                    }
                    .node(arena),
                ),
                ..Default::default()
            }
            .node(arena),
        )
    });
    if let Some(style) = plan.style_statement
        && let Node::StmtStmtList(list) = &mut body
        && let Some(list_statements) = list.stmts.as_mut()
    {
        remove_statements(arena, list_statements, &mut |statement| {
            node_address(statement) == style
        });
    }
    collapse_blank_lines(arena, &mut body);
    method.stmt = Some(body);
    statements[index] = invoke;
    if let Some(configure) = plan.configure {
        let configure_index = statements
            .iter()
            .position(|statement| node_address(statement) == configure);
        remove_statements(arena, statements, &mut |statement| node_address(statement) == configure);
        // Rector removes configure() and execute() right after it and adds __invoke(), printed on the next line
        if let Some(configure_index) = configure_index
            && configure_index > 0
            && configure_index + 1 == index
            && let Some(invoke) = statements.get_mut(configure_index)
        {
            collapse_leading(arena, invoke);
        }
    }
    class.extends = None;
    class.extends_tkn = None;
}

fn plain_parameter(parameter: &php_parser::ast::Parameter<'_>) -> bool {
    parameter.default_value.is_none()
        && parameter.variadic_tkn.is_none()
        && parameter.ampersand_tkn.is_none()
        && parameter
            .modifiers
            .as_ref()
            .is_none_or(|modifiers| modifiers.is_empty())
        && parameter.attr_groups.as_ref().is_none_or(|groups| groups.is_empty())
}

fn unique_variables(definitions: &[Definition<'_, '_>]) -> bool {
    let mut seen: HashSet<&str> = HashSet::from(["input", "output"]);
    definitions
        .iter()
        .all(|definition| seen.insert(definition.variable.as_str()))
}

/// Whether the class reaches a `$this->`, `self::`, `static::` or `parent::` member it does not declare itself,
/// which would stop working once the class no longer extends Command.
fn uses_inherited_members<'a>(class: &StmtClass<'a>, configure: Option<&StmtClassMethod<'a>>) -> bool {
    let mut declared: HashSet<String> = HashSet::new();
    let statements = class.stmts.as_deref().unwrap_or_default();
    for statement in statements {
        match statement {
            Node::StmtTraitUse(_) => return true,
            Node::StmtClassMethod(method) => {
                let name = identifier_name(method.name.as_ref()).unwrap_or_default();
                declared.insert(format!("method:{}", name.to_lowercase()));
                for vertex in method.params.iter().flatten() {
                    if let Node::Parameter(parameter) = vertex
                        && parameter
                            .modifiers
                            .as_ref()
                            .is_some_and(|modifiers| !modifiers.is_empty())
                    {
                        let name = variable_name(parameter.var.as_ref());
                        declared.insert(format!("property:{}", name.strip_prefix('$').unwrap_or(name)));
                    }
                }
            }
            Node::StmtPropertyList(list) => {
                for vertex in list.props.iter().flatten() {
                    if let Node::StmtProperty(property) = vertex {
                        let name = variable_name(property.var.as_ref());
                        declared.insert(format!("property:{}", name.strip_prefix('$').unwrap_or(name)));
                    }
                }
            }
            Node::StmtClassConstList(list) => {
                for vertex in list.consts.iter().flatten() {
                    if let Node::StmtConstant(constant) = vertex {
                        let name = identifier_name(constant.name.as_ref()).unwrap_or_default();
                        declared.insert(format!("constant:{name}"));
                    }
                }
            }
            _ => {}
        }
    }
    let mut inherited = false;
    for statement in statements {
        if let (Node::StmtClassMethod(method), Some(configure)) = (statement, configure)
            && std::ptr::eq(&**method, configure)
        {
            continue;
        }
        inspect(statement, &mut |node| {
            match node {
                Node::StmtClass(_) => return false,
                Node::ExprMethodCall(typed) => {
                    if variable_name(typed.var.as_ref()) == "$this"
                        && !declared_member(&declared, "method:", typed.method.as_ref(), true)
                    {
                        inherited = true;
                    }
                }
                Node::ExprNullsafeMethodCall(typed) => {
                    if variable_name(typed.var.as_ref()) == "$this"
                        && !declared_member(&declared, "method:", typed.method.as_ref(), true)
                    {
                        inherited = true;
                    }
                }
                Node::ExprPropertyFetch(typed) => {
                    if variable_name(typed.var.as_ref()) == "$this"
                        && !declared_member(&declared, "property:", typed.prop.as_ref(), false)
                    {
                        inherited = true;
                    }
                }
                Node::ExprStaticCall(typed) => {
                    if let Some(is_parent) = relative_class(typed.class.as_ref())
                        && (is_parent || !declared_member(&declared, "method:", typed.call.as_ref(), true))
                    {
                        inherited = true;
                    }
                }
                Node::ExprClassConstFetch(typed) => {
                    if identifier_name(typed.r#const.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("class")) {
                        return true;
                    }
                    if let Some(is_parent) = relative_class(typed.class.as_ref())
                        && (is_parent || !declared_member(&declared, "constant:", typed.r#const.as_ref(), false))
                    {
                        inherited = true;
                    }
                }
                Node::ExprStaticPropertyFetch(typed) if relative_class(typed.class.as_ref()).is_some() => {
                    inherited = true;
                }
                _ => {}
            }
            !inherited
        });
    }
    inherited
}

fn declared_member(
    declared: &HashSet<String>,
    kind: &str,
    name_node: Option<&Node<'_>>,
    case_insensitive: bool,
) -> bool {
    let Some(name) = identifier_name(name_node) else {
        return false;
    };
    let name = if case_insensitive {
        name.to_lowercase()
    } else {
        name.to_string()
    };
    declared.contains(&format!("{kind}{name}"))
}

/// For a self/static/parent class reference, whether it is parent.
fn relative_class(class: Option<&Node<'_>>) -> Option<bool> {
    let part = single_name_part(class)?;
    match part.to_lowercase().as_str() {
        "self" | "static" => Some(false),
        "parent" => Some(true),
        _ => None,
    }
}

/// The only part of a plain one-part name.
fn single_name_part<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::Name(name)) = node else {
        return None;
    };
    match name.parts.as_deref() {
        Some([Node::NamePart(part)]) => Some(text(part.value)),
        _ => None,
    }
}

/// Every `$input->getArgument()`/`->getOption()` of the body, each of a declared argument or option, by call
/// address.
fn input_reads(
    body: &Node<'_>,
    definitions: &[Definition<'_, '_>],
    class: &StmtClass<'_>,
) -> Option<Vec<(usize, String)>> {
    let mut reads = Vec::new();
    let mut ok = true;
    inspect(body, &mut |node| {
        let Node::ExprMethodCall(call) = node else {
            return ok;
        };
        if variable_name(call.var.as_ref()) != "$input" {
            return ok;
        }
        let name = identifier_name(call.method.as_ref()).unwrap_or_default();
        let option = name.eq_ignore_ascii_case("getOption");
        if !option && !name.eq_ignore_ascii_case("getArgument") {
            return ok;
        }
        let Some(found) = matching_definition(call, option, definitions, class) else {
            ok = false;
            return false;
        };
        reads.push((node_address(node), found.variable.clone()));
        true
    });
    ok.then_some(reads)
}

fn matching_definition<'d, 't, 'a>(
    call: &ExprMethodCall<'_>,
    option: bool,
    definitions: &'d [Definition<'t, 'a>],
    class: &StmtClass<'_>,
) -> Option<&'d Definition<'t, 'a>> {
    let arguments = call.args.as_deref().unwrap_or_default();
    if arguments.len() != 1 {
        return None;
    }
    let positional = positional_arguments(arguments)?;
    let value = name_value(positional[0].expr.as_ref()?, class)?;
    definitions
        .iter()
        .find(|found| found.option == option && found.name_value == value)
}

/// The single top-level `$io = new SymfonyStyle($input, $output);` of the body, by address, with its variable
/// name; any other SymfonyStyle construction stops the rule.
fn symfony_style(statements: &[Node<'_>], body: &Node<'_>) -> Option<(Option<usize>, String)> {
    let mut statement = None;
    let mut variable = "";
    for candidate in statements {
        let Node::StmtExpression(expression) = candidate else {
            continue;
        };
        let Some(Node::ExprAssign(assign)) = expression.expr.as_ref() else {
            continue;
        };
        let Some(new_node) = assign.expr.as_ref() else {
            continue;
        };
        if !is_symfony_style_new(new_node) {
            continue;
        }
        let Node::ExprNew(new_expr) = new_node else {
            continue;
        };
        let arguments = new_expr.args.as_deref().unwrap_or_default();
        if statement.is_some() || variable_name(assign.var.as_ref()).is_empty() || arguments.len() != 2 {
            return None;
        }
        let positional = positional_arguments(arguments)?;
        if variable_name(positional[0].expr.as_ref()) != "$input"
            || variable_name(positional[1].expr.as_ref()) != "$output"
        {
            return None;
        }
        statement = Some(node_address(candidate));
        variable = variable_name(assign.var.as_ref());
    }
    let mut count = 0;
    inspect(body, &mut |node| {
        if is_symfony_style_new(node) {
            count += 1;
        }
        true
    });
    if count > 1 || (count == 1 && statement.is_none()) {
        return None;
    }
    Some((statement, variable.strip_prefix('$').unwrap_or(variable).to_string()))
}

fn is_symfony_style_new(node: &Node<'_>) -> bool {
    matches!(node, Node::ExprNew(new_expr)
        if new_expr.class.as_ref().and_then(resolved_name).is_some_and(|name| is_name(name, SYMFONY_STYLE_CLASS)))
}

/// Whether no generated parameter takes the name of a local variable, unless that local only ever holds the very
/// input read.
fn keeps_locals_apart(
    body: &Node<'_>,
    definitions: &[Definition<'_, '_>],
    reads: &[(usize, String)],
    style_variable: &str,
) -> bool {
    let read_of: HashMap<usize, &str> = reads
        .iter()
        .map(|(address, variable)| (*address, variable.as_str()))
        .collect();
    for found in definitions {
        if found.variable == style_variable {
            return false;
        }
        let name = format!("${}", found.variable);
        if count_variable(body, &name) == 0 {
            continue;
        }
        let (values, written) = assigned_values(body, &name);
        if written {
            return false;
        }
        if values
            .iter()
            .any(|value| read_of.get(&node_address(value)).copied() != Some(found.variable.as_str()))
        {
            return false;
        }
    }
    if !style_variable.is_empty() {
        let (values, written) = assigned_values(body, &format!("${style_variable}"));
        if written || values.len() != 1 {
            return false;
        }
    }
    true
}

/// `public function __invoke(...): int {}` with a parameter per definition, required ones first, then the output
/// and SymfonyStyle.
fn build_invoke(
    definitions: &[Definition<'_, '_>],
    output_text: &str,
    style_variable: &str,
    indentation: &str,
) -> Option<String> {
    struct Parameter {
        attribute: String,
        text: String,
        optional: bool,
    }
    let mut parameters = Vec::new();
    for found in definitions {
        let attribute = attribute_text(found)?;
        let mut text = format!("${}", found.variable);
        if !found.type_name.is_empty() {
            text = format!("{} {text}", found.type_name);
        }
        let fallback = match found.fallback {
            Some(fallback) => printed(fallback)?,
            None if found.option && found.type_name == "bool" => "false".to_string(),
            None => String::new(),
        };
        if !fallback.is_empty() {
            text = format!("{text} = {fallback}");
        }
        parameters.push(Parameter {
            attribute,
            text,
            optional: !fallback.is_empty(),
        });
    }
    if !output_text.is_empty() {
        parameters.push(Parameter {
            attribute: String::new(),
            text: output_text.to_string(),
            optional: false,
        });
    }
    parameters.sort_by_key(|parameter| parameter.optional);
    if !style_variable.is_empty() {
        parameters.push(Parameter {
            attribute: String::new(),
            text: format!("\\{SYMFONY_STYLE_CLASS} ${style_variable}"),
            optional: false,
        });
    }

    let multiline = parameters.iter().any(|parameter| !parameter.attribute.is_empty());
    let mut code = format!("\n{indentation}public function __invoke(");
    if multiline {
        let inner = format!("{indentation}    ");
        for (index, parameter) in parameters.iter().enumerate() {
            code.push('\n');
            if !parameter.attribute.is_empty() {
                code.push_str(&format!("{inner}{}\n", parameter.attribute));
            }
            code.push_str(&format!("{inner}{}", parameter.text));
            if index < parameters.len() - 1 {
                code.push(',');
            }
        }
        code.push('\n');
        code.push_str(indentation);
    } else {
        let texts: Vec<&str> = parameters.iter().map(|parameter| parameter.text.as_str()).collect();
        code.push_str(&texts.join(", "));
    }
    code.push_str(&format!("): int\n{indentation}{{\n{indentation}}}"));
    Some(code)
}

fn attribute_text(found: &Definition<'_, '_>) -> Option<String> {
    let mut values: Vec<(&str, Option<&Node<'_>>)> = vec![("name", Some(found.name))];
    let mut attribute = ARGUMENT_ATTRIBUTE;
    if found.option {
        attribute = OPTION_ATTRIBUTE;
        values.push(("shortcut", found.shortcut));
        values.push(("mode", found.mode));
    }
    values.push(("description", found.description));
    let mut arguments = Vec::new();
    for (index, (name, value)) in values.into_iter().enumerate() {
        if index > 0 && is_empty(value) {
            continue;
        }
        let text = printed(value?)?;
        arguments.push(format!("{name}: {text}"));
    }
    Some(format!("#[\\{attribute}({})]", arguments.join(", ")))
}

/// A node printed as source, none for one carrying comments.
fn printed(node: &Node<'_>) -> Option<String> {
    if !comment_text(node).is_empty() {
        return None;
    }
    Some(print_node(node).trim().to_string())
}

/// Drops the blank lines between statements, as Rector prints the statements of the method it builds afresh.
fn collapse_blank_lines<'a>(arena: &'a Arena, body: &mut Node<'a>) {
    inspect_mut(body, &mut |node| {
        if let Node::StmtStmtList(list) = node {
            for statement in list.stmts.iter_mut().flatten() {
                collapse_leading(arena, statement);
            }
        }
        true
    });
}

fn collapse_leading<'a>(arena: &'a Arena, statement: &mut Node<'a>) {
    let Some(slot) = leading_token_mut(statement) else {
        return;
    };
    let Some(trivia) = slot.free_floating else {
        return;
    };
    let mut rewritten = trivia.to_vec();
    let mut changed = false;
    let mut after_line_comment = false;
    for item in &mut rewritten {
        let value = item.bytes();
        if item.id != TokenId::T_WHITESPACE {
            after_line_comment = value.ends_with(b"\n");
            continue;
        }
        let collapsed = match value.iter().rposition(|&byte| byte == b'\n') {
            Some(index) if after_line_comment => Some(value[index + 1..].to_vec()),
            Some(index) if index > 0 && value.iter().filter(|&&byte| byte == b'\n').count() > 1 => {
                Some([b"\n", &value[index + 1..]].concat())
            }
            _ => None,
        };
        if let Some(collapsed) = collapsed {
            item.value = Some(arena.alloc_slice_copy(&collapsed));
            changed = true;
        }
        after_line_comment = false;
    }
    if changed {
        let rewritten: &'a [php_parser::token::Token<'a>] = arena.alloc_slice_copy(&rewritten);
        *slot = tokens::with_trivia(arena, slot, Some(rewritten));
    }
}

/// Reads configure(), which must hold nothing but `$this->addArgument()`/`->addOption()` chains, in source order.
fn read_definitions<'t, 'a>(
    configure: Option<&'t StmtClassMethod<'a>>,
    class: &StmtClass<'_>,
) -> Option<Vec<Definition<'t, 'a>>> {
    let Some(configure) = configure else {
        return Some(Vec::new());
    };
    let Some(Node::StmtStmtList(body)) = configure.stmt.as_ref() else {
        return None;
    };
    let mut definitions = Vec::new();
    for statement in body.stmts.iter().flatten() {
        if matches!(statement, Node::StmtNop(_)) && comment_text(statement).is_empty() {
            continue;
        }
        let Node::StmtExpression(expression) = statement else {
            return None;
        };
        let mut chain = Vec::new();
        let mut expr = expression.expr.as_ref();
        while let Some(Node::ExprMethodCall(call)) = expr {
            chain.push(&**call);
            expr = call.var.as_ref();
        }
        chain.reverse();
        if chain.is_empty() || variable_name(expr) != "$this" {
            return None;
        }
        for call in chain {
            let name = identifier_name(call.method.as_ref()).unwrap_or_default().to_lowercase();
            let arguments = call.args.as_deref().unwrap_or_default();
            let found = match name.as_str() {
                "addargument" => argument_definition(arguments, class)?,
                "addoption" => option_definition(arguments, class)?,
                _ => return None,
            };
            definitions.push(found);
        }
    }
    Some(definitions)
}

fn argument_definition<'t, 'a>(arguments: &'t [Node<'a>], class: &StmtClass<'_>) -> Option<Definition<'t, 'a>> {
    if arguments.is_empty() || arguments.len() > 4 {
        return None;
    }
    let positional = positional_arguments(arguments)?;
    let mut values: [Option<&'t Node<'a>>; 4] = [None; 4];
    for (index, argument) in positional.into_iter().enumerate() {
        values[index] = argument.expr.as_ref();
    }
    let mut found = named(values[0]?, class)?;
    found.description = values[2];
    found.fallback = values[3];
    let mut optional = true;
    let mut is_array = false;
    if let Some(mode_node) = values[1] {
        let mode = mode_value(mode_node)?;
        if is_null(mode_node) {
            return None;
        }
        optional = mode == 2;
        is_array = mode & 4 != 0;
    }
    let mut type_name = "string";
    if is_array {
        type_name = "array";
    } else if let Some(fallback) = found.fallback {
        type_name = literal_type(fallback)?;
    }
    if let Some(fallback) = found.fallback {
        literal_type(fallback)?;
    }
    found.type_name = if optional {
        format!("?{type_name}")
    } else {
        type_name.to_string()
    };
    Some(found)
}

fn option_definition<'t, 'a>(arguments: &'t [Node<'a>], class: &StmtClass<'_>) -> Option<Definition<'t, 'a>> {
    let mut values: HashMap<&str, &'t Node<'a>> = HashMap::new();
    for (index, vertex) in arguments.iter().enumerate() {
        let Node::Argument(argument) = vertex else {
            return None;
        };
        if argument.variadic_tkn.is_some() || argument.placeholder_tkn.is_some() {
            return None;
        }
        let expr = argument.expr.as_ref()?;
        let parameter = if let Some(name) = identifier_name(argument.name.as_ref()) {
            name
        } else if index < OPTION_PARAMETERS.len() && values.len() == index {
            OPTION_PARAMETERS[index]
        } else {
            ""
        };
        if !OPTION_PARAMETERS.contains(&parameter) || values.contains_key(parameter) {
            return None;
        }
        values.insert(parameter, expr);
    }
    let mut found = named(values.get("name").copied()?, class)?;
    found.option = true;
    found.shortcut = values.get("shortcut").copied();
    found.mode = values.get("mode").copied();
    found.description = values.get("description").copied();
    found.fallback = values.get("default").copied();
    let mut mode = 0;
    if let Some(mode_node) = found.mode
        && !is_null(mode_node)
    {
        mode = mode_value(mode_node)?;
    }
    if mode & 1 != 0 {
        found.type_name = "bool".to_string();
    } else if mode & 8 != 0 {
        found.type_name = "array".to_string();
    } else if let Some(fallback) = found.fallback {
        found.type_name = literal_type(fallback)?.to_string();
    }
    if let Some(fallback) = found.fallback {
        literal_type(fallback)?;
    }
    Some(found)
}

/// Reads the definition name: a string literal, or a string constant the class declares, fetched through self::
/// or static::.
fn named<'t, 'a>(name_expr: &'t Node<'a>, class: &StmtClass<'_>) -> Option<Definition<'t, 'a>> {
    let value = name_value(name_expr, class)?;
    let variable = camel_case(&value);
    if !is_identifier(&variable) || variable == "this" {
        return None;
    }
    Some(Definition {
        option: false,
        name: name_expr,
        name_value: value,
        variable,
        shortcut: None,
        mode: None,
        description: None,
        fallback: None,
        type_name: String::new(),
    })
}

fn name_value(name_expr: &Node<'_>, class: &StmtClass<'_>) -> Option<String> {
    match name_expr {
        Node::ScalarString(literal) => decoded(literal.value),
        Node::ExprClassConstFetch(fetch) => {
            let part = single_name_part(fetch.class.as_ref())?.to_lowercase();
            if part != "self" && part != "static" {
                return None;
            }
            class_constant_string(class, identifier_name(fetch.r#const.as_ref())?)
        }
        _ => None,
    }
}

fn decoded(raw: Option<&[u8]>) -> Option<String> {
    decode(raw.unwrap_or_default()).map(|(value, _)| String::from_utf8_lossy(&value).into_owned())
}

fn class_constant_string(class: &StmtClass<'_>, name: &str) -> Option<String> {
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassConstList(list) = statement else {
            continue;
        };
        for vertex in list.consts.iter().flatten() {
            let Node::StmtConstant(constant) = vertex else {
                continue;
            };
            if identifier_name(constant.name.as_ref()) == Some(name) {
                let Some(Node::ScalarString(value)) = constant.expr.as_ref() else {
                    return None;
                };
                return decoded(value.value);
            }
        }
    }
    None
}

/// Evaluates an integer mode: a literal, an InputArgument or InputOption constant, or a `|` of them.
fn mode_value(expr: &Node<'_>) -> Option<i64> {
    match expr {
        Node::ScalarLnumber(number) => parse_int_literal(text(number.value)),
        Node::ExprConstFetch(_) => is_null(expr).then_some(0),
        Node::ExprClassConstFetch(fetch) => {
            let class = fetch.class.as_ref().and_then(resolved_name).unwrap_or_default();
            let class = class.strip_prefix('\\').unwrap_or(class).to_lowercase();
            let name = identifier_name(fetch.r#const.as_ref())?;
            let value = if class == INPUT_ARGUMENT_CLASS {
                match name {
                    "REQUIRED" => 1,
                    "OPTIONAL" => 2,
                    "IS_ARRAY" => 4,
                    _ => return None,
                }
            } else if class == INPUT_OPTION_CLASS {
                match name {
                    "VALUE_NONE" => 1,
                    "VALUE_REQUIRED" => 2,
                    "VALUE_OPTIONAL" => 4,
                    "VALUE_IS_ARRAY" => 8,
                    "VALUE_NEGATABLE" => 16,
                    _ => return None,
                }
            } else {
                return None;
            };
            Some(value)
        }
        Node::ExprBinaryBitwiseOr(or) => Some(mode_value(or.left.as_ref()?)? | mode_value(or.right.as_ref()?)?),
        Node::ExprBrackets(brackets) => mode_value(brackets.expr.as_ref()?),
        _ => None,
    }
}

/// Parses an int literal as Go's strconv.ParseInt with base 0.
fn parse_int_literal(literal: &str) -> Option<i64> {
    let lowered = literal.to_ascii_lowercase().replace('_', "");
    let (digits, radix) = if let Some(rest) = lowered.strip_prefix("0x") {
        (rest, 16)
    } else if let Some(rest) = lowered.strip_prefix("0o") {
        (rest, 8)
    } else if let Some(rest) = lowered.strip_prefix("0b") {
        (rest, 2)
    } else if lowered.len() > 1 && lowered.starts_with('0') {
        (&lowered[1..], 8)
    } else {
        (lowered.as_str(), 10)
    };
    if digits.is_empty() || digits.starts_with(['+', '-']) {
        return None;
    }
    i64::from_str_radix(digits, radix).ok()
}

fn is_null(expr: &Node<'_>) -> bool {
    let Node::ExprConstFetch(constant) = expr else {
        return false;
    };
    single_name_part(constant.r#const.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("null"))
}

/// The parameter type a literal default allows.
fn literal_type(expr: &Node<'_>) -> Option<&'static str> {
    match expr {
        Node::ScalarString(_) => Some("string"),
        Node::ScalarLnumber(_) => Some("int"),
        Node::ScalarDnumber(_) => Some("float"),
        Node::ExprArray(_) => Some("array"),
        Node::ExprConstFetch(constant) if is_boolean_constant(constant) => Some("bool"),
        _ => None,
    }
}

/// Whether the attribute leaves an argument value out: absent, null or an empty string.
fn is_empty(expr: Option<&Node<'_>>) -> bool {
    let Some(expr) = expr else {
        return true;
    };
    if is_null(expr) {
        return true;
    }
    let Node::ScalarString(literal) = expr else {
        return false;
    };
    decoded(literal.value).is_some_and(|value| value.is_empty())
}

/// Rector's naming of the parameter: lowercased, then words split on `-`, `_` and spaces joined in camel case.
fn camel_case(value: &str) -> String {
    let lowered = value.to_lowercase();
    let mut result = String::new();
    for (index, word) in lowered
        .split(['-', '_', ' '])
        .filter(|word| !word.is_empty())
        .enumerate()
    {
        if index == 0 {
            result.push_str(word);
            continue;
        }
        let mut characters = word.chars();
        if let Some(first) = characters.next() {
            result.extend(first.to_uppercase());
            result.push_str(characters.as_str());
        }
    }
    result
}

/// Whether the text matches `^[A-Za-z_][A-Za-z0-9_]*$`.
fn is_identifier(value: &str) -> bool {
    let mut bytes = value.bytes();
    bytes
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn variable_name<'a>(node: Option<&Node<'a>>) -> &'a str {
    match node {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()).unwrap_or_default(),
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::InvokableCommandInputAttribute;
    use rustor_base::testing::assert_rule;

    #[test]
    fn command_with_io() {
        assert_rule(
            &InvokableCommandInputAttribute,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
use Symfony\Component\Console\Style\SymfonyStyle;
#[AsCommand('app:my-command')]
final class MyCommand extends Command
{
    protected function execute(InputInterface $input, OutputInterface $output): int
    {
        $io = new SymfonyStyle($input, $output);
        $io->info('Great success!');
        return 1;
    }
}"#,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
use Symfony\Component\Console\Style\SymfonyStyle;
#[AsCommand('app:my-command')]
final class MyCommand
{
    public function __invoke(\Symfony\Component\Console\Style\SymfonyStyle $io): int
    {
        $io->info('Great success!');
        return 1;
    }
}"#,
        );
    }

    #[test]
    fn name_from_constant() {
        assert_rule(
            &InvokableCommandInputAttribute,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
#[AsCommand(
    name: 'app:hello',
    description: 'Greet the user.',
)]
class NameFromConstant extends Command
{
    private const string ARGUMENT_NAME = 'name';
    #[\Override]
    protected function configure(): void
    {
        $this->addArgument(self::ARGUMENT_NAME, InputArgument::OPTIONAL, 'The name of the person to greet.');
    }
    #[\Override]
    protected function execute(InputInterface $input, OutputInterface $output): int
    {
        $name = $input->getArgument(self::ARGUMENT_NAME);
        $output->writeln("Hello {$name}!");
        return Command::SUCCESS;
    }
}"#,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
#[AsCommand(
    name: 'app:hello',
    description: 'Greet the user.',
)]
class NameFromConstant
{
    private const string ARGUMENT_NAME = 'name';
    public function __invoke(
        #[\Symfony\Component\Console\Attribute\Argument(name: self::ARGUMENT_NAME, description: 'The name of the person to greet.')]
        ?string $name,
        OutputInterface $output
    ): int
    {
        $name = $name;
        $output->writeln("Hello {$name}!");
        return Command::SUCCESS;
    }
}"#,
        );
    }

    #[test]
    fn reads_a_hyphenated_name_through_its_camel_case_parameter() {
        assert_rule(
            &InvokableCommandInputAttribute,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
#[AsCommand(
    name: 'app:hello',
)]
class NameWithHyphen extends Command
{
    protected function configure(): void
    {
        $this->addArgument('argument-with-hyphen', InputArgument::OPTIONAL, 'Argument description');
        $this->addOption('option-with-hyphen');
    }
    protected function execute(InputInterface $input, OutputInterface $output): int
    {
        $argument = $input->getArgument('argument-with-hyphen');
        $option = $input->getOption('option-with-hyphen');
        return Command::SUCCESS;
    }
}"#,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
#[AsCommand(
    name: 'app:hello',
)]
class NameWithHyphen
{
    public function __invoke(
        #[\Symfony\Component\Console\Attribute\Argument(name: 'argument-with-hyphen', description: 'Argument description')]
        ?string $argumentWithHyphen,
        #[\Symfony\Component\Console\Attribute\Option(name: 'option-with-hyphen')]
        $optionWithHyphen
    ): int
    {
        $argument = $argumentWithHyphen;
        $option = $optionWithHyphen;
        return Command::SUCCESS;
    }
}"#,
        );
    }

    #[test]
    fn optional_option_before_required() {
        assert_rule(
            &InvokableCommandInputAttribute,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputOption;
#[AsCommand(name: 'some_name')]
final class OptionalOptionBeforeRequired extends Command
{
    public function configure()
    {
        $this->addOption('option', 'o', InputOption::VALUE_NONE, 'Option description');
        $this->addOption('another', 'a', InputOption::VALUE_REQUIRED, 'No default value');
    }
    public function execute(InputInterface $input, OutputInterface $output): int
    {
        $someOption = $input->getOption('option');
        $another = $input->getOption('another');
        // ...
        return 1;
    }
}"#,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputOption;
#[AsCommand(name: 'some_name')]
final class OptionalOptionBeforeRequired
{
    public function __invoke(
        #[\Symfony\Component\Console\Attribute\Option(name: 'another', shortcut: 'a', mode: InputOption::VALUE_REQUIRED, description: 'No default value')]
        $another,
        #[\Symfony\Component\Console\Attribute\Option(name: 'option', shortcut: 'o', mode: InputOption::VALUE_NONE, description: 'Option description')]
        bool $option = false
    ): int
    {
        $someOption = $option;
        $another = $another;
        // ...
        return 1;
    }
}"#,
        );
    }

    #[test]
    fn reads_a_constant_name_through_its_camel_case_parameter() {
        assert_rule(
            &InvokableCommandInputAttribute,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputOption;
#[AsCommand(name: 'some_name')]
final class OptionNameConstant extends Command
{
    private const ARGUMENT_NAME = 'some-argument';
    private const OPTION_NAME = 'some-option';
    public function configure()
    {
        $this->addArgument(self::ARGUMENT_NAME);
        $this->addOption(self::OPTION_NAME);
    }
    public function execute(InputInterface $input, OutputInterface $output): int
    {
        $someArgument = $input->getArgument(self::ARGUMENT_NAME);
        $someOption = $input->getOption(self::OPTION_NAME);
        // ...
        return 1;
    }
}"#,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputOption;
#[AsCommand(name: 'some_name')]
final class OptionNameConstant
{
    private const ARGUMENT_NAME = 'some-argument';
    private const OPTION_NAME = 'some-option';
    public function __invoke(
        #[\Symfony\Component\Console\Attribute\Argument(name: self::ARGUMENT_NAME)]
        ?string $someArgument,
        #[\Symfony\Component\Console\Attribute\Option(name: self::OPTION_NAME)]
        $someOption
    ): int
    {
        $someArgument = $someArgument;
        $someOption = $someOption;
        // ...
        return 1;
    }
}"#,
        );
    }

    #[test]
    fn some_command() {
        assert_rule(
            &InvokableCommandInputAttribute,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputOption;
#[AsCommand(name: 'some_name')]
final class SomeCommand extends Command
{
    public function configure()
    {
        $this->addArgument('argument', InputArgument::REQUIRED, 'Argument description');
        $this->addOption('option', 'o', InputOption::VALUE_NONE, 'Option description');
    }
    public function execute(InputInterface $input, OutputInterface $output): int
    {
        $someArgument = $input->getArgument('argument');
        $someOption = $input->getOption('option');
        // ...
        return 1;
    }
}"#,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputOption;
#[AsCommand(name: 'some_name')]
final class SomeCommand
{
    public function __invoke(
        #[\Symfony\Component\Console\Attribute\Argument(name: 'argument', description: 'Argument description')]
        string $argument,
        #[\Symfony\Component\Console\Attribute\Option(name: 'option', shortcut: 'o', mode: InputOption::VALUE_NONE, description: 'Option description')]
        bool $option = false
    ): int
    {
        $someArgument = $argument;
        $someOption = $option;
        // ...
        return 1;
    }
}"#,
        );
    }

    #[test]
    fn some_command_with_method_chaining() {
        assert_rule(
            &InvokableCommandInputAttribute,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputOption;
#[AsCommand(name: 'some_name')]
final class SomeCommandWithMethodChaining extends Command
{
    public function configure()
    {
        $this
            ->addArgument('argument', InputArgument::REQUIRED, 'Argument description')
            ->addOption('option', 'o', InputOption::VALUE_NONE, 'Option description');
    }
    public function execute(InputInterface $input, OutputInterface $output): int
    {
        $someArgument = $input->getArgument('argument');
        $someOption = $input->getOption('option');
        // ...
        return 1;
    }
}"#,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputOption;
#[AsCommand(name: 'some_name')]
final class SomeCommandWithMethodChaining
{
    public function __invoke(
        #[\Symfony\Component\Console\Attribute\Argument(name: 'argument', description: 'Argument description')]
        string $argument,
        #[\Symfony\Component\Console\Attribute\Option(name: 'option', shortcut: 'o', mode: InputOption::VALUE_NONE, description: 'Option description')]
        bool $option = false
    ): int
    {
        $someArgument = $argument;
        $someOption = $option;
        // ...
        return 1;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_configure_doing_more_than_adding_inputs_untouched() {
        assert_rule(
            &InvokableCommandInputAttribute,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputOption;
#[AsCommand(name: 'some_name')]
final class SomeCommandWithSetHelp extends Command
{
    protected function configure()
    {
        $this->setHelp('argument');
        $this->addArgument('argument', InputArgument::REQUIRED, 'Argument description');
        $this->addOption('option', 'o', InputOption::VALUE_NONE, 'Option description');
    }
    protected function execute(InputInterface $input, OutputInterface $output): int
    {
        $someArgument = $input->getArgument('argument');
        $someOption = $input->getOption('option');
        // ...
        return 1;
    }
}"#,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputOption;
#[AsCommand(name: 'some_name')]
final class SomeCommandWithSetHelp extends Command
{
    protected function configure()
    {
        $this->setHelp('argument');
        $this->addArgument('argument', InputArgument::REQUIRED, 'Argument description');
        $this->addOption('option', 'o', InputOption::VALUE_NONE, 'Option description');
    }
    protected function execute(InputInterface $input, OutputInterface $output): int
    {
        $someArgument = $input->getArgument('argument');
        $someOption = $input->getOption('option');
        // ...
        return 1;
    }
}"#,
        );
    }

    #[test]
    fn with_default_and_without_default_value() {
        assert_rule(
            &InvokableCommandInputAttribute,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputOption;
#[AsCommand(name: 'some_name')]
final class WithDefaultAndWithoutDefaultValue extends Command
{
    protected function configure()
    {
        $this->addOption('option', 'o', InputOption::VALUE_NONE, 'Option description');
        $this->addOption('another', 'a', InputOption::VALUE_REQUIRED, 'No default value');
    }
    protected function execute(InputInterface $input, OutputInterface $output): int
    {
        $someOption = $input->getOption('option');
        $another = $input->getOption('another');
        $output->writeln('Using output too');
        // ...
        return 1;
    }
}"#,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputOption;
#[AsCommand(name: 'some_name')]
final class WithDefaultAndWithoutDefaultValue
{
    public function __invoke(
        #[\Symfony\Component\Console\Attribute\Option(name: 'another', shortcut: 'a', mode: InputOption::VALUE_REQUIRED, description: 'No default value')]
        $another,
        OutputInterface $output,
        #[\Symfony\Component\Console\Attribute\Option(name: 'option', shortcut: 'o', mode: InputOption::VALUE_NONE, description: 'Option description')]
        bool $option = false
    ): int
    {
        $someOption = $option;
        $another = $another;
        $output->writeln('Using output too');
        // ...
        return 1;
    }
}"#,
        );
    }

    #[test]
    fn with_multiple_arguments_options_fluent() {
        assert_rule(
            &InvokableCommandInputAttribute,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputOption;
#[AsCommand(name: 'some_name')]
final class WithMultipleArgumentsOptionsFluent extends Command
{
    public function configure()
    {
        $this
            ->addArgument('argument1', InputArgument::REQUIRED, 'Argument1 description')
            ->addArgument('argument2', InputArgument::REQUIRED, 'Argument2 description')
            ->addOption('option1', 'o', InputOption::VALUE_NONE, 'Option1 description')
            ->addOption('option2', 'p', InputOption::VALUE_NONE, 'Option2 description')
        ;
    }
    public function execute(InputInterface $input, OutputInterface $output): int
    {
        $arg1 = $input->getArgument('argument1');
        $arg2 = $input->getArgument('argument2');
        $opt1 = $input->getOption('option1');
        $opt2 = $input->getOption('option2');
        // ...
        return 1;
    }
}"#,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputOption;
#[AsCommand(name: 'some_name')]
final class WithMultipleArgumentsOptionsFluent
{
    public function __invoke(
        #[\Symfony\Component\Console\Attribute\Argument(name: 'argument1', description: 'Argument1 description')]
        string $argument1,
        #[\Symfony\Component\Console\Attribute\Argument(name: 'argument2', description: 'Argument2 description')]
        string $argument2,
        #[\Symfony\Component\Console\Attribute\Option(name: 'option1', shortcut: 'o', mode: InputOption::VALUE_NONE, description: 'Option1 description')]
        bool $option1 = false,
        #[\Symfony\Component\Console\Attribute\Option(name: 'option2', shortcut: 'p', mode: InputOption::VALUE_NONE, description: 'Option2 description')]
        bool $option2 = false
    ): int
    {
        $arg1 = $argument1;
        $arg2 = $argument2;
        $opt1 = $option1;
        $opt2 = $option2;
        // ...
        return 1;
    }
}"#,
        );
    }

    #[test]
    fn with_multiple_arguments_options_no_fluent() {
        assert_rule(
            &InvokableCommandInputAttribute,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputOption;
#[AsCommand(name: 'some_name')]
final class WithMultipleArgumentsOptionsNotFluent extends Command
{
    public function configure()
    {
        $this
            ->addArgument('argument1', InputArgument::REQUIRED, 'Argument1 description');
        $this
            ->addArgument('argument2', InputArgument::REQUIRED, 'Argument2 description');
        $this
            ->addOption('option1', 'o', InputOption::VALUE_NONE, 'Option1 description');
        $this
            ->addOption('option2', 'p', InputOption::VALUE_NONE, 'Option2 description');
        ;
    }
    public function execute(InputInterface $input, OutputInterface $output): int
    {
        $arg1 = $input->getArgument('argument1');
        $arg2 = $input->getArgument('argument2');
        $opt1 = $input->getOption('option1');
        $opt2 = $input->getOption('option2');
        // ...
        return 1;
    }
}"#,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputOption;
#[AsCommand(name: 'some_name')]
final class WithMultipleArgumentsOptionsNotFluent
{
    public function __invoke(
        #[\Symfony\Component\Console\Attribute\Argument(name: 'argument1', description: 'Argument1 description')]
        string $argument1,
        #[\Symfony\Component\Console\Attribute\Argument(name: 'argument2', description: 'Argument2 description')]
        string $argument2,
        #[\Symfony\Component\Console\Attribute\Option(name: 'option1', shortcut: 'o', mode: InputOption::VALUE_NONE, description: 'Option1 description')]
        bool $option1 = false,
        #[\Symfony\Component\Console\Attribute\Option(name: 'option2', shortcut: 'p', mode: InputOption::VALUE_NONE, description: 'Option2 description')]
        bool $option2 = false
    ): int
    {
        $arg1 = $argument1;
        $arg2 = $argument2;
        $opt1 = $option1;
        $opt2 = $option2;
        // ...
        return 1;
    }
}"#,
        );
    }

    #[test]
    fn with_named_arg_mode_different_position() {
        assert_rule(
            &InvokableCommandInputAttribute,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Input\InputOption;
use Symfony\Component\Console\Output\OutputInterface;
#[AsCommand(
    name: 'ack:alarm',
    description: '',
)]
class WithNamedArgModeDifferentPosition extends Command
{
    protected function configure(): void
    {
        $this
            ->addOption(
                name: 'startDate',
                mode: InputOption::VALUE_REQUIRED,
                description: 'non empty description needed to reproduce the bug',
            );
    }
    protected function execute(InputInterface $input, OutputInterface $output): int
    {
        return Command::SUCCESS;
    }
}"#,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Input\InputOption;
use Symfony\Component\Console\Output\OutputInterface;
#[AsCommand(
    name: 'ack:alarm',
    description: '',
)]
class WithNamedArgModeDifferentPosition
{
    public function __invoke(
        #[\Symfony\Component\Console\Attribute\Option(name: 'startDate', mode: InputOption::VALUE_REQUIRED, description: 'non empty description needed to reproduce the bug')]
        $startdate
    ): int
    {
        return Command::SUCCESS;
    }
}"#,
        );
    }

    #[test]
    fn with_optional_argument() {
        assert_rule(
            &InvokableCommandInputAttribute,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputOption;
#[AsCommand(name: 'some_name')]
final class WithOptionalArgument extends Command
{
    protected function configure()
    {
        $this->addArgument('argument', InputArgument::OPTIONAL, 'Argument description');
        $this->addOption('option', 'o', InputOption::VALUE_NONE, 'Option description');
    }
    protected function execute(InputInterface $input, OutputInterface $output): int
    {
        $someArgument = $input->getArgument('argument');
        $someOption = $input->getOption('option');
        // ...
        return 1;
    }
}"#,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputOption;
#[AsCommand(name: 'some_name')]
final class WithOptionalArgument
{
    public function __invoke(
        #[\Symfony\Component\Console\Attribute\Argument(name: 'argument', description: 'Argument description')]
        ?string $argument,
        #[\Symfony\Component\Console\Attribute\Option(name: 'option', shortcut: 'o', mode: InputOption::VALUE_NONE, description: 'Option description')]
        bool $option = false
    ): int
    {
        $someArgument = $argument;
        $someOption = $option;
        // ...
        return 1;
    }
}"#,
        );
    }

    #[test]
    fn without_configure_method() {
        assert_rule(
            &InvokableCommandInputAttribute,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
#[AsCommand(name: 'some_name')]
final class WithoutConfigure extends Command
{
    protected function execute(InputInterface $input, OutputInterface $output): int
    {
        // ...
        return 1;
    }
}"#,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
#[AsCommand(name: 'some_name')]
final class WithoutConfigure
{
    public function __invoke(): int
    {
        // ...
        return 1;
    }
}"#,
        );
    }

    #[test]
    fn prints_invoke_on_the_line_after_the_statement_before_configure() {
        assert_rule(
            &InvokableCommandInputAttribute,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
#[AsCommand(name: 'some_name')]
final class NameFromConstant extends Command
{
    private const ARGUMENT_NAME = 'name';

    protected function configure(): void
    {
        $this->addArgument(self::ARGUMENT_NAME, InputArgument::OPTIONAL);
    }

    protected function execute(InputInterface $input, OutputInterface $output): int
    {
        $name = $input->getArgument(self::ARGUMENT_NAME);

        return 1;
    }
}"#,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
#[AsCommand(name: 'some_name')]
final class NameFromConstant
{
    private const ARGUMENT_NAME = 'name';
    public function __invoke(
        #[\Symfony\Component\Console\Attribute\Argument(name: self::ARGUMENT_NAME)]
        ?string $name
    ): int
    {
        $name = $name;
        return 1;
    }
}"#,
        );
    }

    #[test]
    fn with_override() {
        assert_rule(
            &InvokableCommandInputAttribute,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputOption;
#[AsCommand(name: 'some_name')]
final class WithOverride extends Command
{
    #[\Override]
    protected function configure()
    {
        $this->addArgument('argument', InputArgument::REQUIRED, 'Argument description');
        $this->addOption('option', 'o', InputOption::VALUE_NONE, 'Option description');
    }
    #[\Override]
    protected function execute(InputInterface $input, OutputInterface $output): int
    {
        $someArgument = $input->getArgument('argument');
        $someOption = $input->getOption('option');
        // ...
        return 1;
    }
}"#,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputOption;
#[AsCommand(name: 'some_name')]
final class WithOverride
{
    public function __invoke(
        #[\Symfony\Component\Console\Attribute\Argument(name: 'argument', description: 'Argument description')]
        string $argument,
        #[\Symfony\Component\Console\Attribute\Option(name: 'option', shortcut: 'o', mode: InputOption::VALUE_NONE, description: 'Option description')]
        bool $option = false
    ): int
    {
        $someArgument = $argument;
        $someOption = $option;
        // ...
        return 1;
    }
}"#,
        );
    }

    #[test]
    fn argument_with_default_value() {
        assert_rule(
            &InvokableCommandInputAttribute,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
#[AsCommand(
    name: 'app:hello',
)]
class ArgumentWithDefaultValue extends Command
{
    protected function configure(): void
    {
        $this->addArgument('first', InputArgument::OPTIONAL, null, 'optional value');
        $this->addArgument('second', InputArgument::REQUIRED, null, 'required value');
        $this->addOption('third', null, null, '', 'third value');
    }
    protected function execute(InputInterface $input, OutputInterface $output): int
    {
    }
}"#,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
#[AsCommand(
    name: 'app:hello',
)]
class ArgumentWithDefaultValue
{
    public function __invoke(
        #[\Symfony\Component\Console\Attribute\Argument(name: 'first')]
        ?string $first = 'optional value',
        #[\Symfony\Component\Console\Attribute\Argument(name: 'second')]
        string $second = 'required value',
        #[\Symfony\Component\Console\Attribute\Option(name: 'third')]
        string $third = 'third value'
    ): int
    {
    }
}"#,
        );
    }

    #[test]
    fn implicit_no_value_bool_option() {
        assert_rule(
            &InvokableCommandInputAttribute,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Input\InputOption;
use Symfony\Component\Console\Output\OutputInterface;
#[AsCommand(
    name: 'app:hello',
)]
class ImplicitNoValueBoolOption extends Command
{
    protected function configure(): void
    {
        $this->addOption('third', null, InputOption::VALUE_NONE);
    }
    protected function execute(InputInterface $input, OutputInterface $output): int
    {
    }
}"#,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Input\InputOption;
use Symfony\Component\Console\Output\OutputInterface;
#[AsCommand(
    name: 'app:hello',
)]
class ImplicitNoValueBoolOption
{
    public function __invoke(
        #[\Symfony\Component\Console\Attribute\Option(name: 'third', mode: InputOption::VALUE_NONE)]
        bool $third = false
    ): int
    {
    }
}"#,
        );
    }

    #[test]
    fn iterable_type_with_default_value() {
        assert_rule(
            &InvokableCommandInputAttribute,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
#[AsCommand(
    name: 'app:hello',
)]
class IterableTypeWithDefaultValue extends Command
{
    protected function configure(): void
    {
        $this->addArgument('iterable', InputArgument::REQUIRED | InputArgument::IS_ARRAY, null, ['many values']);
    }
    protected function execute(InputInterface $input, OutputInterface $output): int
    {
    }
}"#,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
#[AsCommand(
    name: 'app:hello',
)]
class IterableTypeWithDefaultValue
{
    public function __invoke(
        #[\Symfony\Component\Console\Attribute\Argument(name: 'iterable')]
        array $iterable = ['many values']
    ): int
    {
    }
}"#,
        );
    }

    #[test]
    fn match_scalar_type() {
        assert_rule(
            &InvokableCommandInputAttribute,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Input\InputOption;
use Symfony\Component\Console\Output\OutputInterface;
#[AsCommand(
    name: 'app:hello',
)]
class MatchScalarType extends Command
{
    protected function configure(): void
    {
        $this->addArgument('first', InputArgument::OPTIONAL, null, 100);
        $this->addArgument('second', InputArgument::REQUIRED, null, 200.5);
        $this->addOption('third', '', null, null, 200);
        $this->addOption('fourth', '', null, null, 400.5);
    }
    protected function execute(InputInterface $input, OutputInterface $output): int
    {
    }
}"#,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Input\InputOption;
use Symfony\Component\Console\Output\OutputInterface;
#[AsCommand(
    name: 'app:hello',
)]
class MatchScalarType
{
    public function __invoke(
        #[\Symfony\Component\Console\Attribute\Argument(name: 'first')]
        ?int $first = 100,
        #[\Symfony\Component\Console\Attribute\Argument(name: 'second')]
        float $second = 200.5,
        #[\Symfony\Component\Console\Attribute\Option(name: 'third')]
        int $third = 200,
        #[\Symfony\Component\Console\Attribute\Option(name: 'fourth')]
        float $fourth = 400.5
    ): int
    {
    }
}"#,
        );
    }

    #[test]
    fn option_with_array_type() {
        assert_rule(
            &InvokableCommandInputAttribute,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Input\InputOption;
use Symfony\Component\Console\Output\OutputInterface;
#[AsCommand(
    name: 'app:hello',
)]
class OptionWithOptionalValue extends Command
{
    protected function configure(): void
    {
        $this->addOption('some-array', null, InputOption::VALUE_IS_ARRAY, '', ['third value']);
        $this->addOption('no-default-array', null, InputOption::VALUE_IS_ARRAY);
    }
    protected function execute(InputInterface $input, OutputInterface $output): int
    {
    }
}"#,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputArgument;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Input\InputOption;
use Symfony\Component\Console\Output\OutputInterface;
#[AsCommand(
    name: 'app:hello',
)]
class OptionWithOptionalValue
{
    public function __invoke(
        #[\Symfony\Component\Console\Attribute\Option(name: 'no-default-array', mode: InputOption::VALUE_IS_ARRAY)]
        array $noDefaultArray,
        #[\Symfony\Component\Console\Attribute\Option(name: 'some-array', mode: InputOption::VALUE_IS_ARRAY)]
        array $someArray = ['third value']
    ): int
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_command_calling_an_inherited_method_untouched() {
        assert_rule(
            &InvokableCommandInputAttribute,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
#[AsCommand(name: 'some_name')]
final class SomeCommand extends Command
{
    protected function execute(InputInterface $input, OutputInterface $output): int
    {
        $output->writeln($this->getName());
        return 1;
    }
}"#,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
#[AsCommand(name: 'some_name')]
final class SomeCommand extends Command
{
    protected function execute(InputInterface $input, OutputInterface $output): int
    {
        $output->writeln($this->getName());
        return 1;
    }
}"#,
        );
    }

    #[test]
    fn leaves_an_undeclared_option_read_untouched() {
        assert_rule(
            &InvokableCommandInputAttribute,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
#[AsCommand(name: 'some_name')]
final class SomeCommand extends Command
{
    protected function execute(InputInterface $input, OutputInterface $output): int
    {
        $verbose = $input->getOption('verbose');
        return 1;
    }
}"#,
            r#"<?php
use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
#[AsCommand(name: 'some_name')]
final class SomeCommand extends Command
{
    protected function execute(InputInterface $input, OutputInterface $output): int
    {
        $verbose = $input->getOption('verbose');
        return 1;
    }
}"#,
        );
    }
}
