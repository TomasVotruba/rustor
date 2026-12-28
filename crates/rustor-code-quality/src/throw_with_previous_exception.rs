//! Passes the caught exception on when a catch block throws a new one:
//! `throw new RuntimeException('ups')` inside `catch (Throwable $e)` becomes
//! `throw new RuntimeException('ups', previous: $e)`, or positional
//! `('ups', 0, $e)` below PHP 8.0 that has no named arguments.
//! The constructor is read from the native exceptions and the project classes.
//! A catch without a variable gets `$e`, numbered when the name is taken.

use std::sync::Arc;

use php_parser::ast::{Arena, Argument, ExprMethodCall, ExprNew, Identifier, IntoNode, Node, Vec as ArenaVec};
use php_parser::token::TokenId;
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classsignature::{Collector, LiteralKind};
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{counted_name, safe_scope, variable as new_variable, variable_names};
use rustor_base::rule::internal::enumclass::int_literal;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{self, inspect_mut, set_leading_trivia};
use rustor_base::rule::internal::tokens::{self, Trivia};

/// The native classes, lowercased, constructed as
/// `($message = "", $code = 0, $previous = null)`.
const NATIVE_EXCEPTIONS: [&str; 25] = [
    "exception",
    "error",
    "runtimeexception",
    "logicexception",
    "badfunctioncallexception",
    "badmethodcallexception",
    "domainexception",
    "invalidargumentexception",
    "lengthexception",
    "outofrangeexception",
    "outofboundsexception",
    "overflowexception",
    "rangeexception",
    "underflowexception",
    "unexpectedvalueexception",
    "typeerror",
    "valueerror",
    "arithmeticerror",
    "divisionbyzeroerror",
    "argumentcounterror",
    "assertionerror",
    "compileerror",
    "parseerror",
    "unhandledmatcherror",
    "jsonexception",
];

/// Adds the caught exception as the previous one of a rethrown exception.
#[derive(Default)]
pub struct ThrowWithPreviousException {
    php_version: Option<Version>,
    collector: Option<Arc<Collector>>,
}

impl ThrowWithPreviousException {
    pub fn new(php_version: Option<Version>) -> Self {
        ThrowWithPreviousException {
            php_version,
            collector: None,
        }
    }

    /// The collector tells which project exceptions inherit a native constructor.
    pub fn with_collector(php_version: Option<Version>, collector: Arc<Collector>) -> Self {
        ThrowWithPreviousException {
            php_version,
            collector: Some(collector),
        }
    }

    /// Whether named arguments can be written.
    fn has_named_arguments(&self) -> bool {
        self.php_version
            .is_none_or(|version| !version.less(&Version::new(8, 0)))
    }

