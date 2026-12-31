//! Drops a top-level `$var = expr;` statement of a function or method when no
//! later statement reads the variable. A side-effect-free value, which may call
//! built-ins PHPStan knows to have no side effects, goes with the
//! statement when the variable is named nowhere else; a call to a built-in
//! known to return no object stays as a bare statement. A value holding a call
//! or `new`, a ternary, or a value that writes, yields, throws or exits, stays as a bare
//! statement too, provided the file declares nothing `#[\NoDiscard]`, no
//! built-in marked so is called, and the file declares no `__destruct()` unless
//! the assignment ends the body. A side-effect-free write of a plain local
//! read before and mentioned by no later statement goes too, as does a closure calling nothing. In a direct PHPUnit
//! test case an unused `$this->createMock()`/`createStub()` goes entirely. A
//! body that may reach the variable by a computed name is left alone, so is a
//! value of a class declaring or inheriting `__destruct()`.

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use php_parser::ast::{Arena, IntoNode, Node, StmtExpression, Vec as ArenaVec};
use php_parser::token::Token;
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::flow::{Atom, TypeMap};
use rustor_base::rule::internal::nodeutil::node_id;
use rustor_base::rule::internal::{
    docblock, funccall, nativeclass, nativefunction, nodeutil, nodewalk, sideeffect, variablescope,
};

/// Built-ins that return a scalar, an array or false, never an object or a
/// resource.
const VALUE_FUNCTIONS: &[&str] = &[
    "array_pop",
    "array_push",
    "array_shift",
    "array_splice",
    "array_unshift",
    "arsort",
    "asort",
    "chmod",
    "copy",
    "date",
    "file_get_contents",
    "file_put_contents",
    "json_encode",
    "krsort",
    "ksort",
    "mkdir",
    "ob_get_clean",
    "ob_get_contents",
    "ob_get_flush",
    "openssl_sign",
    "preg_match",
    "preg_match_all",
    "preg_replace",
    "rename",
    "rmdir",
    "rsort",
    "shuffle",
    "sort",
    "sprintf",
    "str_replace",
    "time",
    "touch",
    "uasort",
    "uksort",
    "unlink",
    "usort",
];

/// The callee names PHP 8.5 marks `#[\NoDiscard]` among built-ins, lowercased.
const NO_DISCARD_NAMES: &[&str] = &[
    "add",
    "flock",
    "modify",
    "setdate",
    "setisodate",
    "setmicrosecond",
    "settime",
    "settimestamp",
    "settimezone",
    "sub",
];

/// Removes assignments to a variable nothing reads.
#[derive(Default)]
pub struct RemoveUnusedVariableAssign {
    signatures: Option<Arc<Collector>>,
}

impl RemoveUnusedVariableAssign {
    /// Reads the return types and destructors of the scanned classes from their signatures.
    pub fn with_collector(signatures: Arc<Collector>) -> Self {
        RemoveUnusedVariableAssign {
            signatures: Some(signatures),
        }
    }
}

impl Rule for RemoveUnusedVariableAssign {
    fn name(&self) -> &'static str {
        "remove-unused-variable-assign"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let remover = Remover {
            test_case_methods: test_case_methods(root),
            silent_clone_methods: self
                .signatures
                .as_deref()
                .map(|signatures| silent_clone_methods(root, signatures))
                .unwrap_or_default(),
            has_no_discard: has_no_discard_attribute(root),
            has_destructor: declares_destructor(root),
            destructible: self
                .signatures
                .as_deref()
                .map(|signatures| (signatures, context.types(root, Some(signatures)))),
        };
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let has_body = match &*node {
                Node::StmtClassMethod(method) => matches!(method.stmt, Some(Node::StmtStmtList(_))),
                Node::StmtFunction(_) => true,
                _ => false,
            };
            if !has_body {
                return true;
            }
            let (dropped, replaced) = remover.plan(node);
            if dropped.is_empty() && replaced.is_empty() {
                return true;
            }
            let statements = match node {
                Node::StmtClassMethod(method) => match method.stmt.as_mut() {
                    Some(Node::StmtStmtList(body)) => &mut body.stmts,
                    _ => return true,
                },
                Node::StmtFunction(function) => &mut function.stmts,
                _ => return true,
            };
            let Some(statements) = statements else {
                return true;
            };
            changed = true;
            for index in replaced {
                keep_value(arena, statements, index);
            }
            let mut index = 0;
            nodewalk::remove_statements(arena, statements, &mut |_| {
                index += 1;
                dropped.contains(&(index - 1))
            });
            true
        });
        changed
    }
}

struct Remover<'s> {
    test_case_methods: HashSet<usize>,
    /// The methods whose `$this` clones without running code.
    silent_clone_methods: HashSet<usize>,
    has_no_discard: bool,
    has_destructor: bool,
    /// The signatures and the types of the file, to find a value whose class has a destructor.
    destructible: Option<(&'s Collector, Rc<TypeMap>)>,
}

