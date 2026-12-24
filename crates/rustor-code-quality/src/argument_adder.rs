//! Adds a configured parameter to method declarations and the matching argument to their calls, a port of
//! Rector's ArgumentAdderRector. A declaration is changed only in a class proven the configured class or a
//! subtype; a call only when its receiver is proven such, and the called method is found to lack the parameter or
//! to default it differently. Unlike Rector, a call to a method no collected class declares is left alone - unless
//! the collected class and its ancestors are all known and none declares the method or `__call`, so the call fails
//! either way.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{
    Arena, Argument, ExprVariable, IntoNode, Node, Parameter, StmtClass, StmtClassMethod, Vec as ArenaVec,
};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;
use php_parser::{Config, parse};
use serde_json::Value;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::{Collector, Method};
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::configtype::{self, Type};
use rustor_base::rule::internal::literalvalue;
use rustor_base::rule::internal::nodeutil::{identifier, identifier_name, node_id};
use rustor_base::rule::internal::nodewalk::{self, inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::scope::{Scope, walk};
use rustor_base::rule::internal::tokens;

const ARGUMENT_ADDER_CLASS: &str = "Rector\\Arguments\\ValueObject\\ArgumentAdder";
const ARGUMENT_ADDER_WITHOUT_DEFAULT_VALUE_CLASS: &str =
    "Rector\\Arguments\\ValueObject\\ArgumentAdderWithoutDefaultValue";
const SCOPE_PARENT_CALL: &str = "parent_call";
const SCOPE_METHOD_CALL: &str = "method_call";

struct Addition {
    class: String,
    method: String,
    position: usize,
    name: String,
    /// None for ArgumentAdderWithoutDefaultValue.
    default_value: Option<literalvalue::Value>,
    /// The native type text, empty for none.
    type_name: String,
    r#type: Option<Type>,
    scope: String,
}

/// Adds the configured parameters and arguments.
#[derive(Default)]
pub struct ArgumentAdder {
    php_version: Option<Version>,
    registry: Option<Arc<Registry>>,
    signatures: Option<Arc<Collector>>,
    additions: Vec<Addition>,
}

impl ArgumentAdder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Also reads the parameters of methods declared in other files.
    pub fn with_collector(
        php_version: Option<Version>,
        registry: Option<Arc<Registry>>,
        signatures: Option<Arc<Collector>>,
    ) -> Self {
        ArgumentAdder {
            php_version,
            registry,
            signatures,
            additions: Vec::new(),
        }
    }

    /// Reads ArgumentAdder and ArgumentAdderWithoutDefaultValue objects.
    pub fn configure(&mut self, configuration: &str) -> Result<(), String> {
        let items: Vec<Value> = serde_json::from_str(configuration).map_err(|error| error.to_string())?;
        self.additions.clear();
        for item in &items {
            let field = |name: &str| item.get(name).and_then(Value::as_str).unwrap_or_default();
            let class = field("@class");
            if class != ARGUMENT_ADDER_CLASS && class != ARGUMENT_ADDER_WITHOUT_DEFAULT_VALUE_CLASS {
                return Err(format!("unsupported configuration {class:?}"));
            }
            let position = item
                .get("position")
                .and_then(Value::as_i64)
                .and_then(|position| usize::try_from(position).ok());
            let (class_name, method_name, argument_name) = (field("class"), field("method"), field("argumentName"));
            let Some(position) = position else {
                return Err(format!("incomplete argument addition {item}"));
            };
            // one without an argument name adds nothing, as in Rector
            if !class_name.is_empty() && !method_name.is_empty() && item.get("argumentName") == Some(&Value::Null) {
                continue;
            }
            if class_name.is_empty() || method_name.is_empty() || argument_name.is_empty() {
                return Err(format!("incomplete argument addition {item}"));
            }
            let mut addition = Addition {
                class: class_name.strip_prefix('\\').unwrap_or(class_name).to_string(),
                method: method_name.to_string(),
                position,
                name: argument_name.strip_prefix('$').unwrap_or(argument_name).to_string(),
                default_value: None,
                type_name: String::new(),
                r#type: read_type(item.get("argumentType"))?,
                scope: field("scope").to_string(),
            };
            if class == ARGUMENT_ADDER_CLASS {
                let default_value = item.get("argumentDefaultValue").unwrap_or(&Value::Null);
                addition.default_value = Some(literalvalue::from_json(default_value)?);
            }
            addition.type_name = addition
                .r#type
                .as_ref()
                .and_then(|configured| configured.param_text(self.php_version))
                .unwrap_or_default();
            self.additions.push(addition);
        }
        Ok(())
    }

    fn matching(&self, method_name: Option<&Node<'_>>) -> Vec<usize> {
        let Some(name) = identifier_name(method_name) else {
            return Vec::new();
        };
        (0..self.additions.len())
            .filter(|&index| name.eq_ignore_ascii_case(&self.additions[index].method))
            .collect()
    }
}

/// Reads the configured type, a mixed or return-only one is refused.
fn read_type(raw: Option<&Value>) -> Result<Option<Type>, String> {
    let Some(raw) = raw.filter(|raw| !raw.is_null()) else {
        return Ok(None);
    };
    configtype::parse(raw)
        .filter(|parsed| !parsed.members.iter().any(|member| member == "mixed") && parsed.param_text(None).is_some())
        .map(Some)
        .ok_or_else(|| format!("unsupported argument type {raw}"))
}

