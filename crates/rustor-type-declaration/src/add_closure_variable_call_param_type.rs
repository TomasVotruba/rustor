//! Types an untyped parameter of a closure assigned to a local variable with
//! the class every call through that variable passes at its position.
//!
//! As in Rector, only calls in the closure's own declaring scope count, and
//! each argument must be a `new` or a variable proven to hold one class: a
//! parameter typed by a bare class name, or a local assigned one `new`. A
//! closure passed on as a callable is called with unknown arguments, so it
//! stays untyped.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Arena, ExprClosure, ExprFunctionCall, Node, Parameter};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, identifier_name};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::scope::{self, Scope};
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::types::{FileTypes, Types};
use rustor_base::rule::internal::variablescope::{count_variable, has_hidden_access};

/// Types a closure parameter from the class every call through its variable passes.
#[derive(Default)]
pub struct AddClosureVariableCallParamType;

impl AddClosureVariableCallParamType {
    pub fn new() -> Self {
        AddClosureVariableCallParamType
    }
}

impl Rule for AddClosureVariableCallParamType {
    fn name(&self) -> &'static str {
        "add-closure-variable-call-param-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        // a typed closure parameter proves the class of an argument in a closure
        // nested in it, so repeat until nothing changes, as typing in walk order does
        let mut changed = false;
        loop {
            let decisions = decide(root);
            if decisions.is_empty() {
                return changed;
            }
            changed = true;
            apply_types(context.arena, root, &decisions);
        }
    }
}

/// Parameter address -> the class to declare.
type Decisions = HashMap<usize, String>;

fn decide(root: &Node<'_>) -> Decisions {
    let mut call_scopes = HashMap::new();
    let mut functions = Vec::new();
    scope::walk(root, &mut |node, scope| match node {
        Node::ExprFunctionCall(call) => {
            call_scopes.insert(std::ptr::from_ref(&**call) as usize, scope.clone());
        }
        Node::StmtClassMethod(_) | Node::StmtFunction(_) | Node::ExprClosure(_) => functions.push(node),
        _ => {}
    });

    let typer = ClosureTyper {
        resolver: Types::new(FileTypes::alone(root), None),
        call_scopes,
    };
    let mut decisions = Decisions::new();
    for function in functions {
        typer.type_function(function, &mut decisions);
    }
    decisions
}

struct ClosureTyper<'t, 'a> {
    resolver: Types<'t>,
    call_scopes: HashMap<usize, Scope<'t, 'a>>,
}

impl<'t, 'a> ClosureTyper<'t, 'a> {
    fn type_function(&self, function: &'t Node<'a>, decisions: &mut Decisions) {
        let Some((body, parameters, uses)) = function_parts(function) else {
            return;
        };
        if body.iter().any(has_hidden_access) || declares_nested(body) {
            return;
        }
        for (name, closure) in assigned_closures(body) {
            if declares(parameters, name) || declares_use(uses, name) {
                continue;
            }
            if !is_passed_on(body, name, closure)
                && let Some(calls) = calls_through(body, name)
            {
                self.type_closure(closure, &calls, decisions);
            }
        }
    }

    /// Types each closure parameter every call passes one proven class.
    fn type_closure(&self, closure: &ExprClosure<'a>, calls: &[&'t ExprFunctionCall<'a>], decisions: &mut Decisions) {
        for (index, parameter) in closure.params.iter().flatten().enumerate() {
            let Node::Parameter(parameter) = parameter else {
                continue;
            };
            if parameter.r#type.is_some()
                || parameter.default_value.is_some()
                || parameter.ampersand_tkn.is_some()
                || parameter.variadic_tkn.is_some()
                || !matches!(parameter.var, Some(Node::ExprVariable(_)))
            {
                continue;
            }

            let mut class_name = String::new();
            for call in calls {
                let argument = match call.args.as_deref().unwrap_or_default().get(index) {
                    Some(Node::Argument(argument)) => argument.expr.as_ref(),
                    _ => None,
                };
                let scope = self.call_scopes.get(&(std::ptr::from_ref(*call) as usize));
                let argument_class = argument
                    .zip(scope)
                    .and_then(|(argument, scope)| self.argument_class(argument, scope));
                match argument_class {
                    Some(argument_class)
                        if class_name.is_empty() || class_name.eq_ignore_ascii_case(&argument_class) =>
                    {
                        class_name = argument_class;
                    }
                    _ => {
                        class_name.clear();
                        break;
                    }
                }
            }
            if !class_name.is_empty() {
                decisions.insert(std::ptr::from_ref(&**parameter) as usize, class_name);
            }
        }
    }