    /// The constructor parameters of the thrown class, none when its constructor is not known.
    fn constructor_parameters(&self, class: &Node<'_>) -> Option<Vec<ConstructorParameter>> {
        if is_native_exception(class) {
            return Some(native_parameters());
        }
        let collector = self.collector.as_deref()?;
        let name = resolved_name(class)?;
        if let Some(constructor) = collector.method(name, "__construct") {
            let parameters = constructor.params.iter().map(|parameter| ConstructorParameter {
                name: parameter.name.trim_start_matches('$').to_string(),
                is_throwable: is_throwable_type(collector, &parameter.r#type.text),
                accepts_string: accepts_string(&parameter.r#type.text),
                default_int: (parameter.has_default && parameter.default.kind == LiteralKind::Int)
                    .then(|| parameter.default.value.clone()),
            });
            return Some(parameters.collect());
        }
        collector
            .inherits_native_constructor(name, &NATIVE_EXCEPTIONS)
            .then(native_parameters)
    }
}

/// What the rule reads of a constructor parameter.
struct ConstructorParameter {
    name: String,
    is_throwable: bool,
    accepts_string: bool,
    default_int: Option<String>,
}

/// `($message = "", $code = 0, $previous = null)`
fn native_parameters() -> Vec<ConstructorParameter> {
    let parameter = |name: &str, is_throwable, default_int: Option<&str>| ConstructorParameter {
        name: name.to_string(),
        is_throwable,
        accepts_string: name == "message",
        default_int: default_int.map(str::to_string),
    };
    vec![
        parameter("message", false, None),
        parameter("code", false, Some("0")),
        parameter("previous", true, None),
    ]
}

/// Whether the declared type, lowercased, is one throwable class, nullable or not.
fn is_throwable_type(collector: &Collector, type_text: &str) -> bool {
    let name = type_text.strip_prefix('?').unwrap_or(type_text);
    let name = name
        .strip_suffix("|null")
        .or_else(|| name.strip_prefix("null|"))
        .unwrap_or(name);
    !name.is_empty() && !name.contains(['|', '&', '(']) && collector.is_subtype_of(name, "Throwable")
}

/// Whether the declared type, lowercased, takes a string, e.g. not `array $message`.
fn accepts_string(type_text: &str) -> bool {
    let name = type_text.strip_prefix('?').unwrap_or(type_text);
    name.is_empty()
        || name
            .split('|')
            .any(|part| matches!(part.trim(), "string" | "mixed" | "callable"))
}

impl Rule for ThrowWithPreviousException {
    fn name(&self) -> &'static str {
        "throw-with-previous-exception"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        self.refactor_scope(context.arena, root)
    }
}

impl ThrowWithPreviousException {
    /// Refactors the catches of scope, a function-like or the file, leaving nested functions to their own pass.
    fn refactor_scope<'a>(&self, arena: &'a Arena, scope: &mut Node<'a>) -> bool {
        let original = variable_names(scope);
        let safe = safe_scope(scope);
        let mut changed = false;
        let mut is_scope = true;
        inspect_mut(scope, &mut |node| {
            if std::mem::take(&mut is_scope) {
                return true;
            }
            match node {
                Node::StmtFunction(_) | Node::StmtClassMethod(_) | Node::ExprClosure(_) => {
                    changed |= self.refactor_scope(arena, node);
                    false
                }
                Node::StmtCatch(catch) => {
                    let statements = catch.stmts.as_deref_mut().unwrap_or_default();
                    match &catch.var {
                        Some(caught @ Node::ExprVariable(variable)) => {
                            let Some(name) = identifier_name(variable.name.as_ref()) else {
                                return true;
                            };
                            if !writes_variable(statements, name) {
                                changed |= self.refactor_catch(arena, statements, caught, name);
                            }
                        }
                        None if safe => {
                            let name = counted_name("e", &original);
                            let mut caught = new_variable(arena, &name);
                            set_leading_trivia(arena, &mut caught, tokens::whitespace(arena, " "));
                            if self.refactor_catch(arena, statements, &caught, &name) {
                                catch.var = Some(caught);
                                changed = true;
                            }
                        }
                        _ => {}
                    }
                    true
                }
                _ => true,
            }
        });
        changed
    }

    /// Passes the caught exception on to every throw of a catch body.
    fn refactor_catch<'a>(&self, arena: &'a Arena, statements: &mut [Node<'a>], caught: &Node<'a>, name: &str) -> bool {
        let mut changed = false;
        for statement in statements {
            nodewalk::inspect_mut(statement, &mut |child| {
                let new = match child {
                    Node::ExprClosure(_)
                    | Node::ExprArrowFunction(_)
                    | Node::StmtFunction(_)
                    | Node::StmtClass(_)
                    | Node::StmtCatch(_) => {
                        return false;
                    }
                    Node::StmtThrow(throw) => throw.expr.as_mut(),
                    Node::ExprThrow(throw) => throw.expr.as_mut(),
                    _ => None,
                };
                if let Some(Node::ExprNew(new)) = new
                    && let Some(parameters) = new.class.as_ref().and_then(|class| self.constructor_parameters(class))
                {
                    changed |= refactor_throw(arena, new, caught, name, &parameters, self.has_named_arguments());
                }
                true
            });
        }
        changed
    }
}