/// What a call does with one addition.
struct PlannedArgument<'a> {
    addition: usize,
    method: CalledMethod<'a>,
    /// For a `parent::` call, whether the enclosing override declares the parameter at its position, and its address.
    parent_call: Option<(bool, usize)>,
}

impl Rule for ArgumentAdder {
    fn name(&self) -> &'static str {
        "argument-adder"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self.additions.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;

        // declarations first, as Rector enters a class before the calls inside it
        let mut declarations: HashMap<usize, Vec<usize>> = HashMap::new();
        {
            let resolver = context.object_types(root, self.registry.as_deref());
            walk(root, &mut |node, scope| {
                let Node::StmtClass(class) = node else {
                    return;
                };
                for statement in class.stmts.iter().flatten() {
                    let Node::StmtClassMethod(method) = statement else {
                        continue;
                    };
                    for index in self.matching(method.name.as_ref()) {
                        if resolver.is_subtype(&scope.class_name, &self.additions[index].class) {
                            declarations.entry(node_id(statement)).or_default().push(index);
                        }
                    }
                }
            });
        }

        let mut plans: HashMap<usize, Vec<PlannedArgument<'a>>> = HashMap::new();
        {
            let resolver = context.object_types(root, self.registry.as_deref());
            let mut classes: HashMap<String, &StmtClass<'a>> = HashMap::new();
            let mut calls: Vec<(&Node<'a>, Scope<'_, 'a>)> = Vec::new();
            walk(root, &mut |node, scope| match node {
                Node::StmtClass(class) => {
                    classes.insert(scope.class_name.to_lowercase(), class);
                }
                Node::ExprMethodCall(_) | Node::ExprStaticCall(_) => calls.push((node, scope.clone())),
                _ => {}
            });
            let finder = MethodFinder {
                arena,
                classes: &classes,
                registry: self.registry.as_deref(),
                signatures: self.signatures.as_deref(),
            };
            for (node, scope) in &calls {
                let mut planned = Vec::new();
                match node {
                    Node::ExprMethodCall(call) => {
                        let Some(receiver_types) = call.var.as_ref().and_then(|var| resolver.object_types(var, scope))
                        else {
                            continue;
                        };
                        let [receiver] = receiver_types.as_slice() else {
                            continue;
                        };
                        for index in self.matching(call.method.as_ref()) {
                            let addition = &self.additions[index];
                            if resolver.is_subtype(receiver, &addition.class) {
                                planned.push(PlannedArgument {
                                    addition: index,
                                    method: finder.find(receiver, &addition.method),
                                    parent_call: None,
                                });
                            }
                        }
                    }
                    Node::ExprStaticCall(call) => {
                        if !is_parent(call.class.as_ref()) || scope.parent_name.is_empty() {
                            continue;
                        }
                        for index in self.matching(call.call.as_ref()) {
                            let addition = &self.additions[index];
                            if resolver.is_subtype(&scope.parent_name, &addition.class) {
                                planned.push(PlannedArgument {
                                    addition: index,
                                    method: finder.find(&scope.parent_name, &addition.method),
                                    parent_call: Some((
                                        declares_parameter(scope.function, addition),
                                        scope.function.map(node_id).unwrap_or_default(),
                                    )),
                                });
                            }
                        }
                    }
                    _ => {}
                }
                if !planned.is_empty() {
                    plans.insert(node_id(node), planned);
                }
            }
        }

        // the calls are planned against the methods as written, so an added parameter is passed too
        let mut added: HashSet<(usize, usize)> = HashSet::new();
        if !declarations.is_empty() {
            inspect_mut(root, &mut |node| {
                let method_address = node_id(node);
                if let Some(indexes) = declarations.get(&method_address)
                    && let Node::StmtClassMethod(method) = node
                {
                    for &index in indexes {
                        if add_parameter(arena, method, &self.additions[index]) {
                            added.insert((method_address, index));
                            changed = true;
                        }
                    }
                }
                true
            });
        }
        if plans.is_empty() {
            return changed;
        }

        inspect_mut(root, &mut |node| {
            let Some(planned) = plans.remove(&node_id(node)) else {
                return true;
            };
            let (arguments, separators) = match node {
                Node::ExprMethodCall(call) => (&mut call.args, &mut call.separator_tkns),
                Node::ExprStaticCall(call) => (&mut call.args, &mut call.separator_tkns),
                _ => return true,
            };
            for mut plan in planned {
                let addition = &self.additions[plan.addition];
                match plan.parent_call {
                    None => {
                        changed |= add_method_call_argument(arena, arguments, separators, addition, &mut plan.method);
                    }
                    Some((declared, function)) => {
                        if declared || added.contains(&(function, plan.addition)) {
                            changed |=
                                add_parent_call_argument(arena, arguments, separators, addition, &mut plan.method);
                        }
                    }
                }
            }
            true
        });
        changed
    }
}

fn is_parent(class: Option<&Node<'_>>) -> bool {
    matches!(class, Some(name @ Node::Name(_)) if resolved_name(name).is_some_and(|name| name.eq_ignore_ascii_case("parent")))
}

/// Whether the enclosing function is a method declaring the parameter at the configured position.
fn declares_parameter(function: Option<&Node<'_>>, addition: &Addition) -> bool {
    let Some(Node::StmtClassMethod(method)) = function else {
        return false;
    };
    let params = method.params.as_deref().unwrap_or_default();
    addition.position < params.len() && parameter_name(&params[addition.position]) == format!("${}", addition.name)
}