    /// The one class an argument is an instance of: a `new` of a named class, a
    /// parameter typed by a bare class name with no default, or a local assigned
    /// a single `new`.
    fn argument_class(&self, argument: &Node<'_>, scope: &Scope<'t, 'a>) -> Option<String> {
        match argument {
            Node::ExprNew(new) => {
                if matches!(new.class, Some(Node::StmtClass(_))) {
                    return None;
                }
            }
            Node::ExprVariable(variable) => {
                let name = identifier_name(variable.name.as_ref())?;
                if name == "$this" || !defined_by_name_or_new(scope.function?, name) {
                    return None;
                }
            }
            _ => return None,
        }
        let names = self.resolver.object_types(argument, scope)?;
        match names.as_slice() {
            [name] if !scope::is_anonymous_class(name) => Some(name.clone()),
            _ => None,
        }
    }
}

/// A function-like's statements, parameters and closure uses.
type FunctionParts<'t, 'a> = (&'t [Node<'a>], &'t [Node<'a>], &'t [Node<'a>]);

fn function_parts<'t, 'a>(function: &'t Node<'a>) -> Option<FunctionParts<'t, 'a>> {
    match function {
        Node::StmtClassMethod(method) => {
            let Some(Node::StmtStmtList(list)) = &method.stmt else {
                return None;
            };
            Some((
                list.stmts.as_deref().unwrap_or_default(),
                method.params.as_deref().unwrap_or_default(),
                &[],
            ))
        }
        Node::StmtFunction(function) => Some((
            function.stmts.as_deref().unwrap_or_default(),
            function.params.as_deref().unwrap_or_default(),
            &[],
        )),
        Node::ExprClosure(closure) => Some((
            closure.stmts.as_deref().unwrap_or_default(),
            closure.params.as_deref().unwrap_or_default(),
            closure.uses.as_deref().unwrap_or_default(),
        )),
        _ => None,
    }
}

/// Whether the variable is a parameter of function typed by a bare class name
/// with no default, or is not a parameter and every assignment to it in
/// function's own body is a `new`.
fn defined_by_name_or_new(function: &Node<'_>, name: &str) -> bool {
    let Some((body, parameters, _)) = function_parts(function) else {
        return false;
    };
    for parameter in parameters {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        if variable_name(parameter.var.as_ref()) != name {
            continue;
        }
        return matches!(
            parameter.r#type,
            Some(Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_))
        ) && parameter.default_value.is_none();
    }

    let mut assigned = false;
    let mut all_new = true;
    inspect_own_scope(body, &mut |node| {
        if let Node::ExprAssign(assign) = node
            && variable_name(assign.var.as_ref()) == name
        {
            assigned = true;
            if !matches!(assign.expr, Some(Node::ExprNew(_))) {
                all_new = false;
            }
        }
    });
    assigned && all_new
}