fn refactor_throw<'a>(
    arena: &'a Arena,
    new: &mut ExprNew<'a>,
    caught: &Node<'a>,
    caught_name: &str,
    parameters: &[ConstructorParameter],
    named_arguments: bool,
) -> bool {
    let argument_count = new.args.as_ref().map_or(0, |args| args.len());
    let separator_count = new.separator_tkns.as_ref().map_or(0, |separators| separators.len());
    if separator_count >= argument_count && argument_count > 0 {
        return false;
    }
    let Some(exception_position) = parameters.iter().position(|parameter| parameter.is_throwable) else {
        return false;
    };
    let arguments = new.args.get_or_insert_with(|| ArenaVec::new_in(arena));
    for argument in arguments.iter() {
        let Node::Argument(argument) = argument else {
            return false;
        };
        if argument.variadic_tkn.is_some() || argument.placeholder_tkn.is_some() {
            return false;
        }
    }
    // the exception is already passed
    if arguments.len() > exception_position {
        return false;
    }

    let has_parameter = |name: &str| parameters.iter().any(|parameter| parameter.name == name);
    let use_named = matches!(arguments.first(), Some(Node::Argument(first)) if first.name.is_some());
    if arguments.len() < 2 && (!has_parameter("code") || has_named_argument(arguments, "code")) {
        return false;
    }
    let named_previous = |arguments: &[Node<'_>]| {
        named_arguments && has_parameter("previous") && !has_named_argument(arguments, "previous")
    };

    // the caught code can be a string, e.g. from PDOException, so the default one is used
    let mut default_code = None;
    if arguments.len() < 2 && !named_previous(arguments) {
        let Some(code) = default_code_of(parameters) else {
            return false;
        };
        default_code = Some(code);
    }

    // a positional previous would have to fill the optional parameters before it
    if exception_position > arguments.len().max(2) && !named_arguments {
        return false;
    }

    let message_position = parameters
        .iter()
        .position(|parameter| parameter.name == "message" && parameter.accepts_string);

    let mut changed = false;
    if arguments.is_empty() {
        // the first parameter has another meaning, e.g. $retryAfter, so a named argument has to skip it
        if message_position != Some(0) && !named_previous(arguments) {
            return false;
        }
        match message_position {
            Some(0) => arguments.push(
                Argument {
                    expr: Some(method_call(arena, caught, "getMessage", false)),
                    ..Default::default()
                }
                .node(arena),
            ),
            Some(_) => {
                let message = method_call(arena, caught, "getMessage", true);
                arguments.push(new_argument(arena, message, "message", true));
            }
            None => {}
        }
        changed = true;
    } else if let Some(Node::Argument(first)) = arguments.first_mut()
        && argument_name(first) == "previous"
        && is_same_variable(first.expr.as_ref(), caught_name)
    {
        if message_position.is_none() {
            return false;
        }
        let trivia = first
            .name
            .as_ref()
            .and_then(nodewalk::leading_token)
            .and_then(|leading| leading.free_floating);
        first.name = Some(identifier(arena, "message", trivia));
        first.expr = Some(method_call(arena, caught, "getMessage", true));
        changed = true;
    }

    if arguments.len() < 2 {
        // the caught code belongs to another exception class, keep the new one's own code
        if named_previous(arguments) {
            arguments.push(new_argument(arena, variable(arena, caught, true), "previous", true));
            finish(arena, new);
            return true;
        }
        let Some(code) = default_code else {
            return false;
        };
        let mut code = int_literal(arena, code);
        set_leading_trivia(arena, &mut code, tokens::whitespace(arena, " "));
        arguments.push(new_argument(arena, code, "code", use_named));
        changed = true;
    }

    let second_is_previous =
        matches!(arguments.get(1), Some(Node::Argument(second)) if argument_name(second) == "previous");
    if second_is_previous {
        // previous is already passed, code is omitted on purpose
        if !changed {
            return false;
        }
    } else if has_parameter("previous") && !has_named_argument(arguments, "previous") {
        let named = use_named || exception_position > arguments.len();
        arguments.push(new_argument(arena, variable(arena, caught, true), "previous", named));
    } else if !changed {
        return false;
    }

    finish(arena, new);
    true
}

/// The integer default of a `$code` filled positionally right after the message.
fn default_code_of(parameters: &[ConstructorParameter]) -> Option<&str> {
    let position = parameters.iter().position(|parameter| parameter.name == "code")?;
    if position != 1 {
        return None;
    }
    parameters[position].default_int.as_deref()
}