/// Adds the parameter at its position, or completes the one there with the configured type and default when it
/// already has the same name, and neither a different default nor a different type.
fn add_parameter<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>, addition: &Addition) -> bool {
    let param_count = method.params.as_ref().map_or(0, |params| params.len());
    if addition.position > param_count {
        return false;
    }
    let Some(mut built) = build_parameter(arena, addition) else {
        return false;
    };

    if addition.position == param_count {
        let separator_count = method.separator_tkns.as_ref().map_or(0, |separators| separators.len());
        if separator_count == param_count && param_count > 0 {
            return false;
        }
        if param_count > 0 {
            let last = method.params.as_deref().and_then(<[Node<'a>]>::last);
            if last
                .and_then(leading_token)
                .is_some_and(|leading| whitespace(leading).contains('\n'))
            {
                return false;
            }
            set_leading_trivia(arena, &mut built, tokens::whitespace(arena, " "));
            method
                .separator_tkns
                .get_or_insert_with(|| ArenaVec::new_in(arena))
                .push(tokens::char_token(arena, b','));
        } else {
            set_leading_trivia(arena, &mut built, None);
        }
        method.params.get_or_insert_with(|| ArenaVec::new_in(arena)).push(built);
        return true;
    }

    let Node::Parameter(built) = &mut built else {
        return false;
    };
    let Some(Node::Parameter(parameter)) = method
        .params
        .as_mut()
        .and_then(|params| params.get_mut(addition.position))
    else {
        return false;
    };
    if variable_name(parameter) != format!("${}", addition.name) {
        return false;
    }
    // attributes and flags stay, only the missing type and default are filled
    if parameter.ampersand_tkn.is_some() || parameter.variadic_tkn.is_some() || parameter.hooks.is_some() {
        return false;
    }
    if let Some(default_value) = &parameter.default_value {
        // a parameter without default in the configuration would lose its default
        let Some(configured) = &addition.default_value else {
            return false;
        };
        let written = literalvalue::from_expr(default_value);
        if written.is_none_or(|written| written.key != configured.key) {
            return false;
        }
    }
    if let Some(type_node) = &parameter.r#type
        && !addition
            .r#type
            .as_ref()
            .is_some_and(|configured| configtype::describe(type_node).is_some_and(|written| written.equal(configured)))
    {
        return false;
    }

    let mut changed = false;
    if parameter.r#type.is_none()
        && let Some(mut built_type) = built.r#type.take()
    {
        let Some(variable_token) = parameter.var.as_ref().and_then(leading_token) else {
            return false;
        };
        if leading_token(&built_type).is_none() {
            return false;
        }
        set_leading_trivia(arena, &mut built_type, variable_token.free_floating);
        if let Some(var) = &mut parameter.var {
            set_leading_trivia(arena, var, tokens::whitespace(arena, " "));
        }
        parameter.r#type = Some(built_type);
        changed = true;
    }
    if parameter.default_value.is_none() && built.default_value.is_some() {
        parameter.equal_tkn = built.equal_tkn;
        parameter.default_value = built.default_value.take();
        changed = true;
    }
    changed
}

/// Parses `type $name = default` fresh, so it carries its tokens.
fn build_parameter<'a>(arena: &'a Arena, addition: &Addition) -> Option<Node<'a>> {
    let mut code = format!("${}", addition.name);
    if !addition.type_name.is_empty() {
        code = format!("{} {code}", addition.type_name);
    }
    if let Some(default_value) = &addition.default_value {
        code = format!("{code} = {}", String::from_utf8_lossy(&default_value.code));
    }
    let Node::StmtFunction(function) = parse_statement(arena, &format!("<?php function f({code}) {{}}"))? else {
        return None;
    };
    let mut params = function.params.take()?;
    if params.len() != 1 {
        return None;
    }
    let parameter = params.pop()?;
    matches!(parameter, Node::Parameter(_)).then_some(parameter)
}

/// Parses a file holding one statement and returns it.
fn parse_statement<'a>(arena: &'a Arena, source: &str) -> Option<Node<'a>> {
    let source = arena.alloc_slice_copy(source.as_bytes());
    let parsed = parse(
        arena,
        source,
        Config {
            version: Some(Version::new(8, 4)),
        },
    )
    .ok()?;
    if !parsed.errors.is_empty() {
        return None;
    }
    let Some(Node::Root(root)) = parsed.root else {
        return None;
    };
    let mut statements = root.stmts.take()?;
    if statements.len() != 1 {
        return None;
    }
    statements.pop()
}

/// Passes the default value at the position, when the call does not pass it already and the called method is
/// found to lack the parameter or to default it differently.
fn add_method_call_argument<'a>(
    arena: &'a Arena,
    arguments: &mut Option<ArenaVec<'a, Node<'a>>>,
    separators: &mut Option<ArenaVec<'a, &'a Token<'a>>>,
    addition: &Addition,
    method: &mut CalledMethod<'a>,
) -> bool {
    let Some(default_value) = &addition.default_value else {
        return false;
    };
    if !addition.scope.is_empty() && addition.scope != SCOPE_METHOD_CALL {
        return false;
    }
    let Some(named) = call_shape(arguments.as_deref(), separators.as_deref(), addition) else {
        return false;
    };
    if !method.needs_argument(addition) {
        return false;
    }
    let Some(value) = literalvalue::expr(arena, default_value) else {
        return false;
    };
    append_argument(arena, arguments, separators, addition, named, value, method)
}