/// Each variable the body's own scope assigns a closure, dropping a variable
/// assigned more than one.
fn assigned_closures<'t, 'a>(body: &'t [Node<'a>]) -> Vec<(&'t str, &'t ExprClosure<'a>)> {
    let mut closures: Vec<(&'t str, &'t ExprClosure<'a>)> = Vec::new();
    let mut seen = HashSet::new();
    inspect_own_scope(body, &mut |node| {
        let Node::ExprAssign(assign) = node else {
            return;
        };
        let Some(Node::ExprClosure(closure)) = &assign.expr else {
            return;
        };
        let name = variable_name(assign.var.as_ref());
        if name.is_empty() {
            return;
        }
        if !seen.insert(name) {
            closures.retain(|(each, _)| *each != name);
            return;
        }
        closures.push((name, closure));
    });
    closures
}

/// Whether the body reads the variable other than by calling it, or in a closure or arrow function that takes it over.
fn is_passed_on<'a>(body: &[Node<'a>], name: &str, own_closure: &ExprClosure<'a>) -> bool {
    let is_named = |node: Option<&Node<'a>>| variable_name(node) == name;
    let mut mentions = 0;
    let mut passed_on = false;
    inspect_own_scope(body, &mut |node| match node {
        Node::ExprVariable(_) if is_named(Some(node)) => mentions += 1,
        Node::ExprFunctionCall(call) if is_named(call.function.as_ref()) => mentions -= 1,
        Node::ExprAssign(assign)
            if is_named(assign.var.as_ref()) && matches!(assign.expr, Some(Node::ExprClosure(_))) =>
        {
            mentions -= 1;
        }
        Node::ExprClosure(closure) if !std::ptr::eq(&raw const **closure, own_closure) => {
            passed_on |= declares_use(closure.uses.as_deref().unwrap_or_default(), name);
        }
        Node::ExprArrowFunction(function) => {
            passed_on |= !declares(function.params.as_deref().unwrap_or_default(), name)
                && function
                    .expr
                    .as_ref()
                    .is_some_and(|expr| count_variable(expr, name) > 0);
        }
        _ => {}
    });
    passed_on || mentions != 0
}

/// The calls made through the variable in the body's own scope, when every one
/// passes plain positional arguments.
fn calls_through<'t, 'a>(body: &'t [Node<'a>], name: &str) -> Option<Vec<&'t ExprFunctionCall<'a>>> {
    let mut calls = Vec::new();
    let mut readable = true;
    inspect_own_scope(body, &mut |node| {
        let Node::ExprFunctionCall(call) = node else {
            return;
        };
        if variable_name(call.function.as_ref()) != name {
            return;
        }
        for argument in call.args.iter().flatten() {
            let Node::Argument(argument) = argument else {
                readable = false;
                continue;
            };
            if argument.name.is_some() || argument.variadic_tkn.is_some() || argument.placeholder_tkn.is_some() {
                readable = false;
            }
        }
        calls.push(&**call);
    });
    (readable && !calls.is_empty()).then_some(calls)
}

/// Visits the nodes of a body outside its nested closures and arrow functions,
/// which are visited themselves.
fn inspect_own_scope<'t, 'a>(body: &'t [Node<'a>], visit: &mut dyn FnMut(&'t Node<'a>)) {
    for statement in body {
        inspect(statement, &mut |node| {
            visit(node);
            !matches!(node, Node::ExprClosure(_) | Node::ExprArrowFunction(_))
        });
    }
}

/// Whether a body declares a function or a class-like.
fn declares_nested(body: &[Node<'_>]) -> bool {
    let mut found = false;
    for statement in body {
        inspect(statement, &mut |node| {
            found |= matches!(
                node,
                Node::StmtFunction(_)
                    | Node::StmtClass(_)
                    | Node::StmtInterface(_)
                    | Node::StmtTrait(_)
                    | Node::StmtEnum(_)
            );
            !found
        });
    }
    found
}

fn declares(parameters: &[Node<'_>], name: &str) -> bool {
    parameters.iter().any(
        |parameter| matches!(parameter, Node::Parameter(parameter) if variable_name(parameter.var.as_ref()) == name),
    )
}

fn declares_use(uses: &[Node<'_>], name: &str) -> bool {
    uses.iter()
        .any(|used| matches!(used, Node::ExprClosureUse(used) if variable_name(used.var.as_ref()) == name))
}

fn variable_name<'t>(node: Option<&Node<'t>>) -> &'t str {
    match node {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()).unwrap_or_default(),
        _ => "",
    }
}