/// Adds the missing commas and joins the arguments on one line.
fn finish<'a>(arena: &'a Arena, new: &mut ExprNew<'a>) {
    let argument_count = new.args.as_ref().map_or(0, |args| args.len());
    let separators = new.separator_tkns.get_or_insert_with(|| ArenaVec::new_in(arena));
    while separators.len() + 1 < argument_count {
        separators.push(tokens::char_token(arena, b','));
    }
    join_lines(arena, new);
}

/// Puts the arguments on one line, as Rector prints the whole `new` again.
fn join_lines<'a>(arena: &'a Arena, new: &mut ExprNew<'a>) {
    let has_comment = new
        .args
        .iter()
        .flatten()
        .any(|argument| !nodewalk::comment_text(argument).is_empty())
        || !nodewalk::token_comments(new.close_parenthesis_tkn).is_empty();
    if has_comment {
        return;
    }
    for (index, argument) in new.args.iter_mut().flatten().enumerate() {
        let trivia = if index == 0 {
            None
        } else {
            tokens::whitespace(arena, " ")
        };
        nodewalk::set_leading_trivia(arena, argument, trivia);
    }
    new.close_parenthesis_tkn = new
        .close_parenthesis_tkn
        .map(|token| tokens::with_trivia(arena, token, None));
}

fn is_native_exception(class: &Node<'_>) -> bool {
    if !matches!(class, Node::Name(_) | Node::NameFullyQualified(_)) {
        return false;
    }
    resolved_name(class).is_some_and(|resolved| {
        let name = resolved.strip_prefix('\\').unwrap_or(resolved).to_lowercase();
        NATIVE_EXCEPTIONS.contains(&name.as_str())
    })
}

fn argument_name<'a>(argument: &Argument<'a>) -> &'a str {
    identifier_name(argument.name.as_ref()).unwrap_or_default()
}