impl Remover<'_> {
    /// The indexes of the body statements to drop, and of those to turn into
    /// their bare value.
    fn plan(&self, function: &Node<'_>) -> (HashSet<usize>, Vec<usize>) {
        let mut dropped = HashSet::new();
        let mut replaced = Vec::new();
        let statements = match function {
            Node::StmtClassMethod(method) => match method.stmt.as_ref() {
                Some(Node::StmtStmtList(body)) => body.stmts.as_deref(),
                _ => None,
            },
            Node::StmtFunction(function) => function.stmts.as_deref(),
            _ => None,
        }
        .unwrap_or_default();
        if statements.is_empty() || variablescope::has_hidden_access_in_scope(function) || has_jump(function) {
            return (dropped, replaced);
        }

        for (index, statement) in statements.iter().enumerate() {
            let Node::StmtExpression(expression) = statement else {
                continue;
            };
            let Some(Node::ExprAssign(assign)) = expression.expr.as_ref() else {
                continue;
            };
            let Some(name) = variable_name(assign.var.as_ref()) else {
                continue;
            };
            if is_native_variable(name) {
                continue;
            }
            let value = assign.expr.as_ref();
            if value.is_some_and(|value| self.has_destructor_method(value)) {
                continue;
            }
            let only_mention = variablescope::count_variable(function, name) == 1;
            if value.is_none_or(|value| self.is_unused_value(value, function)) || value.is_some_and(is_closure) {
                let droppable = if only_mention {
                    nodewalk::comment_text(statement).is_empty()
                } else {
                    // a write of a side-effect-free value no later statement mentions
                    nodewalk::comment_text(statement).is_empty()
                        && !mentions_variable(&statements[index + 1..], name)
                        && self.is_plain_local(function, name)
                        && !holds_builtin_object(function, name)
                };
                if droppable {
                    dropped.insert(index);
                }
                continue;
            }
            let Some(value) = value else {
                continue;
            };
            if only_mention && self.test_case_methods.contains(&node_id(function)) && is_mock_creation(value) {
                if nodewalk::comment_text(statement).is_empty() {
                    dropped.insert(index);
                }
                continue;
            }
            // a mock outside a direct test case may still belong to one, whose unused mock goes entirely
            if is_mock_creation(value) && !ends_body(statements, index) {
                continue;
            }
            if !only_mention && (reads_variable(&statements[index + 1..], name) || !self.is_plain_local(function, name))
            {
                continue;
            }
            if let Node::ExprAssign(inner) = value {
                // a chained assignment keeps its inner write, unless that only stores a pure value in a variable
                // named nowhere else
                let unused_inner = variable_name(inner.var.as_ref()).is_some_and(|inner_name| {
                    !is_native_variable(inner_name) && variablescope::count_variable(function, inner_name) == 1
                });
                let comment = nodewalk::comment_text(statement);
                if unused_inner && is_pure_value(inner.expr.as_ref()) {
                    if comment.is_empty() {
                        dropped.insert(index);
                    }
                } else if !comment.contains(name) {
                    replaced.push(index);
                }
                continue;
            }
            let keeps_value = is_value_call(value)
                || !self.has_no_discard
                    && (!self.has_destructor || ends_body(statements, index))
                    && !kept_comment(statement, name).contains(name)
                    && (is_discardable_value(value) || !has_call(value) && has_side_effect(value));
            if keeps_value {
                replaced.push(index);
            }
        }
        (dropped, replaced)
    }

    /// Whether a variable lives only in the function's own scope, and no call keeps a reference to it, as
    /// `$statement->bindParam(':id', $id)` does to read it later.
    fn is_plain_local(&self, function: &Node<'_>, name: &str) -> bool {
        is_plain_local(function, name) && !self.is_passed_by_reference(function, name)
    }

    /// Whether a call in the function's own scope takes the variable by reference.
    fn is_passed_by_reference(&self, function: &Node<'_>, name: &str) -> bool {
        let mut passed = false;
        nodewalk::inspect(function, &mut |node| {
            if !std::ptr::eq(node, function) && variablescope::is_scope(node) {
                return false;
            }
            let args = match node {
                Node::ExprMethodCall(call) => call.args.as_deref(),
                Node::ExprNullsafeMethodCall(call) => call.args.as_deref(),
                Node::ExprStaticCall(call) => call.args.as_deref(),
                Node::ExprNew(new) => new.args.as_deref(),
                Node::ExprFunctionCall(call) => call.args.as_deref(),
                _ => None,
            };
            passed |= args
                .unwrap_or_default()
                .iter()
                .enumerate()
                .any(|(index, argument)| match argument {
                    Node::Argument(argument) if variable_name(argument.expr.as_ref()) == Some(name) => {
                        self.takes_by_reference(node, index, nodeutil::identifier_name(argument.name.as_ref()))
                    }
                    _ => false,
                });
            !passed
        });
        passed
    }

    /// Whether the call takes the argument at position, or the named one, by reference. A method of an object of an
    /// unknown class counts when any method of its name does.
    fn takes_by_reference(&self, call: &Node<'_>, position: usize, named: Option<&str>) -> bool {
        let signatures = self.destructible.as_ref().map(|(signatures, _)| *signatures);
        let of_class = |class_name: &str, method_name: &str| {
            let declared = signatures.and_then(|signatures| signatures.method(class_name, method_name));
            if let Some(declared) = declared {
                let parameters = declared.params.iter();
                return Some(is_by_reference(
                    parameters.map(|param| (param.name.as_str(), param.by_reference, param.variadic)),
                    position,
                    named,
                ));
            }
            nativeclass::lookup_method(class_name, method_name).map(|declared| {
                let parameters = declared.params.iter();
                is_by_reference(
                    parameters.map(|param| (param.name, param.by_reference, param.variadic)),
                    position,
                    named,
                )
            })
        };
        let of_any_class = |method_name: &str| {
            let position = named.is_none().then_some(position);
            nativeclass::any_method_takes_by_reference(method_name, position)
                || signatures.is_some_and(|signatures| signatures.any_method_takes_by_reference(method_name, position))
        };
        let of_object = |object: Option<&Node<'_>>, method: Option<&Node<'_>>| {
            let Some(method_name) = nodeutil::identifier_name(method) else {
                return false;
            };
            self.object_class(object)
                .and_then(|class_name| of_class(&class_name, method_name))
                .unwrap_or_else(|| of_any_class(method_name))
        };
        match call {
            Node::ExprMethodCall(call) => of_object(call.var.as_ref(), call.method.as_ref()),
            Node::ExprNullsafeMethodCall(call) => of_object(call.var.as_ref(), call.method.as_ref()),
            Node::ExprStaticCall(call) => nodeutil::identifier_name(call.call.as_ref()).is_some_and(|method_name| {
                call.class
                    .as_ref()
                    .and_then(resolved_name)
                    .and_then(|class_name| of_class(class_name, method_name))
                    .unwrap_or_else(|| of_any_class(method_name))
            }),
            Node::ExprNew(new) => new
                .class
                .as_ref()
                .and_then(resolved_name)
                .and_then(|class_name| of_class(class_name, "__construct"))
                .unwrap_or_default(),
            Node::ExprFunctionCall(call) => {
                let declared = signatures
                    .zip(call.function.as_ref())
                    .and_then(|(signatures, name)| signatures.called_function(name));
                if let Some(declared) = declared {
                    let parameters = declared.params.iter();
                    return is_by_reference(
                        parameters.map(|param| (param.name.as_str(), param.by_reference, param.variadic)),
                        position,
                        named,
                    );
                }
                funccall::single_name_part(call.function.as_ref())
                    .and_then(|part| nativefunction::parameters(nodeutil::text(part.value)))
                    .is_some_and(|parameters| {
                        let parameters = parameters.iter();
                        is_by_reference(
                            parameters.map(|param| (param.name, param.by_reference, param.variadic)),
                            position,
                            named,
                        )
                    })
            }
            _ => false,
        }
    }

    /// The one class of an object, null and false left out.
    fn object_class(&self, object: Option<&Node<'_>>) -> Option<String> {
        let (_, types) = self.destructible.as_ref()?;
        let mut classes = types.get(object?)?.atoms().iter().filter_map(|atom| match atom {
            Atom::Class(name) => Some(name.to_string()),
            _ => None,
        });
        classes.next().filter(|_| classes.next().is_none())
    }

    /// Whether a value can go with its assignment: a pure one, a clone of an object of a class without `__clone()` for
    /// sure, or an array spreading a value that is an array for sure, not an iterator.
    fn is_unused_value(&self, value: &Node<'_>, function: &Node<'_>) -> bool {
        match value {
            Node::ExprClone(clone) => clone
                .expr
                .as_ref()
                .is_some_and(|object| sideeffect::pure(Some(object)) && self.clones_silently(object, function)),
            Node::ExprArray(array) => array.items.iter().flatten().all(|item| {
                let Node::ExprArrayItem(item) = item else {
                    return true;
                };
                item.ampersand_tkn.is_none()
                    && is_pure_value(item.key.as_ref())
                    && item.val.as_ref().is_none_or(|value| {
                        if item.ellipsis_tkn.is_some() {
                            sideeffect::pure(Some(value)) && self.is_array(value)
                        } else {
                            self.is_unused_value(value, function)
                        }
                    })
            }),
            _ => is_pure_value(Some(value)),
        }
    }

    /// Whether the object is of a final class without `__clone()`; a subclass could declare it.
    fn clones_silently(&self, object: &Node<'_>, function: &Node<'_>) -> bool {
        if variable_name(Some(object)) == Some("$this") {
            return self.silent_clone_methods.contains(&node_id(function));
        }
        let Some((signatures, types)) = &self.destructible else {
            return false;
        };
        let Some([Atom::Class(class)]) = types.get(object).map(|known| known.atoms()) else {
            return false;
        };
        has_no_clone_method(signatures, class)
    }

    fn is_array(&self, value: &Node<'_>) -> bool {
        self.destructible.as_ref().is_some_and(|(_, types)| {
            types
                .get(value)
                .is_some_and(|known| !known.is_never() && known.atoms().iter().all(Atom::is_array))
        })
    }

    /// Whether the value is an object of a single class declaring or inheriting `__destruct()`, which the variable
    /// keeps alive until the end of the function; a property reads as its `@var`.
    fn has_destructor_method(&self, value: &Node<'_>) -> bool {
        let Some((signatures, types)) = &self.destructible else {
            return false;
        };
        let Some([Atom::Class(class)]) = types.documented(value).map(|known| known.atoms()) else {
            return false;
        };
        signatures.declares_or_inherits_method(class, "__destruct") == Some(true)
    }
}