fn apply_types<'a>(arena: &'a Arena, root: &mut Node<'a>, decisions: &Decisions) {
    inspect_mut(root, &mut |node| {
        if let Node::Parameter(parameter) = node
            && let Some(class_name) = decisions.get(&(std::ptr::from_ref::<Parameter<'a>>(parameter) as usize))
        {
            declare_class(arena, parameter, class_name);
        }
        true
    });
}

/// Declares `\Class` on the parameter, taking over the variable's leading trivia.
fn declare_class<'a>(arena: &'a Arena, parameter: &mut Parameter<'a>, class_name: &str) {
    let Some(Node::ExprVariable(variable)) = &mut parameter.var else {
        return;
    };
    let Some(Node::Identifier(name)) = &mut variable.name else {
        return;
    };
    let Some(name_token) = name.identifier_tkn else {
        return;
    };
    parameter.r#type = Some(fully_qualified_name(arena, class_name, name_token.free_floating));
    name.identifier_tkn = Some(tokens::with_trivia(arena, name_token, tokens::whitespace(arena, " ")));
}

#[cfg(test)]
mod tests {
    use super::AddClosureVariableCallParamType;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&AddClosureVariableCallParamType::new(), source, expected);
    }

    #[test]
    fn types_a_parameter_from_a_new_passed_by_the_call() {
        check(
            r"<?php
namespace App;

final class ObjectParam
{
    public function run(): void
    {
        $printItem = function ($item) {
            echo $item->name;
        };

        $printItem(new Item());
    }
}",
            r"<?php
namespace App;

final class ObjectParam
{
    public function run(): void
    {
        $printItem = function (\App\Item $item) {
            echo $item->name;
        };

        $printItem(new Item());
    }
}",
        );
    }

    #[test]
    fn types_parameters_from_a_typed_parameter_and_a_local_new() {
        check(
            r"<?php
namespace App;

function run(Item $given)
{
    $other = new Other();
    $handle = function ($first, $second) {
    };

    $handle($given, $other);
}",
            r"<?php
namespace App;

function run(Item $given)
{
    $other = new Other();
    $handle = function (\App\Item $first, \App\Other $second) {
    };

    $handle($given, $other);
}",
        );
    }

    #[test]
    fn skips_an_already_typed_parameter() {
        let source = r"<?php
final class SkipAlreadyTyped
{
    public function run(): void
    {
        $printItem = function (Item $item) {
        };

        $printItem(new Item());
    }
}";
        check(source, source);
    }

    #[test]
    fn skips_conflicting_classes_across_calls() {
        let source = r"<?php
final class SkipConflictingTypes
{
    public function run(): void
    {
        $printItem = function ($item) {
        };

        $printItem(new Item());
        $printItem(new Other());
    }
}";
        check(source, source);
    }

    #[test]
    fn skips_a_scalar_argument() {
        let source = r"<?php
final class SkipScalarArg
{
    public function run(): void
    {
        $printValue = function ($value) {
        };

        $printValue('hello');
    }
}";
        check(source, source);
    }

    #[test]
    fn skips_a_closure_passed_on() {
        let source = r"<?php
final class SkipEscaped
{
    public function run(array $items): void
    {
        $printItem = function ($item) {
        };

        $printItem(new Item());
        array_map($printItem, $items);
    }
}";
        check(source, source);
    }

    #[test]
    fn skips_a_nullable_parameter_passed_on() {
        let source = r"<?php
final class SkipNullable
{
    public function run(?Item $given): void
    {
        $printItem = function ($item) {
        };

        $printItem($given);
    }
}";
        check(source, source);
    }

    #[test]
    fn types_a_recursive_closure_from_its_outer_call_only() {
        check(
            r"<?php
final class RecursiveFormView
{
    public function setFormTheme(FormView $formView): void
    {
        $findThemes = function ($formView) use (&$findThemes): void {
            $child = $formView['child'];
            $findThemes($child);
        };

        $findThemes($formView);
    }
}",
            r"<?php
final class RecursiveFormView
{
    public function setFormTheme(FormView $formView): void
    {
        $findThemes = function (\FormView $formView) use (&$findThemes): void {
            $child = $formView['child'];
            $findThemes($child);
        };

        $findThemes($formView);
    }
}",
        );
    }
}