fn has_named_argument(arguments: &[Node<'_>], name: &str) -> bool {
    arguments
        .iter()
        .any(|argument| matches!(argument, Node::Argument(argument) if argument_name(argument) == name))
}

fn is_same_variable(expr: Option<&Node<'_>>, caught_name: &str) -> bool {
    matches!(expr, Some(Node::ExprVariable(variable)) if identifier_name(variable.name.as_ref()) == Some(caught_name))
}

/// Whether the catch body may assign the caught variable, so a later throw
/// would pass on something else.
fn writes_variable(statements: &[Node<'_>], name: &str) -> bool {
    let is_target = |target: &Option<Node<'_>>| match target {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()).is_none_or(|found| found == name),
        _ => false,
    };
    let is_list = |target: &Option<Node<'_>>| matches!(target, Some(Node::ExprList(_)));
    let mut written = false;
    for statement in statements {
        nodewalk::inspect(statement, &mut |node| {
            match node {
                Node::ExprAssign(typed) => written = written || is_target(&typed.var) || is_list(&typed.var),
                Node::ExprAssignReference(typed) => written = written || is_target(&typed.var),
                Node::ExprAssignCoalesce(typed) => written = written || is_target(&typed.var),
                Node::StmtForeach(typed) => {
                    written = written || is_target(&typed.var) || is_target(&typed.key) || is_list(&typed.var)
                }
                Node::StmtUnset(_) | Node::StmtGlobal(_) | Node::StmtStatic(_) => written = true,
                Node::StmtCatch(typed) => written = written || is_target(&typed.var),
                _ => {}
            }
            !written
        });
    }
    written
}

fn identifier<'a>(arena: &'a Arena, name: &str, trivia: Trivia<'a>) -> Node<'a> {
    let token = tokens::with_trivia(arena, tokens::token(arena, TokenId::T_STRING, name), trivia);
    Identifier {
        identifier_tkn: Some(token),
        value: token.value,
        ..Default::default()
    }
    .node(arena)
}

/// Copies the caught variable, led by a space when it follows a comma.
fn variable<'a>(arena: &'a Arena, caught: &Node<'a>, spaced: bool) -> Node<'a> {
    let mut clone = nodewalk::clone(arena, caught);
    let trivia = if spaced { tokens::whitespace(arena, " ") } else { None };
    nodewalk::set_leading_trivia(arena, &mut clone, trivia);
    clone
}

fn method_call<'a>(arena: &'a Arena, caught: &Node<'a>, method: &str, spaced: bool) -> Node<'a> {
    ExprMethodCall {
        var: Some(variable(arena, caught, spaced)),
        object_operator_tkn: Some(tokens::token(arena, TokenId::T_OBJECT_OPERATOR, "->")),
        method: Some(identifier(arena, method, None)),
        open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
        close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
        ..Default::default()
    }
    .node(arena)
}

fn new_argument<'a>(arena: &'a Arena, expr: Node<'a>, name: &str, named: bool) -> Node<'a> {
    if !named {
        return Argument {
            expr: Some(expr),
            ..Default::default()
        }
        .node(arena);
    }
    Argument {
        name: Some(identifier(arena, name, tokens::whitespace(arena, " "))),
        colon_tkn: Some(tokens::char_token(arena, b':')),
        expr: Some(expr),
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::version::Version;

    use super::ThrowWithPreviousException;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::{assert_rule, with_root};

    fn assert(source: &str, expected: &str) {
        assert_rule(&ThrowWithPreviousException::default(), source, expected);
    }

    fn assert_php74(source: &str, expected: &str) {
        assert_rule(
            &ThrowWithPreviousException::new(Some(Version::new(7, 4))),
            source,
            expected,
        );
    }

    #[test]
    fn adds_named_previous_after_the_message() {
        assert(
            "<?php\ntry {\n} catch (\\Throwable $throwable) {\n    throw new \\RuntimeException('ups');\n}",
            "<?php\ntry {\n} catch (\\Throwable $throwable) {\n    throw new \\RuntimeException('ups', previous: $throwable);\n}",
        );
    }

    #[test]
    fn adds_code_and_previous_below_php_80() {
        assert_php74(
            "<?php\ntry {\n} catch (\\Throwable $throwable) {\n    throw new \\RuntimeException('ups');\n}",
            "<?php\ntry {\n} catch (\\Throwable $throwable) {\n    throw new \\RuntimeException('ups', 0, $throwable);\n}",
        );
    }

    #[test]
    fn adds_message_and_previous_to_a_bare_new() {
        assert(
            "<?php\ntry {\n} catch (\\Throwable $throwable) {\n    throw new \\RuntimeException;\n}",
            "<?php\ntry {\n} catch (\\Throwable $throwable) {\n    throw new \\RuntimeException($throwable->getMessage(), previous: $throwable);\n}",
        );
    }

    #[test]
    fn follows_a_named_message() {
        assert(
            "<?php\ntry {\n} catch (\\Throwable $throwable) {\n    throw new \\LogicException(message: 'Some exception');\n}",
            "<?php\ntry {\n} catch (\\Throwable $throwable) {\n    throw new \\LogicException(message: 'Some exception', previous: $throwable);\n}",
        );
    }

    #[test]
    fn adds_the_message_to_a_lone_named_previous() {
        assert(
            "<?php\ntry {\n} catch (\\Throwable $e) {\n    throw new \\RuntimeException(previous: $e);\n}",
            "<?php\ntry {\n} catch (\\Throwable $e) {\n    throw new \\RuntimeException(message: $e->getMessage(), previous: $e);\n}",
        );
    }

    #[test]
    fn resolves_an_imported_native_exception() {
        assert(
            "<?php\nnamespace App;\nuse RuntimeException;\ntry {\n} catch (\\Throwable $e) {\n    if (true) {\n        throw new RuntimeException('ups', 5);\n    }\n}",
            "<?php\nnamespace App;\nuse RuntimeException;\ntry {\n} catch (\\Throwable $e) {\n    if (true) {\n        throw new RuntimeException('ups', 5, $e);\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_custom_exception_whose_constructor_is_unknown() {
        assert(
            "<?php\ntry {\n} catch (\\Throwable $e) {\n    throw new CustomException('ups');\n}",
            "<?php\ntry {\n} catch (\\Throwable $e) {\n    throw new CustomException('ups');\n}",
        );
    }

    #[test]
    fn keeps_a_namespaced_class_sharing_a_native_name() {
        assert(
            "<?php\nnamespace App;\ntry {\n} catch (\\Throwable $e) {\n    throw new RuntimeException('ups');\n}",
            "<?php\nnamespace App;\ntry {\n} catch (\\Throwable $e) {\n    throw new RuntimeException('ups');\n}",
        );
    }

    #[test]
    fn keeps_a_named_previous_with_code_omitted_on_purpose() {
        assert(
            "<?php\ntry {\n} catch (\\Throwable $throwable) {\n    throw new \\LogicException('Some exception', previous: $throwable);\n}",
            "<?php\ntry {\n} catch (\\Throwable $throwable) {\n    throw new \\LogicException('Some exception', previous: $throwable);\n}",
        );
    }

    #[test]
    fn keeps_three_arguments() {
        assert(
            "<?php\ntry {\n} catch (\\Throwable $e) {\n    throw new \\RuntimeException('ups', 1, $other);\n}",
            "<?php\ntry {\n} catch (\\Throwable $e) {\n    throw new \\RuntimeException('ups', 1, $other);\n}",
        );
    }

    #[test]
    fn keeps_a_catch_that_reassigns_the_variable() {
        assert(
            "<?php\ntry {\n} catch (\\Throwable $e) {\n    $e = null;\n    throw new \\RuntimeException('ups');\n}",
            "<?php\ntry {\n} catch (\\Throwable $e) {\n    $e = null;\n    throw new \\RuntimeException('ups');\n}",
        );
    }

    #[test]
    fn keeps_a_throw_inside_a_closure() {
        assert(
            "<?php\ntry {\n} catch (\\Throwable $e) {\n    $callback = function () {\n        throw new \\RuntimeException('ups');\n    };\n}",
            "<?php\ntry {\n} catch (\\Throwable $e) {\n    $callback = function () {\n        throw new \\RuntimeException('ups');\n    };\n}",
        );
    }

    #[test]
    fn keeps_a_throw_inside_an_arrow_function() {
        assert(
            "<?php\ntry {\n} catch (\\Throwable $e) {\n    $callback = fn () => throw new \\RuntimeException('ups');\n}",
            "<?php\ntry {\n} catch (\\Throwable $e) {\n    $callback = fn () => throw new \\RuntimeException('ups');\n}",
        );
    }

    #[test]
    fn names_a_catch_without_a_variable() {
        assert(
            "<?php\ntry {\n} catch (\\LengthException) {\n    throw new \\LengthException('RSA modulus too short');\n}",
            "<?php\ntry {\n} catch (\\LengthException $e) {\n    throw new \\LengthException('RSA modulus too short', previous: $e);\n}",
        );
    }

    #[test]
    fn numbers_the_added_variable_when_the_name_is_taken() {
        assert(
            "<?php\nfunction run($e) {\n    try {\n    } catch (\\Exception) {\n        throw new \\RuntimeException(\"$e failed\");\n    }\n}",
            "<?php\nfunction run($e) {\n    try {\n    } catch (\\Exception $e2) {\n        throw new \\RuntimeException(\"$e failed\", previous: $e2);\n    }\n}",
        );
    }

    #[test]
    fn reads_taken_names_per_function() {
        assert(
            "<?php\nfunction a($e) {\n}\nfunction b() {\n    try {\n    } catch (\\Exception) {\n        throw new \\RuntimeException('ups');\n    }\n}",
            "<?php\nfunction a($e) {\n}\nfunction b() {\n    try {\n    } catch (\\Exception $e) {\n        throw new \\RuntimeException('ups', previous: $e);\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_catch_without_a_variable_when_nothing_is_rethrown() {
        assert(
            "<?php\ntry {\n} catch (\\Throwable) {\n    throw new CustomException('ups');\n}",
            "<?php\ntry {\n} catch (\\Throwable) {\n    throw new CustomException('ups');\n}",
        );
    }

    #[test]
    fn keeps_a_catch_without_a_variable_in_a_scope_with_hidden_variables() {
        assert(
            "<?php\nfunction run(array $data) {\n    extract($data);\n    try {\n    } catch (\\Throwable) {\n        throw new \\RuntimeException('ups');\n    }\n}",
            "<?php\nfunction run(array $data) {\n    extract($data);\n    try {\n    } catch (\\Throwable) {\n        throw new \\RuntimeException('ups');\n    }\n}",
        );
    }

    #[test]
    fn follows_a_project_exception_without_a_constructor() {
        let declarations = r#"<?php
class PlainException extends RuntimeException
{
}
class CustomException extends RuntimeException
{
    public function __construct(string $reason)
    {
    }
}
class UnknownException extends VendorException
{
}"#;
        let mut collector = Collector::new();
        with_root(declarations, |_, root| collector.collect(root));
        assert_rule(
            &ThrowWithPreviousException::with_collector(None, Arc::new(collector)),
            r#"<?php
try {
} catch (Throwable $e) {
    throw new PlainException(
        sprintf('ups %s', $e->getMessage())
    );
    throw new CustomException('ups');
    throw new UnknownException('ups');
}"#,
            r#"<?php
try {
} catch (Throwable $e) {
    throw new PlainException(sprintf('ups %s', $e->getMessage()), previous: $e);
    throw new CustomException('ups');
    throw new UnknownException('ups');
}"#,
        );
    }

    #[test]
    fn reads_the_constructor_of_a_project_exception() {
        let declarations = r#"<?php
class PidException extends Exception
{
    public function __construct(string $message = '', mixed $pid = null, int $code = 0, ?Throwable $previous = null)
    {
    }
}
class NoPreviousException extends Exception
{
    public function __construct(string $message = '', int $code = 0, array $headers = [])
    {
    }
}"#;
        let source = r#"<?php
try {
} catch (Throwable $e) {
    throw new PidException('ups', $pid);
    throw new PidException('ups', $pid, 1, $other);
    throw new NoPreviousException('ups');
}"#;
        let mut collector = Collector::new();
        with_root(declarations, |_, root| collector.collect(root));
        let collector = Arc::new(collector);
        assert_rule(
            &ThrowWithPreviousException::with_collector(None, collector.clone()),
            source,
            r#"<?php
try {
} catch (Throwable $e) {
    throw new PidException('ups', $pid, previous: $e);
    throw new PidException('ups', $pid, 1, $other);
    throw new NoPreviousException('ups');
}"#,
        );
        // a positional previous would have to fill $code first
        assert_rule(
            &ThrowWithPreviousException::with_collector(Some(Version::new(7, 4)), collector),
            source,
            source,
        );
    }

    #[test]
    fn passes_the_message_only_to_the_message_parameter() {
        let declarations = r#"<?php
class RetryAfterException extends Exception
{
    public function __construct(int|string|null $retryAfter = null, string $message = '', ?Throwable $previous = null, int $code = 0)
    {
    }
}
class PreviousFirstException extends Exception
{
    public function __construct(?Throwable $previous = null, string $message = '', int $code = 0)
    {
    }
}
class WithoutMessageException extends Exception
{
    public function __construct(array $errors = [], int $code = 0, ?Throwable $previous = null)
    {
    }
}
class ArrayMessageException extends Exception
{
    public function __construct(array $message = [], int $code = 0, ?Throwable $previous = null)
    {
    }
}
class RenamedPreviousException extends Exception
{
    public function __construct(int|string|null $retryAfter = null, int $code = 0, string $message = '', ?Throwable $throwable = null)
    {
    }
}"#;
        let source = r#"<?php
try {
} catch (Throwable $e) {
    throw new RetryAfterException();
    throw new PreviousFirstException();
    throw new WithoutMessageException();
    throw new WithoutMessageException(previous: $e);
    throw new ArrayMessageException();
    throw new RenamedPreviousException();
}"#;
        let mut collector = Collector::new();
        with_root(declarations, |_, root| collector.collect(root));
        let collector = Arc::new(collector);
        assert_rule(
            &ThrowWithPreviousException::with_collector(None, collector.clone()),
            source,
            r#"<?php
try {
} catch (Throwable $e) {
    throw new RetryAfterException(message: $e->getMessage(), previous: $e);
    throw new PreviousFirstException(message: $e->getMessage(), previous: $e);
    throw new WithoutMessageException(previous: $e);
    throw new WithoutMessageException(previous: $e);
    throw new ArrayMessageException(previous: $e);
    throw new RenamedPreviousException();
}"#,
        );
        // no named arguments to skip the first parameter with
        assert_rule(
            &ThrowWithPreviousException::with_collector(Some(Version::new(7, 4)), collector),
            source,
            source,
        );
    }
}