/// Forwards the parameter to a `parent::` call, from an override that declares it at the same position.
fn add_parent_call_argument<'a>(
    arena: &'a Arena,
    arguments: &mut Option<ArenaVec<'a, Node<'a>>>,
    separators: &mut Option<ArenaVec<'a, &'a Token<'a>>>,
    addition: &Addition,
    method: &mut CalledMethod<'a>,
) -> bool {
    if addition.default_value.is_none() || (!addition.scope.is_empty() && addition.scope != SCOPE_PARENT_CALL) {
        return false;
    }
    let Some(named) = call_shape(arguments.as_deref(), separators.as_deref(), addition) else {
        return false;
    };
    let argument_count = arguments.as_ref().map_or(0, |arguments| arguments.len());
    if method.found || method.parameter_count >= 0 {
        if !method.needs_argument(addition) {
            return false;
        }
    } else if named || addition.position != argument_count {
        // an unknown parent may lack the named parameter, or the defaults of a gap
        return false;
    }
    let variable = ExprVariable {
        name: Some(identifier(arena, TokenId::T_VARIABLE, &format!("${}", addition.name))),
        ..Default::default()
    }
    .node(arena);
    append_argument(arena, arguments, separators, addition, named, variable, method)
}

/// Whether the call takes the argument, and whether it goes in named: a call already passing it, by position or
/// name, does not; neither does one with a spread, a placeholder, a trailing comma or arguments on several lines.
fn call_shape(arguments: Option<&[Node<'_>]>, separators: Option<&[&Token<'_>]>, addition: &Addition) -> Option<bool> {
    let arguments = arguments.unwrap_or_default();
    if !arguments.is_empty() && separators.unwrap_or_default().len() == arguments.len() {
        return None;
    }
    let mut first_named = None;
    for (index, node) in arguments.iter().enumerate() {
        let Node::Argument(argument) = node else {
            return None;
        };
        if argument.variadic_tkn.is_some() || argument.placeholder_tkn.is_some() || argument.expr.is_none() {
            return None;
        }
        if leading_token(node).is_some_and(|leading| whitespace(leading).contains('\n')) {
            return None;
        }
        let Some(name) = &argument.name else {
            continue;
        };
        first_named.get_or_insert(index);
        if identifier_name(Some(name)) == Some(addition.name.as_str()) {
            return None;
        }
    }
    match first_named {
        Some(first_named) => (addition.position >= first_named).then_some(true),
        None => (addition.position >= arguments.len()).then_some(false),
    }
}

fn append_argument<'a>(
    arena: &'a Arena,
    arguments: &mut Option<ArenaVec<'a, Node<'a>>>,
    separators: &mut Option<ArenaVec<'a, &'a Token<'a>>>,
    addition: &Addition,
    named: bool,
    mut value: Node<'a>,
    method: &mut CalledMethod<'a>,
) -> bool {
    let argument_count = arguments.as_ref().map_or(0, |arguments| arguments.len());
    let mut added = Vec::new();
    if !named {
        for index in argument_count..addition.position {
            let Some(gap_default) = method.parameter_default(index) else {
                return false;
            };
            added.push(
                Argument {
                    expr: Some(gap_default),
                    ..Default::default()
                }
                .node(arena),
            );
        }
    }
    let argument = if named {
        set_leading_trivia(arena, &mut value, tokens::whitespace(arena, " "));
        Argument {
            name: Some(identifier(arena, TokenId::T_STRING, &addition.name)),
            colon_tkn: Some(tokens::char_token(arena, b':')),
            expr: Some(value),
            ..Default::default()
        }
    } else {
        Argument {
            expr: Some(value),
            ..Default::default()
        }
    };
    added.push(argument.node(arena));

    let arguments = arguments.get_or_insert_with(|| ArenaVec::new_in(arena));
    for mut item in added {
        if arguments.is_empty() {
            set_leading_trivia(arena, &mut item, None);
        } else {
            set_leading_trivia(arena, &mut item, tokens::whitespace(arena, " "));
            separators
                .get_or_insert_with(|| ArenaVec::new_in(arena))
                .push(tokens::char_token(arena, b','));
        }
        arguments.push(item);
    }
    true
}

/// A parameter of a called method: whether it is a parameter node at all, and its default, cloned, with the key
/// it compares by.
struct CalledParameter<'a> {
    is_parameter: bool,
    default: Option<Node<'a>>,
    default_key: Option<String>,
}

/// What is known of the method a call reaches: its declaration when the file holds it, else its parameters when
/// another file declares it, else its parameter count from the registry, -1 when unknown.
struct CalledMethod<'a> {
    found: bool,
    parameters: Vec<CalledParameter<'a>>,
    parameter_count: i64,
}

impl<'a> CalledMethod<'a> {
    fn unknown() -> Self {
        CalledMethod {
            found: false,
            parameters: Vec::new(),
            parameter_count: -1,
        }
    }

    fn with_count(parameter_count: usize) -> Self {
        CalledMethod {
            parameter_count: i64::try_from(parameter_count).unwrap_or(i64::MAX),
            ..Self::unknown()
        }
    }

    fn found(parameters: Vec<CalledParameter<'a>>) -> Self {
        CalledMethod {
            found: true,
            parameters,
            parameter_count: 0,
        }
    }