/// Whether a value can go with its assignment: side-effect free, calling only built-ins PHPStan knows to have no side
/// effects, as Rector's PureFunctionDetector reads them.
fn is_pure_value(value: Option<&Node<'_>>) -> bool {
    sideeffect::pure_with(value, &nativefunction::has_no_side_effects)
}

/// Turns the `$var = <value>;` statement at the index into `<value>;`, without
/// the casts around the value, which takes over the assignment's trivia.
fn keep_value<'a>(arena: &'a Arena, statements: &mut ArenaVec<'a, Node<'a>>, index: usize) {
    let Some(Node::StmtExpression(statement)) = statements.get_mut(index) else {
        return;
    };
    let Some(mut assign) = statement.expr.take() else {
        return;
    };
    let trivia = nodewalk::leading_token(&assign).map(|own| own.free_floating);
    let Node::ExprAssign(assign_node) = &mut assign else {
        statement.expr = Some(assign);
        return;
    };
    let trivia = match (trivia, variable_name(assign_node.var.as_ref())) {
        (Some(Some(free_floating)), Some(name)) => Some(without_var_tag(arena, free_floating, name)),
        (trivia, _) => trivia,
    };
    let Some(mut value) = assign_node.expr.take() else {
        return;
    };
    loop {
        let inner = match &mut value {
            Node::ExprCastArray(cast) => cast.expr.take(),
            Node::ExprCastBool(cast) => cast.expr.take(),
            Node::ExprCastDouble(cast) => cast.expr.take(),
            Node::ExprCastInt(cast) => cast.expr.take(),
            Node::ExprCastObject(cast) => cast.expr.take(),
            Node::ExprCastString(cast) => cast.expr.take(),
            _ => break,
        };
        let Some(inner) = inner else {
            break;
        };
        value = inner;
    }
    if let Some(trivia) = trivia
        && nodewalk::leading_token(&value).is_some()
    {
        nodewalk::set_leading_trivia(arena, &mut value, trivia);
    }
    let semi_colon_tkn = statement.semi_colon_tkn;
    statements[index] = StmtExpression {
        expr: Some(value),
        semi_colon_tkn,
        ..Default::default()
    }
    .node(arena);
}

/// The comment of the statement, without the `@var` tag going with the variable.
fn kept_comment(statement: &Node<'_>, name: &str) -> String {
    docblock::remove_tag_lines(nodewalk::comment_text(statement).trim_end(), |tag| {
        is_var_tag_of(tag, name)
    })
    .0
}

/// Whether the tag is a `@var` naming the variable, or naming none.
fn is_var_tag_of(tag: &docblock::TagLine, name: &str) -> bool {
    tag.name == "@var"
        && (tag.variable.is_empty() || tag.variable_name().trim_start_matches('$') == name.trim_start_matches('$'))
}

/// The trivia without the `@var` tag of the dropped variable, one naming it or
/// naming no variable, and without the docblock when nothing else is left.
fn without_var_tag<'a>(arena: &'a Arena, free_floating: &'a [Token<'a>], name: &str) -> Option<&'a [Token<'a>]> {
    let Some(doc_index) = docblock::comment_index(free_floating) else {
        return Some(free_floating);
    };
    let comment = nodeutil::text(free_floating[doc_index].value);
    let (new_value, changed) = docblock::remove_tag_lines(comment, |tag| is_var_tag_of(tag, name));
    if !changed {
        return Some(free_floating);
    }
    let trivia = if docblock::is_empty(&new_value) {
        docblock::remove_comment(free_floating, doc_index)
    } else {
        let mut trivia = free_floating.to_vec();
        trivia[doc_index].value = Some(arena.alloc_str(&new_value).as_bytes());
        trivia
    };
    if trivia.is_empty() {
        return None;
    }
    Some(arena.alloc_slice_copy(&trivia))
}

/// Whether the function assigns the variable a `new` instance of a global
/// class, a built-in whose reset Rector keeps as releasing a handle.
fn holds_builtin_object(function: &Node<'_>, name: &str) -> bool {
    let mut found = false;
    nodewalk::inspect(function, &mut |node| {
        let Node::ExprAssign(assign) = node else {
            return !found;
        };
        if variable_name(assign.var.as_ref()) != Some(name) {
            return true;
        }
        if let Some(Node::ExprNew(new)) = assign.expr.as_ref()
            && let Some(class_name) = new.class.as_ref().and_then(resolved_name)
            && !class_name.strip_prefix('\\').unwrap_or(class_name).contains('\\')
        {
            found = true;
        }
        !found
    });
    found
}