    /// Mirrors Rector's check against the called method: it lacks the parameter, or defaults it to another value.
    fn needs_argument(&self, addition: &Addition) -> bool {
        if !self.found {
            return self.parameter_count >= 0
                && i64::try_from(addition.position).unwrap_or(i64::MAX) >= self.parameter_count;
        }
        let Some(parameter) = self.parameters.get(addition.position) else {
            return true;
        };
        if !parameter.is_parameter || parameter.default.is_none() {
            return false;
        }
        let (Some(written), Some(configured)) = (&parameter.default_key, &addition.default_value) else {
            return false;
        };
        *written != configured.key
    }

    fn parameter_default(&mut self, index: usize) -> Option<Node<'a>> {
        if !self.found {
            return None;
        }
        let parameter = self.parameters.get_mut(index)?;
        if !parameter.is_parameter {
            return None;
        }
        parameter.default.take()
    }
}

struct MethodFinder<'f, 'c, 'a> {
    arena: &'a Arena,
    classes: &'f HashMap<String, &'c StmtClass<'a>>,
    registry: Option<&'f Registry>,
    signatures: Option<&'f Collector>,
}

impl<'a> MethodFinder<'_, '_, 'a> {
    /// Looks the method up the class chain the file declares, and falls back to the project's signatures and the
    /// registry's parameter count once the chain leaves the file.
    fn find(&self, class_name: &str, method_name: &str) -> CalledMethod<'a> {
        let mut seen = HashSet::new();
        let mut current = class_name.to_string();
        while !current.is_empty() && seen.insert(current.to_lowercase()) {
            let Some(class) = self.classes.get(&current.to_lowercase()) else {
                break;
            };
            for statement in class.stmts.iter().flatten() {
                match statement {
                    Node::StmtTraitUse(_) => return CalledMethod::unknown(),
                    Node::StmtClassMethod(method)
                        if identifier_name(method.name.as_ref())
                            .is_some_and(|name| name.eq_ignore_ascii_case(method_name)) =>
                    {
                        return CalledMethod::found(self.declared_parameters(method));
                    }
                    _ => {}
                }
            }
            let Some(extends) = &class.extends else {
                break;
            };
            let extended = resolved_name(extends).unwrap_or_default();
            current = extended.strip_prefix('\\').unwrap_or(extended).to_string();
        }

        if current.is_empty() {
            return CalledMethod::unknown();
        }
        if let Some(signature) = self
            .signatures
            .and_then(|signatures| signatures.method(&current, method_name))
        {
            return match self.signature_parameters(signature) {
                Some(parameters) => CalledMethod::found(parameters),
                None => CalledMethod::unknown(),
            };
        }
        if let Some(names) = self
            .registry
            .and_then(|registry| registry.lookup_method_parameter_names(&current, method_name))
        {
            return CalledMethod::with_count(names.len());
        }
        // a call to a method nothing declares fails already, so the argument the configuration asks for changes
        // nothing at runtime
        if self
            .signatures
            .is_some_and(|signatures| signatures.proves_method_missing(&current, method_name))
        {
            return CalledMethod::with_count(0);
        }
        CalledMethod::unknown()
    }

    fn declared_parameters(&self, method: &StmtClassMethod<'a>) -> Vec<CalledParameter<'a>> {
        method
            .params
            .iter()
            .flatten()
            .map(|parameter| match parameter {
                Node::Parameter(parameter) => CalledParameter {
                    is_parameter: true,
                    default: parameter
                        .default_value
                        .as_ref()
                        .map(|default| nodewalk::clone(self.arena, default)),
                    default_key: parameter
                        .default_value
                        .as_ref()
                        .and_then(literalvalue::from_expr)
                        .map(|value| value.key),
                },
                _ => CalledParameter {
                    is_parameter: false,
                    default: None,
                    default_key: None,
                },
            })
            .collect()
    }

    /// Rebuilds the parameters of a method another file declares, each default parsed back from its source; none
    /// when a default is not a literal or a parameter is variadic.
    fn signature_parameters(&self, signature: &Method) -> Option<Vec<CalledParameter<'a>>> {
        let mut parameters = Vec::with_capacity(signature.params.len());
        for declared in &signature.params {
            if declared.variadic {
                return None;
            }
            let mut parameter = CalledParameter {
                is_parameter: true,
                default: None,
                default_key: None,
            };
            if declared.has_default {
                if declared.default_source.is_empty() {
                    return None;
                }
                let Node::StmtExpression(statement) =
                    parse_statement(self.arena, &format!("<?php {};", declared.default_source))?
                else {
                    return None;
                };
                let default = statement.expr.take()?;
                parameter.default_key = literalvalue::from_expr(&default).map(|value| value.key);
                parameter.default = Some(default);
            }
            parameters.push(parameter);
        }
        Some(parameters)
    }
}

fn parameter_name<'a>(node: &Node<'a>) -> &'a str {
    match node {
        Node::Parameter(parameter) => variable_name(parameter),
        _ => "",
    }
}

fn variable_name<'a>(parameter: &Parameter<'a>) -> &'a str {
    match &parameter.var {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()).unwrap_or_default(),
        _ => "",
    }
}