fn mentions_variable(statements: &[Node<'_>], name: &str) -> bool {
    statements
        .iter()
        .any(|statement| variablescope::count_variable(statement, name) != 0)
}

/// Whether the statements mention the variable other than as the target of a
/// plain `=` assignment.
fn reads_variable(statements: &[Node<'_>], name: &str) -> bool {
    statements.iter().any(|statement| {
        let mut writes = 0;
        nodewalk::inspect(statement, &mut |node| {
            if let Node::ExprAssign(assign) = node
                && variable_name(assign.var.as_ref()) == Some(name)
            {
                writes += 1;
            }
            true
        });
        variablescope::count_variable(statement, name) > writes
    })
}

/// Whether a variable lives only in the function's own scope: no by-reference
/// parameter, `global`, `static` or reference binding shares its storage.
fn is_plain_local(function: &Node<'_>, name: &str) -> bool {
    let is_named = |node: Option<&Node<'_>>| variable_name(node) == Some(name);
    let mut plain = true;
    nodewalk::inspect(function, &mut |node| {
        let shared = match node {
            Node::Parameter(parameter) => parameter.ampersand_tkn.is_some() && is_named(parameter.var.as_ref()),
            Node::StmtGlobal(global) => global.vars.iter().flatten().any(|var| is_named(Some(var))),
            Node::StmtStaticVar(static_var) => is_named(static_var.var.as_ref()),
            Node::ExprAssignReference(assign) => is_named(assign.var.as_ref()) || is_named(assign.expr.as_ref()),
            Node::ExprClosureUse(closure_use) => {
                closure_use.ampersand_tkn.is_some() && is_named(closure_use.var.as_ref())
            }
            Node::ExprArrayItem(item) => item.ampersand_tkn.is_some() && is_named(item.val.as_ref()),
            Node::StmtForeach(foreach) => foreach.ampersand_tkn.is_some() && is_named(foreach.var.as_ref()),
            _ => false,
        };
        if shared {
            plain = false;
        }
        plain
    });
    plain
}

/// Whether the parameter at position, or the named one, of name, by-reference and variadic flag is by reference.
fn is_by_reference<'p>(
    mut parameters: impl Iterator<Item = (&'p str, bool, bool)>,
    position: usize,
    named: Option<&str>,
) -> bool {
    match named {
        Some(named) => parameters.any(|(name, by_reference, _)| by_reference && name.trim_start_matches('$') == named),
        None => parameters.enumerate().any(|(index, (_, by_reference, variadic))| {
            by_reference && (index == position || (variadic && index < position))
        }),
    }
}

/// Whether the value is, under casts, a call of a built-in from
/// VALUE_FUNCTIONS.
fn is_value_call(node: &Node<'_>) -> bool {
    let inner = match node {
        Node::ExprCastArray(cast) => cast.expr.as_ref(),
        Node::ExprCastBool(cast) => cast.expr.as_ref(),
        Node::ExprCastDouble(cast) => cast.expr.as_ref(),
        Node::ExprCastInt(cast) => cast.expr.as_ref(),
        Node::ExprCastString(cast) => cast.expr.as_ref(),
        Node::ExprFunctionCall(call) => {
            return funccall::single_name_part(call.function.as_ref())
                .is_some_and(|part| VALUE_FUNCTIONS.contains(&nodeutil::text(part.value).to_lowercase().as_str()));
        }
        _ => return false,
    };
    inner.is_some_and(is_value_call)
}

/// Whether nothing observable runs after the statement at index: it is the
/// last one, or only a side-effect-free `return` follows.
fn ends_body(statements: &[Node<'_>], index: usize) -> bool {
    if index + 1 == statements.len() {
        return true;
    }
    if index + 2 != statements.len() {
        return false;
    }
    matches!(&statements[index + 1], Node::StmtReturn(return_node) if sideeffect::pure(return_node.expr.as_ref()))
}

/// Whether the value is, under casts, a call, a `new` or a ternary, which keeps its
/// effects as a bare statement, calling no built-in marked `#[\NoDiscard]` and
/// no callee by a computed name.
fn is_discardable_value(node: &Node<'_>) -> bool {
    let node = unwrap_casts(node);
    if !matches!(node, Node::ExprTernary(_)) && !has_call(node) {
        return false;
    }
    let mut discardable = true;
    nodewalk::inspect(node, &mut |child| {
        let callee = match child {
            Node::ExprMethodCall(call) => nodeutil::identifier_name(call.method.as_ref()),
            Node::ExprNullsafeMethodCall(call) => nodeutil::identifier_name(call.method.as_ref()),
            Node::ExprStaticCall(call) => nodeutil::identifier_name(call.call.as_ref()),
            Node::ExprFunctionCall(call) => {
                funccall::single_name_part(call.function.as_ref()).map(|part| nodeutil::text(part.value))
            }
            _ => return discardable,
        };
        if callee.is_none_or(|callee| NO_DISCARD_NAMES.contains(&callee.to_lowercase().as_str())) {
            discardable = false;
        }
        discardable
    });
    discardable
}

/// Whether the value, outside closures, writes, yields, throws, exits or runs
/// a shell command or code, e.g. `$this->counter++` or `yield $name`.
fn has_side_effect(node: &Node<'_>) -> bool {
    let mut found = false;
    nodewalk::inspect(node, &mut |child| {
        match child {
            Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtClass(_) | Node::StmtFunction(_) => {
                return false;
            }
            Node::ExprAssign(_)
            | Node::ExprAssignBitwiseAnd(_)
            | Node::ExprAssignBitwiseOr(_)
            | Node::ExprAssignBitwiseXor(_)
            | Node::ExprAssignCoalesce(_)
            | Node::ExprAssignConcat(_)
            | Node::ExprAssignDiv(_)
            | Node::ExprAssignMinus(_)
            | Node::ExprAssignMod(_)
            | Node::ExprAssignMul(_)
            | Node::ExprAssignPlus(_)
            | Node::ExprAssignPow(_)
            | Node::ExprAssignReference(_)
            | Node::ExprAssignShiftLeft(_)
            | Node::ExprAssignShiftRight(_)
            | Node::ExprPreInc(_)
            | Node::ExprPreDec(_)
            | Node::ExprPostInc(_)
            | Node::ExprPostDec(_)
            | Node::ExprYield(_)
            | Node::ExprYieldFrom(_)
            | Node::ExprShellExec(_)
            | Node::ExprPrint(_)
            | Node::ExprEval(_)
            | Node::ExprExit(_)
            | Node::ExprThrow(_) => found = true,
            _ => {}
        }
        !found
    });
    found
}

/// Whether the value is a closure or arrow function, whose body does not run on assign.
fn is_closure(node: &Node<'_>) -> bool {
    matches!(node, Node::ExprClosure(_) | Node::ExprArrowFunction(_))
}

/// Whether the subtree calls a function or method or creates an object.
fn has_call(node: &Node<'_>) -> bool {
    let mut calls = false;
    nodewalk::inspect(node, &mut |child| {
        if matches!(
            child,
            Node::ExprMethodCall(_)
                | Node::ExprNullsafeMethodCall(_)
                | Node::ExprStaticCall(_)
                | Node::ExprFunctionCall(_)
                | Node::ExprNew(_)
        ) {
            calls = true;
        }
        !calls
    });
    calls
}

fn unwrap_casts<'t, 'a>(node: &'t Node<'a>) -> &'t Node<'a> {
    let inner = match node {
        Node::ExprCastArray(cast) => cast.expr.as_ref(),
        Node::ExprCastBool(cast) => cast.expr.as_ref(),
        Node::ExprCastDouble(cast) => cast.expr.as_ref(),
        Node::ExprCastInt(cast) => cast.expr.as_ref(),
        Node::ExprCastObject(cast) => cast.expr.as_ref(),
        Node::ExprCastString(cast) => cast.expr.as_ref(),
        _ => return node,
    };
    inner.map_or(node, unwrap_casts)
}

/// Whether the value is a `$this->createMock(...)` or `$this->createStub(...)`
/// call with side-effect-free arguments.
fn is_mock_creation(node: &Node<'_>) -> bool {
    let Node::ExprMethodCall(call) = node else {
        return false;
    };
    if variable_name(call.var.as_ref()) != Some("$this")
        || !nodeutil::identifier_name(call.method.as_ref()).is_some_and(is_mock_factory)
    {
        return false;
    }
    call.args.iter().flatten().all(|argument| {
        matches!(argument, Node::Argument(argument)
            if argument.variadic_tkn.is_none() && sideeffect::pure(argument.expr.as_ref()))
    })
}

fn is_mock_factory(method_name: &str) -> bool {
    method_name.eq_ignore_ascii_case("createMock") || method_name.eq_ignore_ascii_case("createStub")
}

/// The addresses of the methods of classes that directly extend PHPUnit's
/// TestCase and declare no createMock/createStub of their own.
fn test_case_methods(root: &Node<'_>) -> HashSet<usize> {
    let mut methods = HashSet::new();
    nodewalk::inspect(root, &mut |node| {
        let Node::StmtClass(class) = node else {
            return true;
        };
        let Some(parent_name) = class.extends.as_ref().and_then(resolved_name) else {
            return true;
        };
        if !parent_name
            .strip_prefix('\\')
            .unwrap_or(parent_name)
            .eq_ignore_ascii_case("PHPUnit\\Framework\\TestCase")
        {
            return true;
        }
        let mut class_methods = Vec::new();
        for statement in class.stmts.iter().flatten() {
            let Node::StmtClassMethod(method) = statement else {
                continue;
            };
            if nodeutil::identifier_name(method.name.as_ref()).is_some_and(is_mock_factory) {
                return true;
            }
            class_methods.push(node_id(statement));
        }
        methods.extend(class_methods);
        true
    });
    methods
}

/// The methods of the final classes without `__clone()`.
fn silent_clone_methods(root: &Node<'_>, signatures: &Collector) -> HashSet<usize> {
    let mut methods = HashSet::new();
    nodewalk::inspect(root, &mut |node| {
        if let Node::StmtClass(class) = node
            && attributes_resolved_name(&class.attributes).is_some_and(|name| has_no_clone_method(signatures, name))
        {
            let statements = class.stmts.iter().flatten();
            methods.extend(
                statements
                    .filter(|statement| matches!(statement, Node::StmtClassMethod(_)))
                    .map(node_id),
            );
        }
        true
    });
    methods
}

/// Whether the class is final and has no `__clone()` for sure; a subclass could declare it.
fn has_no_clone_method(signatures: &Collector, class_fqn: &str) -> bool {
    signatures.is_final_class(class_fqn) && signatures.declares_or_inherits_method(class_fqn, "__clone") == Some(false)
}

/// Whether the file marks anything `#[\NoDiscard]`.
pub(crate) fn has_no_discard_attribute(root: &Node<'_>) -> bool {
    let mut found = false;
    nodewalk::inspect(root, &mut |node| {
        if let Node::Attribute(attribute) = node
            && funccall::single_name_part(attribute.name.as_ref())
                .is_some_and(|part| nodeutil::text(part.value).eq_ignore_ascii_case("NoDiscard"))
        {
            found = true;
        }
        !found
    });
    found
}

/// Whether the file declares a `__destruct()` method, whose object an unused
/// variable may keep alive on purpose.
fn declares_destructor(root: &Node<'_>) -> bool {
    let mut found = false;
    nodewalk::inspect(root, &mut |node| {
        if let Node::StmtClassMethod(method) = node
            && nodeutil::identifier_name(method.name.as_ref())
                .is_some_and(|name| name.eq_ignore_ascii_case("__destruct"))
        {
            found = true;
        }
        !found
    });
    found
}

fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = node else {
        return None;
    };
    nodeutil::identifier_name(variable.name.as_ref())
}

/// Whether the name is a superglobal, `$this` or a variable PHP itself fills
/// in, whose assignment is visible beyond the local scope.
fn is_native_variable(name: &str) -> bool {
    matches!(
        name,
        "$this"
            | "$GLOBALS"
            | "$_SERVER"
            | "$_GET"
            | "$_POST"
            | "$_FILES"
            | "$_COOKIE"
            | "$_SESSION"
            | "$_REQUEST"
            | "$_ENV"
            | "$http_response_header"
            | "$php_errormsg"
            | "$argc"
            | "$argv"
    )
}

/// Whether a body uses `goto`, which can run a statement again.
fn has_jump(node: &Node<'_>) -> bool {
    let mut found = false;
    nodewalk::inspect(node, &mut |child| {
        if matches!(child, Node::StmtGoto(_)) {
            found = true;
        }
        true
    });
    found
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::RemoveUnusedVariableAssign;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::{assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveUnusedVariableAssign::default(), source, expected);
    }

    /// Like [`check`], with the signatures of the source and of another scanned file.
    fn check_with_signatures(scanned: &str, source: &str, expected: &str) {
        let mut collector = Collector::new();
        with_root(scanned, |_, root| collector.collect(root));
        with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &RemoveUnusedVariableAssign::with_collector(Arc::new(collector)),
            source,
            expected,
        );
    }

    #[test]
    fn keeps_an_object_whose_class_in_another_file_declares_a_destructor() {
        let source = "<?php\nfinal class Runner\n{\n    public function run()\n    {\n        $lock = $this->createLock();\n\n        echo 'foobar';\n    }\n\n    private function createLock(): SomeLock\n    {\n        return new SomeLock();\n    }\n}";
        check_with_signatures(
            "<?php\nclass SomeLock\n{\n    public function __destruct()\n    {\n    }\n}",
            source,
            source,
        );
    }

    #[test]
    fn keeps_an_object_whose_parent_declares_a_destructor() {
        let source = "<?php\nfunction run()\n{\n    $lock = new ChildLock();\n\n    echo 'foobar';\n}";
        check_with_signatures(
            "<?php\nclass SomeLock\n{\n    public function __destruct()\n    {\n    }\n}\nclass ChildLock extends SomeLock\n{\n}",
            source,
            source,
        );
    }

    #[test]
    fn keeps_the_call_of_an_object_without_a_destructor() {
        check_with_signatures(
            "<?php\nclass SomeLock\n{\n}",
            "<?php\nfinal class Runner\n{\n    public function run()\n    {\n        $lock = $this->createLock();\n\n        echo 'foobar';\n    }\n\n    private function createLock(): SomeLock\n    {\n        return new SomeLock();\n    }\n}",
            "<?php\nfinal class Runner\n{\n    public function run()\n    {\n        $this->createLock();\n\n        echo 'foobar';\n    }\n\n    private function createLock(): SomeLock\n    {\n        return new SomeLock();\n    }\n}",
        );
    }

    #[test]
    fn drops_an_assigned_closure_calling_a_function() {
        check(
            "<?php\nfunction run()\n{\n    $generator = function () { yield 1; };\n    $caller = function () { some_call(); };\n}",
            "<?php\nfunction run()\n{\n}",
        );
    }

    #[test]
    fn drops_an_unused_literal_assignment_in_a_method() {
        check(
            r#"<?php
class SomeClass
{
    public function run()
    {
        $value = 5;
    }
}"#,
            r#"<?php
class SomeClass
{
    public function run()
    {
    }
}"#,
        );
    }

    #[test]
    fn drops_an_unused_assignment_in_a_function_and_keeps_the_rest() {
        check(
            r#"<?php
function run()
{
    $fromDate = null;
    $test = date('Y-m-d');
    echo $test;
}"#,
            r#"<?php
function run()
{
    $test = date('Y-m-d');
    echo $test;
}"#,
        );
    }

    #[test]
    fn keeps_the_call_of_a_value_returning_built_in() {
        check(
            r#"<?php
function run()
{
    ob_start();
    // drop the buffer
    $result = (string) ob_get_clean();
    echo 'done';
}"#,
            r#"<?php
function run()
{
    ob_start();
    // drop the buffer
    ob_get_clean();
    echo 'done';
}"#,
        );
    }

    #[test]
    fn keeps_a_call_when_the_file_declares_a_destructor() {
        check(
            r#"<?php
class SomeClass
{
    public function run()
    {
        $lock = $this->createLock();
        echo 'locked';
    }

    private function createLock(): SomeLock
    {
        return new SomeLock();
    }
}

class SomeLock
{
    public function __destruct()
    {
    }
}"#,
            r#"<?php
class SomeClass
{
    public function run()
    {
        $lock = $this->createLock();
        echo 'locked';
    }

    private function createLock(): SomeLock
    {
        return new SomeLock();
    }
}

class SomeLock
{
    public function __destruct()
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_call_ending_the_body_as_a_bare_statement_when_the_file_declares_a_destructor() {
        check(
            r#"<?php
class SomeClass
{
    public function run($db)
    {
        $value = $db->query();
    }

    public function __destruct()
    {
    }
}"#,
            r#"<?php
class SomeClass
{
    public function run($db)
    {
        $db->query();
    }

    public function __destruct()
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_call_before_other_statements_as_a_bare_statement() {
        check(
            r#"<?php
class SomeTest
{
    public function testHowto()
    {
        $client = $this->getTestClient();

        $crawler = $client->request('GET', '/developer/howto/first-app');
        $this->assertSame(200, $client->getResponse()->getStatusCode());
    }
}"#,
            r#"<?php
class SomeTest
{
    public function testHowto()
    {
        $client = $this->getTestClient();

        $client->request('GET', '/developer/howto/first-app');
        $this->assertSame(200, $client->getResponse()->getStatusCode());
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_call_reassigning_a_variable_read_before_as_a_bare_statement() {
        check(
            r#"<?php
function run($client)
{
    $crawler = $client->request('GET', '/new');
    $form = $crawler->filter('form')->form();

    $crawler = $client->submit($form);

    echo $client->getResponse()->getStatusCode();
}"#,
            r#"<?php
function run($client)
{
    $crawler = $client->request('GET', '/new');
    $form = $crawler->filter('form')->form();

    $client->submit($form);

    echo $client->getResponse()->getStatusCode();
}"#,
        );
    }

    #[test]
    fn keeps_a_multi_line_call_chain_as_a_bare_statement() {
        check(
            r#"<?php
function run($em)
{
    $user = $em
        ->getRepository(User::class)
        ->findOneByUserName('admin');
    $em->flush();
}"#,
            r#"<?php
function run($em)
{
    $em
        ->getRepository(User::class)
        ->findOneByUserName('admin');
    $em->flush();
}"#,
        );
    }

    #[test]
    fn keeps_a_call_overwritten_later_as_a_bare_statement() {
        check(
            r#"<?php
function run($client)
{
    ob_start();
    $crawler = $client->request('GET', '/export/all.pdf');
    ob_end_clean();

    ob_start();
    $crawler = $client->request('GET', '/export/tag_entries.pdf');
    ob_end_clean();
}"#,
            r#"<?php
function run($client)
{
    ob_start();
    $client->request('GET', '/export/all.pdf');
    ob_end_clean();

    ob_start();
    $client->request('GET', '/export/tag_entries.pdf');
    ob_end_clean();
}"#,
        );
    }

    #[test]
    fn keeps_a_reassigned_call_read_later() {
        check(
            r#"<?php
function run($client)
{
    $crawler = $client->request('GET', '/');
    $crawler = $client->followRedirect();
    echo $crawler->html();
}"#,
            r#"<?php
function run($client)
{
    $crawler = $client->request('GET', '/');
    $crawler = $client->followRedirect();
    echo $crawler->html();
}"#,
        );
    }

    #[test]
    fn keeps_a_new_instance_as_a_bare_statement() {
        check(
            r#"<?php
function run()
{
    $user = new User();
    $entry = new Entry($user);

    echo 'done';
}"#,
            r#"<?php
function run()
{
    $user = new User();
    new Entry($user);

    echo 'done';
}"#,
        );
    }

    #[test]
    fn keeps_a_variable_read_later() {
        check(
            r#"<?php
function run()
{
    $value = 5;
    if (rand(0, 10)) {
        return $value;
    }
}"#,
            r#"<?php
function run()
{
    $value = 5;
    if (rand(0, 10)) {
        return $value;
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_variable_read_by_a_closure() {
        check(
            r#"<?php
function run()
{
    $value = 5;
    return function () use (&$value) {
        return 1;
    };
}"#,
            r#"<?php
function run()
{
    $value = 5;
    return function () use (&$value) {
        return 1;
    };
}"#,
        );
    }

    #[test]
    fn keeps_a_by_reference_parameter() {
        check(
            r#"<?php
function run(&$value)
{
    $value = 5;
}"#,
            r#"<?php
function run(&$value)
{
    $value = 5;
}"#,
        );
    }

    #[test]
    fn drops_a_null_reset_ending_the_body_as_the_value_dies_there_anyway() {
        check(
            r#"<?php
function run()
{
    $file = fopen('file.txt', 'r');
    echo fread($file, 10);
    $file = null;
}"#,
            r#"<?php
function run()
{
    $file = fopen('file.txt', 'r');
    echo fread($file, 10);
}"#,
        );
    }

    #[test]
    fn keeps_a_null_reset_of_a_built_in_object() {
        check(
            r#"<?php
function run($path)
{
    $info = new \finfo(FILEINFO_MIME_TYPE);
    echo $info->file($path);
    $info = null;
}"#,
            r#"<?php
function run($path)
{
    $info = new \finfo(FILEINFO_MIME_TYPE);
    echo $info->file($path);
    $info = null;
}"#,
        );
    }

    #[test]
    fn drops_a_null_reset_no_later_statement_mentions() {
        check(
            r#"<?php
function run()
{
    $lock = acquire();
    $lock = null;
    work();
}"#,
            r#"<?php
function run()
{
    acquire();
    work();
}"#,
        );
    }

    #[test]
    fn drops_a_call_to_a_built_in_without_side_effects() {
        check(
            r#"<?php
function formatTime(int|float $secs): string
{
    $ms = (int) ($secs * 1000);
    $secs = (int) floor($secs);
    return (string) $ms;
}"#,
            r#"<?php
function formatTime(int|float $secs): string
{
    $ms = (int) ($secs * 1000);
    return (string) $ms;
}"#,
        );
    }

    #[test]
    fn keeps_a_null_reset_of_a_variable_bound_by_reference() {
        check(
            r#"<?php
function run(&$file)
{
    echo fread($file, 10);
    $file = null;
}"#,
            r#"<?php
function run(&$file)
{
    echo fread($file, 10);
    $file = null;
}"#,
        );
    }

    #[test]
    fn keeps_a_variable_a_statement_binds_by_reference() {
        for body in [
            "$statement->bindParam(':id', $id);\n    $id = 2;\n    $statement->execute();",
            "$statement->bindParam(var: $id, param: ':id');\n    $id = 2;\n    $statement->execute();",
            "mysqli_stmt_bind_param($statement, 's', $id);\n    $id = 2;\n    mysqli_stmt_execute($statement);",
        ] {
            let source = format!("<?php\nfunction run($statement)\n{{\n    $id = 1;\n    {body}\n}}");
            check(&source, &source);
        }
    }

    #[test]
    fn drops_a_variable_only_a_closure_binds_by_reference() {
        check(
            "<?php\nfunction run($statement)\n{\n    $bind = function () use ($statement) {\n        $statement->bindParam(':id', $id);\n    };\n    $id = 5;\n    $bind();\n}",
            "<?php\nfunction run($statement)\n{\n    $bind = function () use ($statement) {\n        $statement->bindParam(':id', $id);\n    };\n    $bind();\n}",
        );
    }

    #[test]
    fn keeps_a_variable_a_constructor_binds_by_reference() {
        let source = "<?php\nfinal class Holder { private $id; public function __construct(&$id) { $this->id = &$id; } }\nfunction run()\n{\n    $id = 1;\n    $holder = new Holder($id);\n    $id = 2;\n    return $holder;\n}";
        check_with_signatures("<?php", source, source);
    }

    #[test]
    fn keeps_a_null_reset_before_a_return_reading_the_variable() {
        check(
            r#"<?php
function run()
{
    $value = compute();
    $value = null;
    return $value;
}"#,
            r#"<?php
function run()
{
    $value = compute();
    $value = null;
    return $value;
}"#,
        );
    }

    #[test]
    fn keeps_assignments_when_compact_reads_variables_by_name() {
        check(
            r#"<?php
function run()
{
    $value = 'foobar';
    return compact('value');
}"#,
            r#"<?php
function run()
{
    $value = 'foobar';
    return compact('value');
}"#,
        );
    }

    #[test]
    fn keeps_assignments_when_a_variable_variable_may_read_them() {
        check(
            r#"<?php
function run($name)
{
    $value = 'foobar';
    return $$name;
}"#,
            r#"<?php
function run($name)
{
    $value = 'foobar';
    return $$name;
}"#,
        );
    }

    #[test]
    fn keeps_assignments_when_eval_may_read_them() {
        check(
            r#"<?php
function run(int $modulo)
{
    $n = $modulo;
    return eval('return $n;');
}"#,
            r#"<?php
function run(int $modulo)
{
    $n = $modulo;
    return eval('return $n;');
}"#,
        );
    }

    #[test]
    fn drops_an_assignment_when_only_a_nested_closure_evaluates_code() {
        check(
            r#"<?php
function run(int $modulo): \Closure
{
    $unused = $modulo;

    return function (string $code) {
        return eval($code);
    };
}"#,
            r#"<?php
function run(int $modulo): \Closure
{
    return function (string $code) {
        return eval($code);
    };
}"#,
        );
    }

    #[test]
    fn keeps_a_superglobal() {
        check(
            r#"<?php
function run()
{
    $_FILES = [];
}"#,
            r#"<?php
function run()
{
    $_FILES = [];
}"#,
        );
    }

    #[test]
    fn keeps_a_commented_assignment() {
        check(
            r#"<?php
function run()
{
    /** @var int $value */
    $value = 5;
}"#,
            r#"<?php
function run()
{
    /** @var int $value */
    $value = 5;
}"#,
        );
    }

    #[test]
    fn keeps_an_assignment_nested_in_a_block() {
        check(
            r#"<?php
function run()
{
    if (rand(0, 1)) {
        $value = 5;
    }
}"#,
            r#"<?php
function run()
{
    if (rand(0, 1)) {
        $value = 5;
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_user_call_ending_the_body_as_a_bare_statement() {
        check(
            r#"<?php
function run($db)
{
    echo 'start';
    // execute query
    $value = $db->query();
}"#,
            r#"<?php
function run($db)
{
    echo 'start';
    // execute query
    $db->query();
}"#,
        );
    }

    #[test]
    fn unwraps_a_cast_call_followed_by_a_side_effect_free_return() {
        check(
            r#"<?php
function run($api)
{
    $response = (object) $api->post('whatever');

    return 5;
}"#,
            r#"<?php
function run($api)
{
    $api->post('whatever');

    return 5;
}"#,
        );
    }

    #[test]
    fn keeps_a_ternary_with_a_call_ending_the_body_as_a_bare_statement() {
        check(
            r#"<?php
function run($params)
{
    $value = isset($params['test']) ? validate($params['test']) : null;
}"#,
            r#"<?php
function run($params)
{
    isset($params['test']) ? validate($params['test']) : null;
}"#,
        );
    }

    #[test]
    fn keeps_a_user_call_followed_by_a_return_with_a_side_effect_as_a_bare_statement() {
        check(
            r#"<?php
function run($db)
{
    $value = $db->query();

    return $db->close();
}"#,
            r#"<?php
function run($db)
{
    $db->query();

    return $db->close();
}"#,
        );
    }

    #[test]
    fn keeps_a_call_ending_the_body_when_the_file_declares_a_nodiscard() {
        check(
            r#"<?php
function run()
{
    $value = important();
}

#[\NoDiscard]
function important()
{
    return 5;
}"#,
            r#"<?php
function run()
{
    $value = important();
}

#[\NoDiscard]
function important()
{
    return 5;
}"#,
        );
    }

    #[test]
    fn keeps_a_call_of_a_built_in_nodiscard_method_ending_the_body() {
        check(
            r#"<?php
function run(\DateTimeImmutable $date)
{
    $value = $date->modify('+1 day');
}"#,
            r#"<?php
function run(\DateTimeImmutable $date)
{
    $value = $date->modify('+1 day');
}"#,
        );
    }

    #[test]
    fn keeps_a_call_by_a_computed_name_ending_the_body() {
        check(
            r#"<?php
function run($object, $method)
{
    $value = $object->{$method}();
}"#,
            r#"<?php
function run($object, $method)
{
    $value = $object->{$method}();
}"#,
        );
    }

    #[test]
    fn drops_the_var_tag_of_a_dropped_variable_kept_as_a_call() {
        check(
            r#"<?php
function run($app)
{
    /** @var Module */
    $module = $app->getModule('space');

    /**
     * Loads the user module.
     * @var Module
     */
    $user = $app->getModule('user');

    return 5;
}"#,
            r#"<?php
function run($app)
{
    $app->getModule('space');

    /**
     * Loads the user module.
     */
    $app->getModule('user');

    return 5;
}"#,
        );
    }

    #[test]
    fn keeps_a_call_ending_the_body_when_its_comment_names_the_variable() {
        check(
            r#"<?php
function run($db)
{
    // $value holds the result
    $value = $db->query();
}"#,
            r#"<?php
function run($db)
{
    // $value holds the result
    $value = $db->query();
}"#,
        );
    }

    #[test]
    fn drops_an_unused_mock_in_a_phpunit_test_case() {
        check(
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    public function test()
    {
        $mock = $this->createMock('SomeClass');
        $stub = $this->createStub('SomeClass');
        echo 'done';
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    public function test()
    {
        echo 'done';
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_mock_outside_a_direct_phpunit_test_case() {
        check(
            r#"<?php
final class SomeTest extends AbstractTestCase
{
    public function test()
    {
        $mock = $this->createMock('SomeClass');
        echo 'done';
    }
}"#,
            r#"<?php
final class SomeTest extends AbstractTestCase
{
    public function test()
    {
        $mock = $this->createMock('SomeClass');
        echo 'done';
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_mock_when_the_test_case_declares_its_own_createmock() {
        check(
            r#"<?php
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $mock = $this->createMock('SomeClass');
        echo 'done';
    }

    protected function createMock(string $className): object
    {
        return new $className();
    }
}"#,
            r#"<?php
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $mock = $this->createMock('SomeClass');
        echo 'done';
    }

    protected function createMock(string $className): object
    {
        return new $className();
    }
}"#,
        );
    }

    #[test]
    fn keeps_the_inner_property_write_of_a_chained_assignment() {
        check(
            r#"<?php
class SomeClass
{
    public function run($o)
    {
        $u = $o->x()->language = 'de';
        echo 'done';
    }
}"#,
            r#"<?php
class SomeClass
{
    public function run($o)
    {
        $o->x()->language = 'de';
        echo 'done';
    }
}"#,
        );
    }

    #[test]
    fn keeps_the_inner_variable_write_of_a_chained_assignment_read_later() {
        check(
            r#"<?php
function run()
{
    $a = $b = 1;
    echo $b;
}"#,
            r#"<?php
function run()
{
    $b = 1;
    echo $b;
}"#,
        );
    }

    #[test]
    fn keeps_the_inner_variable_write_of_a_chained_call() {
        check(
            r#"<?php
function run()
{
    $a = $b = foo();
}"#,
            r#"<?php
function run()
{
    $b = foo();
}"#,
        );
    }

    #[test]
    fn drops_a_chained_assignment_of_a_pure_value_to_unused_variables() {
        check(
            r#"<?php
function run()
{
    $a = $b = 1;
    echo 'done';
}"#,
            r#"<?php
function run()
{
    echo 'done';
}"#,
        );
    }

    #[test]
    fn drops_the_blank_line_before_a_dropped_assignment_as_php_parser_does() {
        check(
            "<?php
function run(array $values)
{
    foo($values);

    $tree = [];
    $i = 0;

    return bar($values, $i);
}",
            "<?php
function run(array $values)
{
    foo($values);
    $i = 0;

    return bar($values, $i);
}",
        );
    }

    #[test]
    fn keeps_one_blank_line_around_a_dropped_assignment() {
        check(
            "<?php
function run(array $values)
{
    foo($values);

    $count = 0;

    bar($values);
}",
            "<?php
function run(array $values)
{
    foo($values);

    bar($values);
}",
        );
    }

    #[test]
    fn keeps_the_open_tag_of_a_dropped_assignment_after_inline_html() {
        check(
            "<?php
function run()
{
    ?>
    <b></b>
    <?php

    $denied = false;
    $parameters = [];
    $id = 0;
    foo($id);
}",
            "<?php
function run()
{
    ?>
    <b></b>
    <?php
    $id = 0;
    foo($id);
}",
        );
    }

    #[test]
    fn keeps_the_side_effect_of_an_assigned_value() {
        check(
            r#"<?php
final class KeepSideEffectOfAssignedExpr
{
    private int $counter = 0;

    private ?string $current = null;

    public function multipleAssign(array $items)
    {
        $total = $count = 0;
        foreach ($items as $item) {
            $count += $item;
        }

        return $count;
    }

    public function propertyAssign(string $name)
    {
        $previous = $this->current = $name;
    }

    public function increment()
    {
        $id = $this->counter++;
    }

    public function generator(string $name)
    {
        $received = yield $name;
    }

    public function throwException(?string $name, \Exception $exception)
    {
        $value = $name ?? throw $exception;
    }

    public function shell()
    {
        $output = `git pull`;
    }
}"#,
            r#"<?php
final class KeepSideEffectOfAssignedExpr
{
    private int $counter = 0;

    private ?string $current = null;

    public function multipleAssign(array $items)
    {
        $count = 0;
        foreach ($items as $item) {
            $count += $item;
        }

        return $count;
    }

    public function propertyAssign(string $name)
    {
        $this->current = $name;
    }

    public function increment()
    {
        $this->counter++;
    }

    public function generator(string $name)
    {
        yield $name;
    }

    public function throwException(?string $name, \Exception $exception)
    {
        $name ?? throw $exception;
    }

    public function shell()
    {
        `git pull`;
    }
}"#,
        );
    }

    #[test]
    fn drops_a_closure_with_an_assignment_in_its_body() {
        check(
            r#"<?php
final class ClosureWithAssign
{
    public function run()
    {
        $unused = function (int $value) {
            $result = $value;
            return ++$result;
        };
    }
}"#,
            r#"<?php
final class ClosureWithAssign
{
    public function run()
    {
    }
}"#,
        );
    }

    #[test]
    fn drops_the_var_tag_naming_the_removed_variable() {
        assert_rule(
            &RemoveUnusedVariableAssign::default(),
            "<?php\nclass Foo\n{\n    public function run()\n    {\n        /** @var \\stdClass $module */\n        $module = $this->getModule('space');\n\n        return 5;\n    }\n}",
            "<?php\nclass Foo\n{\n    public function run()\n    {\n        $this->getModule('space');\n\n        return 5;\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_property_documented_as_an_object_with_a_destructor() {
        let source = "<?php\nclass SomeLock\n{\n    public function __destruct()\n    {\n    }\n}\n\nfinal class Runner\n{\n    /** @var SomeLock */\n    private $lock;\n\n    public function run()\n    {\n        $lock = $this->lock;\n\n        echo 'foobar';\n    }\n}";
        check_with_signatures("<?php", source, source);
    }

    #[test]
    fn keeps_the_calls_inside_an_unused_value_as_a_bare_statement() {
        check(
            "<?php\nclass X\n{\n    public function f($object)\n    {\n        $var = $object->a() . $object->b();\n    }\n}",
            "<?php\nclass X\n{\n    public function f($object)\n    {\n        $object->a() . $object->b();\n    }\n}",
        );
    }

    #[test]
    fn drops_a_silent_clone_and_an_unpacked_array() {
        let source = "<?php\nfinal class Plain\n{\n    public function run(array $items): void\n    {\n        $copy = clone $this;\n        $all = [...$items];\n        echo 1;\n    }\n}";
        check_with_signatures(
            "<?php",
            source,
            "<?php\nfinal class Plain\n{\n    public function run(array $items): void\n    {\n        echo 1;\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_clone_or_an_unpacked_value_that_may_run_code() {
        for source in [
            "<?php\nfinal class Cloned\n{\n    public function __clone() { echo 1; }\n    public function run(): void\n    {\n        $copy = clone $this;\n    }\n}",
            "<?php\nclass Extended\n{\n    public function run(): void\n    {\n        $copy = clone $this;\n    }\n}",
            "<?php\nfinal class Rows\n{\n    public function run(iterable $rows, $object): void\n    {\n        $all = [...$rows];\n        $copy = clone $object;\n    }\n}",
        ] {
            check_with_signatures("<?php", source, source);
        }
    }
}