fn whitespace(carrier: &Token<'_>) -> String {
    carrier
        .free_floating
        .unwrap_or_default()
        .iter()
        .filter(|trivia| trivia.id == TokenId::T_WHITESPACE)
        .map(|trivia| String::from_utf8_lossy(trivia.bytes()).into_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, with_root};

    /// Stands in for the Source directory of Rector's fixtures, declared in another file and known through the
    /// registry.
    const SOURCES: &str = r"<?php
namespace Source;
class SomeContainerBuilder
{
    public function compile() {}
}
class SomeParentClient
{
    public function submit(\DomCrawlerForm $form, array $values = []) {}
}
class SomeClass {}
class MagicContainerBuilder extends SomeContainerBuilder
{
    public function __call($name, $arguments) {}
}
class OtherMultiArg
{
    public function thirdArgument($a = 1, $b = 2, $c = 3) {}
}";

    const ARRAY_TYPE: &str = r#"{"@class": "PHPStan\\Type\\ArrayType", "itemType": {"@class": "PHPStan\\Type\\MixedType"}, "keyType": {"@class": "PHPStan\\Type\\MixedType"}}"#;

    fn configuration() -> String {
        r#"[
	{"@class": "Rector\\Arguments\\ValueObject\\ArgumentAdder", "class": "Source\\SomeContainerBuilder", "method": "compile", "position": 0, "argumentName": "isCompiled", "argumentDefaultValue": false, "argumentType": null, "scope": null},
	{"@class": "Rector\\Arguments\\ValueObject\\ArgumentAdder", "class": "Source\\SomeContainerBuilder", "method": "addCompilerPass", "position": 2, "argumentName": "priority", "argumentDefaultValue": 0, "argumentType": {"@class": "PHPStan\\Type\\IntegerType"}, "scope": null},
	{"@class": "Rector\\Arguments\\ValueObject\\ArgumentAdder", "class": "Source\\SomeParentClient", "method": "submit", "position": 2, "argumentName": "serverParameters", "argumentDefaultValue": [], "argumentType": ARRAY_TYPE, "scope": "parent_call"},
	{"@class": "Rector\\Arguments\\ValueObject\\ArgumentAdder", "class": "Source\\SomeClass", "method": "withoutTypeOrDefaultValue", "position": 0, "argumentName": "arguments", "argumentDefaultValue": [], "argumentType": ARRAY_TYPE, "scope": null},
	{"@class": "Rector\\Arguments\\ValueObject\\ArgumentAdder", "class": "App\\SomeMultiArg", "method": "firstArgument", "position": 0, "argumentName": "a", "argumentDefaultValue": 4, "argumentType": null, "scope": null},
	{"@class": "Rector\\Arguments\\ValueObject\\ArgumentAdder", "class": "App\\SomeMultiArg", "method": "thirdArgument", "position": 2, "argumentName": "c", "argumentDefaultValue": 6, "argumentType": null, "scope": null},
	{"@class": "Rector\\Arguments\\ValueObject\\ArgumentAdder", "class": "Source\\OtherMultiArg", "method": "thirdArgument", "position": 2, "argumentName": "c", "argumentDefaultValue": 6, "argumentType": null, "scope": null},
	{"@class": "Rector\\Arguments\\ValueObject\\ArgumentAdder", "class": "App\\SomeMultiArg", "method": "unchanged", "position": 0, "argumentName": "a", "argumentDefaultValue": 1, "argumentType": null, "scope": null},
	{"@class": "Rector\\Arguments\\ValueObject\\ArgumentAdderWithoutDefaultValue", "class": "App\\WithoutDefaultValue", "method": "someMethod", "position": 0, "argumentName": "foo", "argumentType": ARRAY_TYPE, "scope": null}
]"#
        .replace("ARRAY_TYPE", ARRAY_TYPE)
    }

    fn rule(source: &str, configuration: &str) -> ArgumentAdder {
        let mut registry = Registry::new();
        with_root(SOURCES, |_, root| registry.collect(root));
        with_root(source, |_, root| registry.collect(root));
        let mut signatures = Collector::new();
        with_root(SOURCES, |_, root| signatures.collect(root));
        let mut rule = ArgumentAdder::with_collector(None, Some(Arc::new(registry)), Some(Arc::new(signatures)));
        if !configuration.is_empty() {
            rule.configure(configuration).expect("configure");
        }
        rule
    }

    fn check(source: &str, expected: &str) {
        assert_rule(&rule(source, &configuration()), source, expected);
    }

    #[test]
    fn fills_the_gap_defaults_of_a_method_declared_in_another_file() {
        check(
            r#"<?php
$multiArg = new \Source\OtherMultiArg();
$multiArg->thirdArgument(1);
$multiArg->thirdArgument(b: 1);"#,
            r#"<?php
$multiArg = new \Source\OtherMultiArg();
$multiArg->thirdArgument(1, 2, 6);
$multiArg->thirdArgument(b: 1, c: 6);"#,
        );
    }

    #[test]
    fn appends_the_parameter_to_a_declaration_in_a_subclass() {
        check(
            r#"<?php
class CustomContainerBuilder extends \Source\SomeContainerBuilder
{
    public function addCompilerPass($pass, $type)
    {
    }
}"#,
            r#"<?php
class CustomContainerBuilder extends \Source\SomeContainerBuilder
{
    public function addCompilerPass($pass, $type, int $priority = 0)
    {
    }
}"#,
        );
    }

    #[test]
    fn completes_the_type_and_default_of_a_parameter_already_there() {
        check(
            r#"<?php
class WithoutType extends \Source\SomeClass
{
    public function withoutTypeOrDefaultValue($arguments = [])
    {
    }
}
class WithoutDefault extends \Source\SomeClass
{
    public function withoutTypeOrDefaultValue(array $arguments)
    {
    }
}"#,
            r#"<?php
class WithoutType extends \Source\SomeClass
{
    public function withoutTypeOrDefaultValue(array $arguments = [])
    {
    }
}
class WithoutDefault extends \Source\SomeClass
{
    public function withoutTypeOrDefaultValue(array $arguments = [])
    {
    }
}"#,
        );
    }

    #[test]
    fn completes_a_parameter_keeping_its_attribute_and_visibility() {
        check(
            r#"<?php
class WithAttribute extends \Source\SomeClass
{
    public function withoutTypeOrDefaultValue(#[\SensitiveParameter] $arguments)
    {
    }
}
class Promoted extends \Source\SomeClass
{
    public function withoutTypeOrDefaultValue(private $arguments)
    {
    }
}"#,
            r#"<?php
class WithAttribute extends \Source\SomeClass
{
    public function withoutTypeOrDefaultValue(#[\SensitiveParameter] array $arguments = [])
    {
    }
}
class Promoted extends \Source\SomeClass
{
    public function withoutTypeOrDefaultValue(private array $arguments = [])
    {
    }
}"#,
        );
    }

    #[test]
    fn adds_a_parameter_without_default_value() {
        check(
            r#"<?php
namespace App;

class WithoutDefaultValue
{
    public function someMethod()
    {
    }
}"#,
            r#"<?php
namespace App;

class WithoutDefaultValue
{
    public function someMethod(array $foo)
    {
    }
}"#,
        );
    }

    #[test]
    fn skips_a_parameter_of_another_name_default_or_type() {
        let source = r#"<?php
class SkipAlreadyAdded extends \Source\SomeContainerBuilder
{
    public function addCompilerPass($pass, $type, int $priority = 10)
    {
    }
}
class SkipRenamed extends \Source\SomeContainerBuilder
{
    public function addCompilerPass($pass, $type, $order = 0)
    {
    }
}"#;
        check(source, source);
    }

    #[test]
    fn passes_the_default_to_a_call_whose_method_the_registry_shows_without_it() {
        check(
            r#"<?php
function create()
{
    $containerBuilder = new \Source\SomeContainerBuilder();
    $containerBuilder->compile();
}"#,
            r#"<?php
function create()
{
    $containerBuilder = new \Source\SomeContainerBuilder();
    $containerBuilder->compile(false);
}"#,
        );
    }

    #[test]
    fn fills_the_gap_with_the_defaults_of_the_called_method() {
        check(
            r#"<?php
namespace App;

class SomeMultiArg
{
    public function firstArgument($a = 1, $b = 2, $c = 3) {}
    public function thirdArgument($a = 1, $b = 2, $c = 3) {}
    public function unchanged($a = 1) {}
}
function run(SomeMultiArg $multiArg)
{
    $multiArg->thirdArgument(1);
}"#,
            r#"<?php
namespace App;

class SomeMultiArg
{
    public function firstArgument($a = 1, $b = 2, $c = 3) {}
    public function thirdArgument($a = 1, $b = 2, $c = 3) {}
    public function unchanged($a = 1) {}
}
function run(SomeMultiArg $multiArg)
{
    $multiArg->thirdArgument(1, 2, 6);
}"#,
        );
    }

    #[test]
    fn appends_a_named_argument_to_a_call_with_named_arguments() {
        check(
            r#"<?php
namespace App;

class SomeMultiArg
{
    public function firstArgument($a = 1, $b = 2, $c = 3) {}
    public function thirdArgument($a = 1, $b = 2, $c = 3) {}
    public function unchanged($a = 1) {}
}
function run(SomeMultiArg $multiArg)
{
    $multiArg->firstArgument(b: 1);
    $multiArg->firstArgument(a: 7);
}"#,
            r#"<?php
namespace App;

class SomeMultiArg
{
    public function firstArgument($a = 1, $b = 2, $c = 3) {}
    public function thirdArgument($a = 1, $b = 2, $c = 3) {}
    public function unchanged($a = 1) {}
}
function run(SomeMultiArg $multiArg)
{
    $multiArg->firstArgument(b: 1, a: 4);
    $multiArg->firstArgument(a: 7);
}"#,
        );
    }

    #[test]
    fn skips_a_call_whose_method_already_defaults_the_parameter_to_the_value() {
        let source = r#"<?php
namespace App;

class SomeMultiArg
{
    public function firstArgument($a = 1, $b = 2, $c = 3) {}
    public function thirdArgument($a = 1, $b = 2, $c = 3) {}
    public function unchanged($a = 1) {}
}
function run(SomeMultiArg $multiArg)
{
    $multiArg->unchanged();
}"#;
        check(source, source);
    }

    #[test]
    fn forwards_the_parameter_to_the_parent_call_of_an_override() {
        check(
            r#"<?php
class Scoped extends \Source\SomeParentClient
{
    public function submit(\DomCrawlerForm $form, array $values = [])
    {
        return parent::submit($form, $values);
    }

    public function selfie($form)
    {
        $self = new self();
        $self->submit($form);
    }
}"#,
            r#"<?php
class Scoped extends \Source\SomeParentClient
{
    public function submit(\DomCrawlerForm $form, array $values = [], array $serverParameters = [])
    {
        return parent::submit($form, $values, $serverParameters);
    }

    public function selfie($form)
    {
        $self = new self();
        $self->submit($form);
    }
}"#,
        );
    }

    #[test]
    fn passes_the_argument_to_a_call_of_a_method_changed_in_the_same_file() {
        let mut rule = ArgumentAdder::new();
        rule.configure(
            r#"[{"@class": "Rector\\Arguments\\ValueObject\\ArgumentAdder", "class": "Container", "method": "compile", "position": 0, "argumentName": "isCompiled", "argumentDefaultValue": false}]"#,
        )
        .expect("configuration");
        assert_rule(
            &rule,
            "<?php class Container { public function compile() {} } class Child extends Container { public function compile() { parent::compile(); } } function run(Container $container) { $container->compile(); }",
            "<?php class Container { public function compile($isCompiled = false) {} } class Child extends Container { public function compile($isCompiled = false) { parent::compile($isCompiled); } } function run(Container $container) { $container->compile(false); }",
        );
    }

    #[test]
    fn skips_an_unproven_receiver_a_method_call_may_serve_and_a_first_class_callable() {
        let source = r#"<?php
function run($containerBuilder, \Source\SomeContainerBuilder $known, \Source\MagicContainerBuilder $magic)
{
    $containerBuilder->compile();
    $magic->addCompilerPass('pass', 'type');
    $known->compile(...);
}"#;
        check(source, source);
    }

    #[test]
    fn adds_the_argument_to_a_call_of_a_method_the_known_class_proves_missing() {
        check(
            r#"<?php
function run(\Source\SomeContainerBuilder $known)
{
    $known->addCompilerPass('pass', 'type');
}"#,
            r#"<?php
function run(\Source\SomeContainerBuilder $known)
{
    $known->addCompilerPass('pass', 'type', 0);
}"#,
        );
    }

    #[test]
    fn apply_without_configuration() {
        let source = r"<?php (new \Source\SomeContainerBuilder())->compile();";
        assert_rule(&rule(source, ""), source, source);
    }

    #[test]
    fn adds_union_and_nullable_types() {
        let source = "<?php class A { public function one() {} public function two() {} public function three(null|string $x) {} public function four(?int $x) {} }";
        let configuration = r#"[
	{"@class": "Rector\\Arguments\\ValueObject\\ArgumentAdder", "class": "A", "method": "one", "position": 0, "argumentName": "x", "argumentDefaultValue": null, "argumentType": {"@class": "PHPStan\\Type\\UnionType", "types": [{"@class": "PHPStan\\Type\\ObjectType", "className": "App\\B"}, {"@class": "PHPStan\\Type\\NullType"}]}},
	{"@class": "Rector\\Arguments\\ValueObject\\ArgumentAdder", "class": "A", "method": "two", "position": 0, "argumentName": "x", "argumentDefaultValue": 1, "argumentType": {"@class": "PHPStan\\Type\\UnionType", "types": [{"@class": "PHPStan\\Type\\IntegerType"}, {"@class": "PHPStan\\Type\\StringType"}]}},
	{"@class": "Rector\\Arguments\\ValueObject\\ArgumentAdder", "class": "A", "method": "three", "position": 0, "argumentName": "x", "argumentDefaultValue": null, "argumentType": {"@class": "PHPStan\\Type\\UnionType", "types": [{"@class": "PHPStan\\Type\\StringType"}, {"@class": "PHPStan\\Type\\NullType"}]}},
	{"@class": "Rector\\Arguments\\ValueObject\\ArgumentAdder", "class": "A", "method": "four", "position": 0, "argumentName": "x", "argumentDefaultValue": null, "argumentType": {"@class": "PHPStan\\Type\\UnionType", "types": [{"@class": "PHPStan\\Type\\StringType"}, {"@class": "PHPStan\\Type\\NullType"}]}}
]"#;
        let mut rule = ArgumentAdder::new();
        rule.configure(configuration).expect("configuration");
        assert_rule(
            &rule,
            source,
            "<?php class A { public function one(?\\App\\B $x = null) {} public function two(int|string $x = 1) {} public function three(null|string $x = null) {} public function four(?int $x) {} }",
        );

        // no unions before PHP 8.0
        let mut rule = ArgumentAdder::with_collector(Some(Version::new(7, 4)), None, None);
        rule.configure(configuration).expect("configuration");
        assert_rule(
            &rule,
            source,
            "<?php class A { public function one(?\\App\\B $x = null) {} public function two($x = 1) {} public function three(null|string $x = null) {} public function four(?int $x) {} }",
        );
    }

    #[test]
    fn configure_leaves_out_an_addition_without_a_name() {
        let mut rule = ArgumentAdder::new();
        let configuration = r#"[{"@class": "Rector\\Arguments\\ValueObject\\ArgumentAdder", "class": "A", "method": "b", "position": 0, "argumentName": null, "argumentDefaultValue": null, "argumentType": null, "scope": "method_call"}]"#;
        rule.configure(configuration).expect("configure");
        let source = "<?php function f(A $a) { $a->b(); }";
        assert_rule(&rule, source, source);
    }

    #[test]
    fn configure_rejects_unsupported_type() {
        let mut rule = ArgumentAdder::new();
        let configuration = r#"[{"@class": "Rector\\Arguments\\ValueObject\\ArgumentAdder", "class": "A", "method": "b", "position": 0, "argumentName": "c", "argumentDefaultValue": null, "argumentType": {"@class": "PHPStan\\Type\\UnionType"}}]"#;
        assert!(rule.configure(configuration).is_err());
    }
}
