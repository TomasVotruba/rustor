//! Return-statement analysis for the rules that add a return type to a method:
//! own returns, the always-returns guard, syntax-fixed expression types and
//! override safety.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Arena, ExprNew, Identifier, IntoNode, Node, StmtClassMethod, StmtReturn, StmtSwitch};
use php_parser::token::TokenId;
use php_parser::visitor::classresolver::Registry;
use php_parser::visitor::nsresolver::attributes_resolved_name;

use super::classscope::has_abstract_modifier;
use super::flow::{Atom, TypeMap};
use super::nativeclass;
use super::nativefunction;
use super::nodeutil::{has_modifier, identifier_name, is_boolean_constant, text};
use super::nodewalk::{for_each_token, inspect};
use super::tokens;
use crate::classresolver::Override;

/// The type an expression evaluates to whenever its syntax alone fixes it: a
/// literal, a cast, a comparison or boolean operator, a concatenation, or `new`
/// of a plainly named class.
pub fn expression_type<'a>(expr: &Node<'a>) -> Option<&'a str> {
    match expr {
        Node::ScalarString(_) | Node::ScalarEncapsed(_) | Node::ScalarHeredoc(_) | Node::ExprCastString(_) => {
            Some("string")
        }
        // joined to a call that may return an array, PHPStan reads no string
        Node::ExprBinaryConcat(concat) => (![&concat.left, &concat.right]
            .into_iter()
            .flatten()
            .any(may_return_array))
        .then_some("string"),
        Node::ScalarLnumber(_) | Node::ExprCastInt(_) | Node::ExprBinarySpaceship(_) => Some("int"),
        Node::ScalarDnumber(_) | Node::ExprCastDouble(_) => Some("float"),
        Node::ExprArray(_) | Node::ExprCastArray(_) => Some("array"),
        Node::ExprCastObject(_) => Some("object"),
        Node::ExprConstFetch(node) => is_boolean_constant(node).then_some("bool"),
        Node::ExprCastBool(_)
        | Node::ExprBooleanNot(_)
        | Node::ExprInstanceOf(_)
        | Node::ExprIsset(_)
        | Node::ExprEmpty(_)
        | Node::ExprBinaryEqual(_)
        | Node::ExprBinaryNotEqual(_)
        | Node::ExprBinaryIdentical(_)
        | Node::ExprBinaryNotIdentical(_)
        | Node::ExprBinarySmaller(_)
        | Node::ExprBinarySmallerOrEqual(_)
        | Node::ExprBinaryGreater(_)
        | Node::ExprBinaryGreaterOrEqual(_)
        | Node::ExprBinaryBooleanAnd(_)
        | Node::ExprBinaryBooleanOr(_)
        | Node::ExprBinaryLogicalAnd(_)
        | Node::ExprBinaryLogicalOr(_)
        | Node::ExprBinaryLogicalXor(_) => Some("bool"),
        Node::ExprNew(node) => classify_new(node),
        _ => None,
    }
}

/// Whether the operand, brackets aside, calls a native function returning a string or an array.
fn may_return_array(operand: &Node<'_>) -> bool {
    match operand {
        Node::ExprBrackets(brackets) => brackets.expr.as_ref().is_some_and(may_return_array),
        _ => nativefunction::returns_string_or_array(operand),
    }
}

/// Resolves `new Foo()` to `Foo`; only a single-part name other than `self`,
/// `static` or `parent` resolves the same in the return type.
fn classify_new<'a>(node: &ExprNew<'a>) -> Option<&'a str> {
    let Some(Node::Name(name)) = &node.class else {
        return None;
    };
    let [Node::NamePart(part)] = name.parts.as_deref().unwrap_or_default() else {
        return None;
    };
    let class_name = text(part.value);
    if ["self", "static", "parent"]
        .iter()
        .any(|keyword| class_name.eq_ignore_ascii_case(keyword))
    {
        return None;
    }
    Some(class_name)
}

/// Declares `): <type_name>` on the method.
pub fn add_type<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>, type_name: &str) {
    method.return_type = Some(type_identifier(arena, type_name));
}

/// A return type identifier carrying its leading space, for any function-like
/// node.
pub fn type_identifier<'a>(arena: &'a Arena, type_name: &str) -> Node<'a> {
    let token = tokens::with_trivia(
        arena,
        tokens::token(arena, TokenId::T_STRING, type_name),
        tokens::whitespace(arena, " "),
    );
    Identifier {
        identifier_tkn: Some(token),
        value: token.value,
        ..Default::default()
    }
    .node(arena)
}

/// Whether a statement is guaranteed to return or throw on every path, so
/// control never falls through to an implicit `return null`. A loop may run
/// zero times, so it counts only as `while (true)` or `do` without a break,
/// continue or goto, as Rector reads it.
pub fn always_returns(stmt: &Node<'_>) -> bool {
    match stmt {
        Node::StmtReturn(node) => node.expr.is_some(),
        Node::StmtThrow(_) => true,
        Node::StmtStmtList(node) => last_always_returns(node.stmts.as_deref()),
        Node::StmtIf(node) => {
            let (Some(body), Some(otherwise)) = (&node.stmt, &node.r#else) else {
                return false;
            };
            always_returns(body) && always_returns(otherwise) && node.else_if.iter().flatten().all(always_returns)
        }
        Node::StmtElseIf(node) => node.stmt.as_ref().is_some_and(always_returns),
        Node::StmtElse(node) => node.stmt.as_ref().is_some_and(always_returns),
        Node::StmtTry(node) => {
            last_always_returns(node.stmts.as_deref()) && node.catches.iter().flatten().all(always_returns)
        }
        Node::StmtCatch(node) => last_always_returns(node.stmts.as_deref()),
        Node::StmtSwitch(node) => switch_always_returns(stmt, node),
        Node::StmtWhile(node) => {
            node.cond.as_ref().is_some_and(super::boolexpr::is_true) && !has_loop_control(node.stmt.as_ref())
        }
        Node::StmtDo(node) => {
            (node.cond.as_ref().is_some_and(super::boolexpr::is_true) || node.stmt.as_ref().is_some_and(always_returns))
                && !has_loop_control(node.stmt.as_ref())
        }
        _ => false,
    }
}

/// Whether a loop body holds a break, continue or goto of its own, one of a nested loop included.
fn has_loop_control(body: Option<&Node<'_>>) -> bool {
    let mut found = false;
    if let Some(body) = body {
        inspect(body, &mut |node| {
            found |= matches!(node, Node::StmtBreak(_) | Node::StmtContinue(_) | Node::StmtGoto(_));
            !found && !matches!(node, Node::StmtClass(_) | Node::StmtFunction(_) | Node::ExprClosure(_))
        });
    }
    found
}

/// A switch returns on every path when a default case with statements catches every unmatched
/// value and, with no break, continue or goto, the last case decides.
fn switch_always_returns(stmt: &Node<'_>, node: &StmtSwitch<'_>) -> bool {
    let cases = node.cases.as_deref().unwrap_or_default();
    let Some(last_case) = cases.last() else {
        return false;
    };
    // as Rector, a default without statements of its own does not count
    let default_has_statements = cases.iter().find_map(|case| match case {
        Node::StmtDefault(default) => Some(default.stmts.as_deref().is_some_and(|stmts| !stmts.is_empty())),
        _ => None,
    });
    if default_has_statements != Some(true) || contains_jump(stmt) {
        return false;
    }
    match last_case {
        Node::StmtCase(case) => last_always_returns(case.stmts.as_deref()),
        Node::StmtDefault(case) => last_always_returns(case.stmts.as_deref()),
        _ => false,
    }
}

/// Whether a break, continue or goto appears anywhere under the node, nested
/// loops included, to stay on the safe side.
fn contains_jump(node: &Node<'_>) -> bool {
    let mut found = false;
    inspect(node, &mut |node| {
        found |= matches!(node, Node::StmtBreak(_) | Node::StmtContinue(_) | Node::StmtGoto(_));
        !found
    });
    found
}

fn last_always_returns(statements: Option<&[Node<'_>]>) -> bool {
    statements.and_then(<[Node<'_>]>::last).is_some_and(always_returns)
}

/// The method's own return statements, walking only the statement tree so
/// returns of nested closures, functions or classes are never collected.
pub fn collect_returns<'t, 'a>(stmt: &'t Node<'a>) -> Vec<&'t StmtReturn<'a>> {
    let mut returns = Vec::new();
    walk_statements(Some(stmt), &mut returns);
    returns
}

fn walk_statements<'t, 'a>(stmt: Option<&'t Node<'a>>, returns: &mut Vec<&'t StmtReturn<'a>>) {
    let Some(stmt) = stmt else {
        return;
    };
    match stmt {
        Node::StmtReturn(node) => returns.push(node),
        Node::StmtStmtList(node) => walk_statement_list(node.stmts.as_deref(), returns),
        Node::StmtIf(node) => {
            walk_statements(node.stmt.as_ref(), returns);
            walk_statement_list(node.else_if.as_deref(), returns);
            walk_statements(node.r#else.as_ref(), returns);
        }
        Node::StmtElseIf(node) => walk_statements(node.stmt.as_ref(), returns),
        Node::StmtElse(node) => walk_statements(node.stmt.as_ref(), returns),
        Node::StmtFor(node) => walk_statements(node.stmt.as_ref(), returns),
        Node::StmtForeach(node) => walk_statements(node.stmt.as_ref(), returns),
        Node::StmtWhile(node) => walk_statements(node.stmt.as_ref(), returns),
        Node::StmtDo(node) => walk_statements(node.stmt.as_ref(), returns),
        Node::StmtSwitch(node) => walk_statement_list(node.cases.as_deref(), returns),
        Node::StmtCase(node) => walk_statement_list(node.stmts.as_deref(), returns),
        Node::StmtDefault(node) => walk_statement_list(node.stmts.as_deref(), returns),
        Node::StmtTry(node) => {
            walk_statement_list(node.stmts.as_deref(), returns);
            walk_statement_list(node.catches.as_deref(), returns);
            walk_statements(node.finally.as_ref(), returns);
        }
        Node::StmtCatch(node) => walk_statement_list(node.stmts.as_deref(), returns),
        Node::StmtFinally(node) => walk_statement_list(node.stmts.as_deref(), returns),
        _ => {}
    }
}

fn walk_statement_list<'t, 'a>(statements: Option<&'t [Node<'a>]>, returns: &mut Vec<&'t StmtReturn<'a>>) {
    for statement in statements.unwrap_or_default() {
        walk_statements(Some(statement), returns);
    }
}

/// Whether a method body itself holds a `yield` or `yield from`; one in a
/// nested closure, function or class makes only that one a generator.
pub fn contains_yield(method_body: &Node<'_>) -> bool {
    let mut found = false;
    inspect(method_body, &mut |node| {
        found |= matches!(node, Node::ExprYield(_) | Node::ExprYieldFrom(_));
        !found
            && !matches!(
                node,
                Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_)
            )
    });
    found
}

/// Whether the variable, named with its `$`, may be rebound anywhere in the
/// body: any assignment, increment, destructuring, foreach or catch target,
/// reference binding, unset, global or static. Closures count too.
pub fn is_written(body: &Node<'_>, name: &str) -> bool {
    write_count_in(body, name) > 0
}

/// Counts the writes [`is_written`] looks for; a variable-variable write
/// counts as one, since it may write any variable.
pub fn write_count_in(body: &Node<'_>, name: &str) -> usize {
    let mut count = 0;
    inspect(body, &mut |node| {
        let mut mark = |target: Option<&Node<'_>>| count += write_count(target, name);
        match node {
            Node::ExprAssign(node) => mark(node.var.as_ref()),
            Node::ExprAssignReference(node) => {
                mark(node.var.as_ref());
                mark(node.expr.as_ref());
            }
            Node::ExprArrayItem(node) if node.ampersand_tkn.is_some() => mark(node.val.as_ref()),
            Node::ExprClosureUse(node) if node.ampersand_tkn.is_some() => mark(node.var.as_ref()),
            Node::StmtForeach(node) => {
                mark(node.key.as_ref());
                mark(node.var.as_ref());
            }
            Node::StmtCatch(node) => mark(node.var.as_ref()),
            Node::StmtGlobal(node) => node.vars.iter().flatten().for_each(|variable| mark(Some(variable))),
            Node::StmtStaticVar(node) => mark(node.var.as_ref()),
            Node::StmtUnset(node) => node.vars.iter().flatten().for_each(|variable| mark(Some(variable))),
            Node::ExprPreInc(node) => mark(node.var.as_ref()),
            Node::ExprPreDec(node) => mark(node.var.as_ref()),
            Node::ExprPostInc(node) => mark(node.var.as_ref()),
            Node::ExprPostDec(node) => mark(node.var.as_ref()),
            Node::ExprAssignBitwiseAnd(node) => mark(node.var.as_ref()),
            Node::ExprAssignBitwiseOr(node) => mark(node.var.as_ref()),
            Node::ExprAssignBitwiseXor(node) => mark(node.var.as_ref()),
            Node::ExprAssignCoalesce(node) => mark(node.var.as_ref()),
            Node::ExprAssignConcat(node) => mark(node.var.as_ref()),
            Node::ExprAssignDiv(node) => mark(node.var.as_ref()),
            Node::ExprAssignMinus(node) => mark(node.var.as_ref()),
            Node::ExprAssignMod(node) => mark(node.var.as_ref()),
            Node::ExprAssignMul(node) => mark(node.var.as_ref()),
            Node::ExprAssignPlus(node) => mark(node.var.as_ref()),
            Node::ExprAssignPow(node) => mark(node.var.as_ref()),
            Node::ExprAssignShiftLeft(node) => mark(node.var.as_ref()),
            Node::ExprAssignShiftRight(node) => mark(node.var.as_ref()),
            _ => {}
        }
        true
    });
    count
}

/// Writes of the named variable a write target holds; a variable-variable
/// (`$$name`) may write any variable.
fn write_count(target: Option<&Node<'_>>, name: &str) -> usize {
    let items = match target {
        Some(Node::ExprVariable(variable)) => {
            return match identifier_name(variable.name.as_ref()) {
                Some(own) if own != name => 0,
                _ => 1,
            };
        }
        Some(Node::ExprList(list)) => list.items.as_deref(),
        Some(Node::ExprArray(array)) => array.items.as_deref(),
        _ => return 0,
    };
    items
        .unwrap_or_default()
        .iter()
        .map(|item| match item {
            Node::ExprArrayItem(item) => write_count(item.val.as_ref(), name),
            _ => 0,
        })
        .sum()
}

/// The return type as declared before the run, as Rector reads one of another method through PHPStan's reflection
/// of the parsed files: None for a type a rule added, whose tokens come from no position in the source.
pub fn declared_return_type<'t, 'a>(return_type: Option<&'t Node<'a>>) -> Option<&'t Node<'a>> {
    let return_type = return_type?;
    let mut parsed = false;
    for_each_token(return_type, &mut |token| parsed |= token.position.is_some());
    parsed.then_some(return_type)
}

/// Renders a declared type node back to source text: identifiers, class
/// names, nullable, union and intersection types.
pub fn type_text(type_node: &Node<'_>) -> Option<String> {
    match type_node {
        Node::Identifier(node) => Some(text(node.value).to_string()),
        Node::Name(node) => join_name_parts(node.parts.as_deref(), ""),
        Node::NameFullyQualified(node) => join_name_parts(node.parts.as_deref(), "\\"),
        Node::Nullable(node) => Some(format!("?{}", type_text(node.expr.as_ref()?)?)),
        Node::Union(node) => join_types(node.types.as_deref(), "|", "", ""),
        // a DNF member like `(A&B)|null` keeps its parentheses
        Node::Intersection(node) if node.open_parenthesis_tkn.is_some() => {
            join_types(node.types.as_deref(), "&", "(", ")")
        }
        Node::Intersection(node) => join_types(node.types.as_deref(), "&", "", ""),
        _ => None,
    }
}

fn join_types(types: Option<&[Node<'_>]>, separator: &str, prefix: &str, suffix: &str) -> Option<String> {
    let parts = types
        .unwrap_or_default()
        .iter()
        .map(type_text)
        .collect::<Option<Vec<_>>>()?;
    (!parts.is_empty()).then(|| format!("{prefix}{}{suffix}", parts.join(separator)))
}

fn join_name_parts(parts: Option<&[Node<'_>]>, prefix: &str) -> Option<String> {
    let segments = parts
        .unwrap_or_default()
        .iter()
        .map(|part| match part {
            Node::NamePart(part) => Some(text(part.value)),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    (!segments.is_empty()).then(|| format!("{prefix}{}", segments.join("\\")))
}

/// The public and protected methods that must keep no return type: any a
/// subclass overrides, any whose subclasses cannot be proven, and any a trait
/// declares. Without a registry one is built from root alone. Compare with
/// `std::ptr::from_ref(method)`.
pub fn overridden_methods<'a>(
    root: &Node<'a>,
    class_registry: Option<&Registry<'_, 'a>>,
) -> HashSet<*const StmtClassMethod<'a>> {
    let mut own_registry = Registry::new();
    let class_registry = match class_registry {
        Some(class_registry) => class_registry,
        None => {
            own_registry.collect_with_resolved_names(root);
            &own_registry
        }
    };

    let mut overridden = HashSet::new();
    inspect(root, &mut |node| {
        match node {
            // the classes composing a trait, and their subclasses, are not tracked
            Node::StmtTrait(node) => {
                for method in public_methods(node.stmts.as_deref()) {
                    overridden.insert(std::ptr::from_ref(method));
                }
            }
            // an anonymous class cannot be extended
            Node::StmtClass(node) if node.name.is_some() => {
                let class_fqn = attributes_resolved_name(&node.attributes);
                for method in public_methods(node.stmts.as_deref()) {
                    // an unscanned trait may declare the method abstract with its own return type
                    let resolvable = match (class_fqn, identifier_name(method.name.as_ref())) {
                        (Some(class_fqn), Some(method_name)) if !class_registry.uses_unresolved_trait(class_fqn) => {
                            class_registry
                                .descendant_overrides(class_fqn, method_name)
                                .is_some_and(|overrides| overrides.is_empty())
                        }
                        _ => false,
                    };
                    if !resolvable {
                        overridden.insert(std::ptr::from_ref(method));
                    }
                }
            }
            _ => {}
        }
        true
    });
    overridden
}

fn public_methods<'t, 'a>(statements: Option<&'t [Node<'a>]>) -> impl Iterator<Item = &'t StmtClassMethod<'a>> {
    statements
        .unwrap_or_default()
        .iter()
        .filter_map(|statement| match statement {
            Node::StmtClassMethod(method) if !has_modifier(method, "private") => Some(&**method),
            _ => None,
        })
}

/// Identifies a node by its payload, which stays put while slots move.
fn method_address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

/// The return type to declare on each private method the resolver
/// recognises, by method node address, for [`add_types`]. resolve receives
/// the method's own returns and its body. Already-typed and bodyless methods,
/// methods without a return and methods that can fall off the end, returning
/// null implicitly, are skipped.
pub fn private_method_types<'t, 'a>(
    root: &'t Node<'a>,
    resolve: &mut dyn FnMut(&[&'t StmtReturn<'a>], &'t Node<'a>) -> Option<String>,
) -> std::collections::HashMap<usize, String> {
    let mut types = std::collections::HashMap::new();
    inspect(root, &mut |node| {
        let Node::StmtClassMethod(method) = node else {
            return true;
        };
        let Some(body) = &method.stmt else {
            return true;
        };
        if method.return_type.is_some() || !has_modifier(method, "private") {
            return true;
        }
        let returns = collect_returns(body);
        if returns.is_empty() {
            return true;
        }
        if let Some(type_name) = resolve(&returns, body)
            && always_returns(body)
        {
            types.insert(method_address(node), type_name);
        }
        true
    });
    types
}

/// Declares the return types [`private_method_types`] picked.
pub fn add_types<'a>(arena: &'a Arena, root: &mut Node<'a>, types: &std::collections::HashMap<usize, String>) {
    if types.is_empty() {
        return;
    }
    super::nodewalk::inspect_mut(root, &mut |node| {
        let address = method_address(node);
        if let Node::StmtClassMethod(method) = node
            && let Some(type_name) = types.get(&address)
        {
            add_type(arena, method, type_name);
        }
        true
    });
}

/// Adds a return type to every private method the resolver recognises. The
/// resolver gets the method's own returns and its body, and names the type.
pub fn type_methods<'a>(
    arena: &'a Arena,
    root: &mut Node<'a>,
    resolve: &mut dyn FnMut(&[&StmtReturn<'a>], &Node<'a>) -> Option<String>,
) {
    type_methods_matching(arena, root, &mut |method| has_modifier(method, "private"), resolve);
}

/// Like [`type_methods`], with accept deciding which methods are eligible. A
/// typed, bodyless, return-less or yielding method, or one that can fall off the end, is
/// never typed.
pub fn type_methods_matching<'a>(
    arena: &'a Arena,
    root: &mut Node<'a>,
    accept: &mut dyn FnMut(&StmtClassMethod<'a>) -> bool,
    resolve: &mut dyn FnMut(&[&StmtReturn<'a>], &Node<'a>) -> Option<String>,
) {
    super::nodewalk::inspect_mut(root, &mut |node| {
        let Node::StmtClassMethod(method) = node else {
            return true;
        };
        if method.return_type.is_some() || !accept(method) {
            return true;
        }
        let Some(body) = &method.stmt else {
            return true;
        };
        let returns = collect_returns(body);
        // a generator's runtime return type is Generator, not what it returns
        if returns.is_empty() || contains_yield(body) {
            return true;
        }
        let Some(type_name) = resolve(&returns, body) else {
            return true;
        };
        // a method that can fall off the end returns null implicitly
        if always_returns(body) {
            add_type(arena, method, &type_name);
        }
        true
    });
}

/// The Rector rule typing only a body that holds a try with a catch, see [`has_try_catch`].
pub const TRY_CATCH_RECTOR: &str = "AddReturnTypeFromTryCatchTypeRector";

/// Whether the body holds a try with a catch among its own statements, as
/// Rector's AddReturnTypeFromTryCatchTypeRector requires.
pub fn has_try_catch(body: &Node<'_>) -> bool {
    let Node::StmtStmtList(list) = body else {
        return false;
    };
    list.stmts.iter().flatten().any(|statement| {
        matches!(statement, Node::StmtTry(node) if node.catches.as_deref().is_some_and(|catches| !catches.is_empty()))
    })
}

/// Whether the expression is an array literal, or one the flow pass proves an array.
pub fn is_proven_array(expr: &Node<'_>, flow: &TypeMap) -> bool {
    matches!(expr, Node::ExprArray(_))
        || flow
            .get_defined(expr)
            .is_some_and(|known| !known.is_never() && known.atoms().iter().all(Atom::is_array))
}

/// A resolver for [`type_methods`] as Rector's ReturnTypeFromReturnDirectArrayRector: `array` when every return
/// yields an array literal, or a statement of the body itself does and the flow pass proves the others arrays.
pub fn direct_array_return<'a>(
    flow: std::rc::Rc<TypeMap>,
) -> impl FnMut(&[&StmtReturn<'a>], &Node<'a>) -> Option<String> {
    move |returns, body| {
        let Node::StmtStmtList(list) = body else {
            return None;
        };
        returns_direct_array(returns, list.stmts.as_deref().unwrap_or_default(), &flow).then(|| "array".to_string())
    }
}

/// Whether every return yields an array literal, or a statement of the body itself does and the flow pass proves
/// the others arrays.
pub fn returns_direct_array<'a>(returns: &[&StmtReturn<'a>], statements: &[Node<'a>], flow: &TypeMap) -> bool {
    let is_literal = |statement: &StmtReturn<'a>| matches!(statement.expr, Some(Node::ExprArray(_)));
    if returns.iter().all(|statement| is_literal(statement)) {
        return true;
    }
    statements
        .iter()
        .any(|statement| matches!(statement, Node::StmtReturn(statement) if is_literal(statement)))
        && returns
            .iter()
            .all(|statement| statement.expr.as_ref().is_some_and(|expr| is_proven_array(expr, flow)))
}

/// A resolver for [`type_methods`] requiring every returned expression to
/// classify as one and the same type.
pub fn every_return<'a>(
    classify: impl Fn(Option<&Node<'a>>) -> Option<&'static str>,
) -> impl FnMut(&[&StmtReturn<'a>], &Node<'a>) -> Option<String> {
    move |returns, _| {
        let mut type_name: Option<&str> = None;
        for return_node in returns {
            let classified = classify(return_node.expr.as_ref())?;
            if type_name.is_some_and(|type_name| type_name != classified) {
                return None;
            }
            type_name = Some(classified);
        }
        type_name.map(str::to_string)
    }
}

/// Like [`type_methods_matching`] for methods of any visibility: a public or
/// protected method passes [`overridable_gate`] first, and the constructor,
/// destructor and `__clone` are held back.
pub fn type_overridable_methods<'a>(
    arena: &'a Arena,
    root: &mut Node<'a>,
    class_registry: &crate::classresolver::Registry,
    resolve: &mut dyn FnMut(&[&StmtReturn<'a>], &Node<'a>) -> Option<String>,
) {
    let check = OverrideCheck::new(root, class_registry);
    let gate = gate(root, class_registry);
    type_methods_checked(
        arena,
        root,
        &mut |method| {
            !super::nodeutil::is_return_type_forbidden(method) && (has_modifier(method, "private") || gate(method))
        },
        &check,
        resolve,
    );
}

/// [`type_methods_matching`] through [`public_protected_gate`]. Returns whether it typed any.
pub fn type_public_protected_methods<'a>(
    arena: &'a Arena,
    root: &mut Node<'a>,
    class_registry: &crate::classresolver::Registry,
    resolve: &mut dyn FnMut(&[&StmtReturn<'a>], &Node<'a>) -> Option<String>,
) -> bool {
    let check = OverrideCheck::new(root, class_registry);
    let gate = gate(root, class_registry);
    type_methods_checked(arena, root, &mut |method| gate(method), &check, resolve)
}

/// [`type_methods_matching`], typing only what the overrides below fit. Returns whether it typed any.
pub fn type_methods_checked<'a>(
    arena: &'a Arena,
    root: &mut Node<'a>,
    accept: &mut dyn FnMut(&StmtClassMethod<'a>) -> bool,
    check: &OverrideCheck<'a, '_>,
    resolve: &mut dyn FnMut(&[&StmtReturn<'a>], &Node<'a>) -> Option<String>,
) -> bool {
    let mut typed = false;
    super::nodewalk::inspect_mut(root, &mut |node| {
        let Node::StmtClassMethod(method) = node else {
            return true;
        };
        if method.return_type.is_some() || !accept(method) {
            return true;
        }
        let Some(body) = &method.stmt else {
            return true;
        };
        let returns = collect_returns(body);
        // a generator's runtime return type is Generator, not what it returns
        if returns.is_empty() || contains_yield(body) {
            return true;
        }
        let Some(type_name) = resolve(&returns, body) else {
            return true;
        };
        // a method that can fall off the end returns null implicitly
        if always_returns(body) && check.fits(method, &type_name) {
            add_type(arena, method, &type_name);
            typed = true;
        }
        true
    });
    typed
}

/// The overrides of the methods under root in child classes. Unlike Rector, which reads the parents only, rustor sees
/// the whole project, so it adds no return type a child class would break on.
pub struct OverrideCheck<'a, 'r> {
    class_registry: &'r crate::classresolver::Registry,
    /// The class of each overridden method, none for a trait, with its overrides, none when they cannot be proven.
    methods: HashMap<*const StmtClassMethod<'a>, (Option<String>, Option<Vec<&'r Override>>)>,
}

impl<'a, 'r> OverrideCheck<'a, 'r> {
    pub fn new(root: &Node<'a>, class_registry: &'r crate::classresolver::Registry) -> Self {
        let mut methods = HashMap::new();
        inspect(root, &mut |node| {
            let (attributes, statements, in_trait) = match node {
                Node::StmtClass(class) if class.name.is_some() => (&class.attributes, &class.stmts, false),
                Node::StmtTrait(declaration) => (&declaration.attributes, &declaration.stmts, true),
                _ => return true,
            };
            let Some(class_fqn) = attributes_resolved_name(attributes) else {
                return true;
            };
            for method in public_methods(statements.as_deref()) {
                let Some(method_name) = identifier_name(method.name.as_ref()) else {
                    continue;
                };
                let overrides = if in_trait {
                    class_registry.overrides_below_trait_users(class_fqn, method_name)
                } else {
                    class_registry.descendant_overrides(class_fqn, method_name)
                };
                if overrides.as_ref().is_none_or(|overrides| !overrides.is_empty()) {
                    let class_fqn = (!in_trait).then(|| class_fqn.to_string());
                    methods.insert(std::ptr::from_ref(method), (class_fqn, overrides));
                }
            }
            true
        });
        OverrideCheck {
            class_registry,
            methods,
        }
    }

    /// Whether every override of the method keeps valid once the method declares the type.
    pub fn fits(&self, method: &StmtClassMethod<'a>, type_name: &str) -> bool {
        let Some((class_fqn, overrides)) = self.methods.get(&std::ptr::from_ref(method)) else {
            return true;
        };
        overrides.as_ref().is_some_and(|overrides| {
            overrides
                .iter()
                .all(|r#override| self.override_fits(r#override, type_name, class_fqn.as_deref()))
        })
    }

    /// Drops the types, by method node address, an override does not fit.
    pub fn retain_fitting(&self, root: &Node<'a>, types: &mut HashMap<usize, String>) {
        inspect(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node
                && let Some(type_name) = types.get(&method_address(node))
                && !self.fits(method, type_name)
            {
                types.remove(&method_address(node));
            }
            true
        });
    }

    /// An untyped override fits only the very type its own returns give it, as it gets that one in the same run.
    fn override_fits(&self, r#override: &Override, type_name: &str, class_fqn: Option<&str>) -> bool {
        let Some(own) = r#override.return_type.as_deref() else {
            return false;
        };
        if own
            .trim_start_matches('\\')
            .eq_ignore_ascii_case(type_name.trim_start_matches('\\'))
        {
            return true;
        }
        if !r#override.is_typed || [own, type_name].iter().any(|name| name.contains(['&', '('])) {
            return false;
        }
        let accepted = type_members(type_name, class_fqn);
        type_members(own, Some(&r#override.class_fqn)).iter().all(|member| {
            accepted
                .iter()
                .any(|accepted| self.member_fits(member, accepted, &r#override.class_fqn))
        })
    }

    fn member_fits(&self, member: &str, accepted: &str, override_class: &str) -> bool {
        if member == accepted || member == "never" {
            return true;
        }
        match accepted {
            "mixed" => member != "void",
            "bool" => matches!(member, "true" | "false"),
            "iterable" => member == "array",
            "static" => false,
            _ => {
                let class_name = if member == "static" { override_class } else { member };
                self.class_registry.is_subtype_of(class_name, accepted)
            }
        }
    }
}

/// The lowercased members of a union or nullable type, `self` as the class it stands for.
fn type_members(type_name: &str, class_fqn: Option<&str>) -> Vec<String> {
    let (nullable, type_name) = match type_name.strip_prefix('?') {
        Some(type_name) => (Some("null"), type_name),
        None => (None, type_name),
    };
    type_name
        .split('|')
        .chain(nullable)
        .map(|member| match class_fqn {
            Some(class_fqn) if member.eq_ignore_ascii_case("self") => class_fqn.to_lowercase(),
            _ => member.trim_start_matches('\\').to_lowercase(),
        })
        .collect()
}

/// The registry of the classes declared under root, for a rule given none.
pub fn file_registry(root: &Node<'_>) -> crate::classresolver::Registry {
    let mut class_registry = crate::classresolver::Registry::new();
    class_registry.collect(root);
    class_registry
}

/// [`overridden_methods`] against a project-wide registry.
/// Follows Rector in a trait: only a magic method, a value read from `$this` and a typed contract hold one back.
pub fn overridden_methods_in<'a>(
    root: &Node<'a>,
    class_registry: &crate::classresolver::Registry,
) -> HashSet<*const StmtClassMethod<'a>> {
    held_back_methods(root, class_registry, true)
}

/// [`overridden_methods_in`]; without `by_descendants` an override below holds no method back, as [`OverrideCheck`]
/// decides on it by its type.
fn held_back_methods<'a>(
    root: &Node<'a>,
    class_registry: &crate::classresolver::Registry,
    by_descendants: bool,
) -> HashSet<*const StmtClassMethod<'a>> {
    let mut overridden = HashSet::new();
    inspect(root, &mut |node| {
        match node {
            Node::StmtTrait(node) => {
                let trait_fqn = attributes_resolved_name(&node.attributes);
                for statement in node.stmts.iter().flatten() {
                    if let Node::StmtClassMethod(method) = statement
                        && (is_magic_besides_invoke(method)
                            || returns_untyped_this(method)
                            || is_trait_locked(method, trait_fqn, class_registry)
                            || by_descendants && is_overridden_below_trait_users(method, trait_fqn, class_registry))
                    {
                        overridden.insert(std::ptr::from_ref(&**method));
                    }
                }
            }
            Node::StmtClass(node) if node.name.is_some() => {
                let class_fqn = attributes_resolved_name(&node.attributes);
                for method in public_methods(node.stmts.as_deref()) {
                    let resolvable = match (class_fqn, identifier_name(method.name.as_ref())) {
                        (Some(class_fqn), Some(method_name)) if !class_registry.uses_unresolved_trait(class_fqn) => {
                            !by_descendants
                                || class_registry
                                    .descendant_overrides(class_fqn, method_name)
                                    .is_some_and(|overrides| overrides.is_empty())
                        }
                        _ => false,
                    };
                    if !resolvable {
                        overridden.insert(std::ptr::from_ref(method));
                    }
                }
            }
            _ => {}
        }
        true
    });
    overridden
}

/// Whether a subclass of a class using the trait overrides the method, which a return type would break.
fn is_overridden_below_trait_users(
    method: &StmtClassMethod<'_>,
    trait_fqn: Option<&str>,
    class_registry: &crate::classresolver::Registry,
) -> bool {
    !has_modifier(method, "private")
        && trait_fqn
            .zip(identifier_name(method.name.as_ref()))
            .is_some_and(|(trait_fqn, name)| class_registry.overridden_below_trait_users(trait_fqn, name))
}

/// Whether PHP calls the method by itself. Rector adds no return type to one, except `__invoke()`.
pub fn is_magic_besides_invoke(method: &StmtClassMethod<'_>) -> bool {
    identifier_name(method.name.as_ref())
        .is_some_and(|name| name.starts_with("__") && !name.eq_ignore_ascii_case("__invoke"))
}

/// Whether a used trait declares the method abstract with a native return type, which Rector leaves alone.
pub fn is_trait_locked(
    method: &StmtClassMethod<'_>,
    trait_fqn: Option<&str>,
    class_registry: &crate::classresolver::Registry,
) -> bool {
    !has_modifier(method, "private")
        && trait_fqn
            .zip(identifier_name(method.name.as_ref()))
            .is_some_and(|(trait_fqn, name)| class_registry.used_trait_types_abstract_method(trait_fqn, name))
}

/// Whether a trait method returns a value read from `$this`, which Rector takes for mixed in a trait.
pub fn returns_untyped_this(method: &StmtClassMethod<'_>) -> bool {
    let Some(body) = &method.stmt else {
        return false;
    };
    collect_returns(body)
        .iter()
        .filter_map(|statement| statement.expr.as_ref())
        .any(|expr| is_untyped_this(expr, body, 0))
}

fn is_untyped_this(expr: &Node<'_>, body: &Node<'_>, depth: usize) -> bool {
    if depth > 8 {
        return false;
    }
    let is_untyped = |node: &Option<Node<'_>>| node.as_ref().is_some_and(|node| is_untyped_this(node, body, depth + 1));
    match expr {
        Node::ExprVariable(variable) => match identifier_name(variable.name.as_ref()) {
            Some("$this") => true,
            Some(name) => assigns_untyped_this(body, name, depth),
            None => false,
        },
        Node::ExprBrackets(node) => is_untyped(&node.expr),
        Node::ExprClone(node) => is_untyped(&node.expr),
        Node::ExprPropertyFetch(node) => is_untyped(&node.var),
        Node::ExprNullsafePropertyFetch(node) => is_untyped(&node.var),
        Node::ExprMethodCall(node) => is_untyped(&node.var),
        Node::ExprNullsafeMethodCall(node) => is_untyped(&node.var),
        Node::ExprArrayDimFetch(node) => is_untyped(&node.var),
        Node::ExprStaticCall(node) => is_untyped(&node.class),
        Node::ExprClassConstFetch(node) => is_untyped(&node.class),
        Node::ExprTernary(node) => {
            is_untyped(&node.if_false)
                || is_untyped(if node.if_true.is_some() {
                    &node.if_true
                } else {
                    &node.cond
                })
        }
        Node::ExprBinaryCoalesce(node) => is_untyped(&node.left) || is_untyped(&node.right),
        _ => false,
    }
}

/// Whether the body assigns the variable, named with its `$`, a value read from `$this`.
fn assigns_untyped_this(body: &Node<'_>, name: &str, depth: usize) -> bool {
    let mut found = false;
    inspect(body, &mut |node| {
        if let Node::ExprAssign(assign) = node
            && let Some(Node::ExprVariable(variable)) = &assign.var
            && identifier_name(variable.name.as_ref()) == Some(name)
            && let Some(value) = &assign.expr
        {
            found |= is_untyped_this(value, body, depth + 1);
        }
        !found && !matches!(node, Node::ExprClosure(_) | Node::ExprArrowFunction(_))
    });
    found
}

/// What the public-protected gate needs to know of a method's class.
#[derive(Default)]
struct MethodOwner {
    in_trait: bool,
    is_abstract: bool,
    parent_fqn: Option<String>,
    has_extends: bool,
    /// The interfaces of the class, its own and the inherited ones.
    interfaces: Vec<String>,
}

/// The method gate of a rule typing public and protected class methods.
/// It reads the parents only, [`OverrideCheck`] the child classes. It holds back magic
/// methods but `__invoke()`, methods of a class using a trait that cannot be read, methods of an abstract class, methods a native parent declares, methods of a class with a
/// parent that cannot be read, and methods outside a class.
pub fn public_protected_gate<'a, 'r>(
    root: &Node<'a>,
    class_registry: &'r crate::classresolver::Registry,
) -> impl Fn(&StmtClassMethod<'a>) -> bool + use<'a, 'r>
where
    'a: 'r,
{
    gate(root, class_registry)
}

/// [`public_protected_gate`] letting private methods through.
pub fn overridable_gate<'a, 'r>(
    root: &Node<'a>,
    class_registry: &'r crate::classresolver::Registry,
) -> impl Fn(&StmtClassMethod<'a>) -> bool + use<'a, 'r>
where
    'a: 'r,
{
    let gate = gate(root, class_registry);
    move |method| has_modifier(method, "private") || gate(method)
}

fn gate<'a, 'r>(
    root: &Node<'a>,
    class_registry: &'r crate::classresolver::Registry,
) -> impl Fn(&StmtClassMethod<'a>) -> bool + use<'a, 'r>
where
    'a: 'r,
{
    let overridden = held_back_methods(root, class_registry, false);
    let mut owners = std::collections::HashMap::new();
    inspect(root, &mut |node| {
        if let Node::StmtTrait(declaration) = node {
            for statement in declaration.stmts.iter().flatten() {
                if let Node::StmtClassMethod(method) = statement {
                    let owner = MethodOwner {
                        in_trait: true,
                        ..MethodOwner::default()
                    };
                    owners.insert(std::ptr::from_ref(&**method), owner);
                }
            }
        }
        let Node::StmtClass(class) = node else {
            return true;
        };
        let mut interfaces: Vec<String> = class
            .implements
            .iter()
            .flatten()
            .filter_map(php_parser::visitor::nsresolver::resolved_name)
            .map(str::to_string)
            .collect();
        if let Some(class_fqn) = attributes_resolved_name(&class.attributes) {
            interfaces.extend(class_registry.interfaces_of(class_fqn));
        }
        for statement in class.stmts.iter().flatten() {
            if let Node::StmtClassMethod(method) = statement {
                let owner = MethodOwner {
                    in_trait: false,
                    is_abstract: has_abstract_modifier(class),
                    parent_fqn: class
                        .extends
                        .as_ref()
                        .and_then(php_parser::visitor::nsresolver::resolved_name)
                        .map(str::to_string),
                    has_extends: class.extends.is_some(),
                    interfaces: interfaces.clone(),
                };
                owners.insert(std::ptr::from_ref(&**method), owner);
            }
        }
        true
    });

    move |method| {
        if has_modifier(method, "private") || overridden.contains(&std::ptr::from_ref(method)) {
            return false;
        }
        let Some(method_name) = identifier_name(method.name.as_ref()) else {
            return false;
        };
        if method_name.starts_with("__") && !method_name.eq_ignore_ascii_case("__invoke") {
            return false;
        }
        let Some(owner) = owners.get(&std::ptr::from_ref(method)) else {
            return false;
        };
        if owner.in_trait {
            return true;
        }
        if owner.is_abstract {
            return false;
        }
        // a native interface declares it, so its return type comes from there
        if native_interface_return_type(owner.interfaces.iter().map(String::as_str), method_name).is_some() {
            return false;
        }
        match ancestry(owner, method_name, class_registry) {
            Ancestry::Free => true,
            Ancestry::Native | Ancestry::Vendor => false,
            // Rector's override guard holds back a class with an unknown parent, unless a known one declares it
            Ancestry::Unknown => false,
        }
    }
}

/// The return type a native interface among those the class implements gives the method, which Rector copies from
/// there: `mixed` for `jsonSerialize()` of a `JsonSerializable`.
pub fn native_interface_return_type<'n>(
    mut interfaces: impl Iterator<Item = &'n str>,
    method_name: &str,
) -> Option<&'static str> {
    (method_name.eq_ignore_ascii_case("jsonSerialize")
        && interfaces.any(|name| name.trim_start_matches('\\').eq_ignore_ascii_case("JsonSerializable")))
    .then_some("mixed")
}

/// What the parent classes outside the project tell about a method.
enum Ancestry {
    /// Every parent is known, and no native one declares the method.
    Free,
    /// A native class declares it, so its return type comes from there.
    Native,
    /// A vendor class declares it, so a type here may not fit.
    Vendor,
    /// A parent is neither in the registry, native nor autoloaded.
    Unknown,
}

fn ancestry(owner: &MethodOwner, method_name: &str, class_registry: &crate::classresolver::Registry) -> Ancestry {
    if !owner.has_extends {
        return Ancestry::Free;
    }
    let Some(parent_fqn) = &owner.parent_fqn else {
        return Ancestry::Unknown;
    };
    // PHPUnit's TestCase declares no test method of its own
    if parent_fqn.eq_ignore_ascii_case("PHPUnit\\Framework\\TestCase") && method_name.to_lowercase().starts_with("test")
    {
        return Ancestry::Free;
    }
    let (found, resolvable) = class_registry.inherits_visible_method(parent_fqn, method_name);
    if found || resolvable || class_registry.ancestor_draws_trait_method(parent_fqn, method_name) {
        return Ancestry::Free;
    }
    let outside = class_registry
        .parent_names(parent_fqn)
        .last()
        .copied()
        .unwrap_or(parent_fqn);
    if nativeclass::lookup_method(outside, method_name).is_some() {
        Ancestry::Native
    } else if nativeclass::exists(outside) {
        Ancestry::Free
    } else {
        match class_registry.vendor_declares_method(outside, method_name) {
            Some(false) => Ancestry::Free,
            Some(true) => Ancestry::Vendor,
            None => Ancestry::Unknown,
        }
    }
}

/// [`is_written`] with `++` and `--` left out: they keep a number a number.
pub fn is_written_besides_increment(body: &Node<'_>, name: &str) -> bool {
    let mut count = 0;
    inspect(body, &mut |node| {
        let mut mark = |target: Option<&Node<'_>>| count += write_count(target, name);
        match node {
            Node::ExprAssign(node) => mark(node.var.as_ref()),
            Node::ExprAssignReference(node) => {
                mark(node.var.as_ref());
                mark(node.expr.as_ref());
            }
            Node::ExprArrayItem(node) if node.ampersand_tkn.is_some() => mark(node.val.as_ref()),
            Node::ExprClosureUse(node) if node.ampersand_tkn.is_some() => mark(node.var.as_ref()),
            Node::StmtForeach(node) => {
                mark(node.key.as_ref());
                mark(node.var.as_ref());
            }
            Node::StmtCatch(node) => mark(node.var.as_ref()),
            Node::StmtGlobal(node) => node.vars.iter().flatten().for_each(|variable| mark(Some(variable))),
            Node::StmtStaticVar(node) => mark(node.var.as_ref()),
            Node::StmtUnset(node) => node.vars.iter().flatten().for_each(|variable| mark(Some(variable))),
            Node::ExprAssignBitwiseAnd(node) => mark(node.var.as_ref()),
            Node::ExprAssignBitwiseOr(node) => mark(node.var.as_ref()),
            Node::ExprAssignBitwiseXor(node) => mark(node.var.as_ref()),
            Node::ExprAssignCoalesce(node) => mark(node.var.as_ref()),
            Node::ExprAssignConcat(node) => mark(node.var.as_ref()),
            Node::ExprAssignDiv(node) => mark(node.var.as_ref()),
            Node::ExprAssignMinus(node) => mark(node.var.as_ref()),
            Node::ExprAssignMod(node) => mark(node.var.as_ref()),
            Node::ExprAssignMul(node) => mark(node.var.as_ref()),
            Node::ExprAssignPlus(node) => mark(node.var.as_ref()),
            Node::ExprAssignPow(node) => mark(node.var.as_ref()),
            Node::ExprAssignShiftLeft(node) => mark(node.var.as_ref()),
            Node::ExprAssignShiftRight(node) => mark(node.var.as_ref()),
            _ => {}
        }
        true
    });
    count > 0
}

/// The parameters, named with their `$`, declared with a plain `int`,
/// `float`, `string` or `bool` type, lowercased. Nullable, by-reference,
/// variadic and null-defaulting parameters are left out.
pub fn scalar_parameter_types(parameters: Option<&[Node<'_>]>) -> std::collections::HashMap<String, String> {
    let mut types = std::collections::HashMap::new();
    for parameter in parameters.unwrap_or_default() {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        if parameter.ampersand_tkn.is_some() || parameter.variadic_tkn.is_some() {
            continue;
        }
        let Some(type_name) = parameter.r#type.as_ref().and_then(type_text) else {
            continue;
        };
        let type_name = type_name.to_lowercase();
        if !["int", "float", "string", "bool"].contains(&type_name.as_str()) {
            continue;
        }
        if let Some(Node::ExprConstFetch(fetch)) = &parameter.default_value
            && is_null_name(fetch.r#const.as_ref())
        {
            continue;
        }
        let Some(Node::ExprVariable(variable)) = &parameter.var else {
            continue;
        };
        if let Some(name) = identifier_name(variable.name.as_ref()) {
            types.insert(name.to_string(), type_name);
        }
    }
    types
}

fn is_null_name(node: Option<&Node<'_>>) -> bool {
    let Some(Node::Name(name)) = node else {
        return false;
    };
    matches!(name.parts.as_deref(), Some([Node::NamePart(part)]) if text(part.value).eq_ignore_ascii_case("null"))
}

/// The plain scalar parameters of each method body under root, keyed by the
/// body's address.
pub fn method_parameter_types<'a>(
    root: &Node<'a>,
) -> std::collections::HashMap<*const Node<'a>, std::collections::HashMap<String, String>> {
    let mut types = std::collections::HashMap::new();
    inspect(root, &mut |node| {
        if let Node::StmtClassMethod(method) = node
            && let Some(body) = &method.stmt
        {
            types.insert(
                std::ptr::from_ref(body),
                scalar_parameter_types(method.params.as_deref()),
            );
        }
        true
    });
    types
}

/// Joins the types of every return of a method. Equal types are kept as
/// written; different ones need PHP 8.0 union types and are flattened into one
/// union in order of appearance. Only members PHP accepts side by side are
/// joined: no mixed, void, never, iterable, object, callable or true, no bool
/// next to false, and at most one class-like member.
pub fn merge_types(type_names: &[String], php_version: Option<&php_parser::version::Version>) -> Option<String> {
    let first = type_names.first()?;
    if type_names.iter().all(|type_name| type_name == first) {
        return Some(first.clone());
    }
    if php_version.is_some_and(|version| version.less(&php_parser::version::Version::new(8, 0))) {
        return None;
    }

    let mut members: Vec<&str> = Vec::new();
    let mut seen = HashSet::new();
    let mut class_like_count = 0;
    for type_name in type_names {
        if type_name.contains(['&', '(']) {
            return None;
        }
        let parts: Vec<&str> = match type_name.strip_prefix('?') {
            Some(rest) => vec![rest, "null"],
            None => type_name.split('|').collect(),
        };
        for part in parts {
            let lowered = part.to_lowercase();
            if seen.contains(&lowered) {
                continue;
            }
            match lowered.as_str() {
                "mixed" | "void" | "never" | "iterable" | "object" | "callable" | "true" => return None,
                "int" | "float" | "string" | "bool" | "false" | "array" | "null" => {}
                _ => class_like_count += 1,
            }
            seen.insert(lowered);
            members.push(part);
        }
    }
    if class_like_count > 1 || (seen.contains("bool") && seen.contains("false")) {
        return None;
    }
    Some(members.join("|"))
}

/// The writes [`is_written`] looks for, counted; a variable-variable write counts as one.
pub fn body_write_count(body: &Node<'_>, name: &str) -> usize {
    let mut count = 0;
    inspect(body, &mut |node| {
        let mut mark = |target: Option<&Node<'_>>| count += write_count(target, name);
        match node {
            Node::ExprAssign(node) => mark(node.var.as_ref()),
            Node::ExprAssignReference(node) => {
                mark(node.var.as_ref());
                mark(node.expr.as_ref());
            }
            Node::ExprArrayItem(node) if node.ampersand_tkn.is_some() => mark(node.val.as_ref()),
            Node::ExprClosureUse(node) if node.ampersand_tkn.is_some() => mark(node.var.as_ref()),
            Node::StmtForeach(node) => {
                mark(node.key.as_ref());
                mark(node.var.as_ref());
            }
            Node::StmtCatch(node) => mark(node.var.as_ref()),
            Node::StmtGlobal(node) => node.vars.iter().flatten().for_each(|variable| mark(Some(variable))),
            Node::StmtStaticVar(node) => mark(node.var.as_ref()),
            Node::StmtUnset(node) => node.vars.iter().flatten().for_each(|variable| mark(Some(variable))),
            Node::ExprPreInc(node) => mark(node.var.as_ref()),
            Node::ExprPreDec(node) => mark(node.var.as_ref()),
            Node::ExprPostInc(node) => mark(node.var.as_ref()),
            Node::ExprPostDec(node) => mark(node.var.as_ref()),
            Node::ExprAssignBitwiseAnd(node) => mark(node.var.as_ref()),
            Node::ExprAssignBitwiseOr(node) => mark(node.var.as_ref()),
            Node::ExprAssignBitwiseXor(node) => mark(node.var.as_ref()),
            Node::ExprAssignCoalesce(node) => mark(node.var.as_ref()),
            Node::ExprAssignConcat(node) => mark(node.var.as_ref()),
            Node::ExprAssignDiv(node) => mark(node.var.as_ref()),
            Node::ExprAssignMinus(node) => mark(node.var.as_ref()),
            Node::ExprAssignMod(node) => mark(node.var.as_ref()),
            Node::ExprAssignMul(node) => mark(node.var.as_ref()),
            Node::ExprAssignPlus(node) => mark(node.var.as_ref()),
            Node::ExprAssignPow(node) => mark(node.var.as_ref()),
            Node::ExprAssignShiftLeft(node) => mark(node.var.as_ref()),
            Node::ExprAssignShiftRight(node) => mark(node.var.as_ref()),
            _ => {}
        }
        true
    });
    count
}

/// The one class a method declares the variable's parameter as - by value,
/// not variadic, without a default and not self, static or parent - when
/// nothing in the method may rebind it.
pub fn parameter_class<'a>(method: &StmtClassMethod<'a>, expr: &Node<'_>) -> Option<&'a str> {
    let Node::ExprVariable(variable) = expr else {
        return None;
    };
    let name = identifier_name(variable.name.as_ref()).filter(|name| *name != "$this")?;
    for parameter in method.params.iter().flatten() {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        let Some(Node::ExprVariable(own)) = &parameter.var else {
            continue;
        };
        if identifier_name(own.name.as_ref()) != Some(name) {
            continue;
        }
        if parameter.ampersand_tkn.is_some()
            || parameter.variadic_tkn.is_some()
            || parameter.default_value.is_some()
            || method.stmt.as_ref().is_some_and(|body| is_written(body, name))
        {
            return None;
        }
        let parameter_type = parameter.r#type.as_ref()?;
        if let Node::Name(type_name) = parameter_type
            && let Some([Node::NamePart(part)]) = type_name.parts.as_deref()
            && ["self", "static", "parent"]
                .iter()
                .any(|keyword| text(part.value).eq_ignore_ascii_case(keyword))
        {
            return None;
        }
        if !matches!(
            parameter_type,
            Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)
        ) {
            return None;
        }
        return php_parser::visitor::nsresolver::resolved_name(parameter_type);
    }
    None
}

/// Like [`always_returns`], with `exit` and `die` ending a path too.
pub fn always_terminates(stmt: &Node<'_>) -> bool {
    match stmt {
        Node::StmtExpression(node) => matches!(node.expr, Some(Node::ExprExit(_))),
        Node::StmtStmtList(node) => last_always_terminates(node.stmts.as_deref()),
        Node::StmtIf(node) => {
            let (Some(body), Some(otherwise)) = (&node.stmt, &node.r#else) else {
                return false;
            };
            always_terminates(body)
                && always_terminates(otherwise)
                && node.else_if.iter().flatten().all(always_terminates)
        }
        Node::StmtElseIf(node) => node.stmt.as_ref().is_some_and(always_terminates),
        Node::StmtElse(node) => node.stmt.as_ref().is_some_and(always_terminates),
        Node::StmtTry(node) => {
            last_always_terminates(node.stmts.as_deref()) && node.catches.iter().flatten().all(always_terminates)
        }
        Node::StmtCatch(node) => last_always_terminates(node.stmts.as_deref()),
        Node::StmtSwitch(node) => {
            let cases = node.cases.as_deref().unwrap_or_default();
            if !cases.iter().any(|case| matches!(case, Node::StmtDefault(_))) || contains_jump(stmt) {
                return false;
            }
            match cases.last() {
                Some(Node::StmtCase(case)) => last_always_terminates(case.stmts.as_deref()),
                Some(Node::StmtDefault(case)) => last_always_terminates(case.stmts.as_deref()),
                _ => false,
            }
        }
        _ => always_returns(stmt),
    }
}

/// Whether the last statement of a list always terminates, as
/// [`always_terminates`] judges it.
pub fn last_always_terminates(statements: Option<&[Node<'_>]>) -> bool {
    statements.and_then(<[Node<'_>]>::last).is_some_and(always_terminates)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{print, with_expression, with_root};

    fn first_method<'t, 'a>(root: &'t Node<'a>) -> &'t StmtClassMethod<'a> {
        let mut found = None;
        inspect(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node {
                found.get_or_insert(&**method);
            }
            found.is_none()
        });
        found.expect("method")
    }

    fn method_body(source: &str, f: impl FnOnce(&Node<'_>)) {
        with_root(source, |_, root| f(first_method(root).stmt.as_ref().expect("body")));
    }

    #[test]
    fn expression_types() {
        for (expression, expected) in [
            ("'a'", Some("string")),
            ("$a . 'b'", Some("string")),
            ("1", Some("int")),
            ("$a <=> $b", Some("int")),
            ("1.5", Some("float")),
            ("[]", Some("array")),
            ("(object) []", Some("object")),
            ("TRUE", Some("bool")),
            ("null", None),
            ("$a === $b", Some("bool")),
            ("isset($a)", Some("bool")),
            ("new Foo()", Some("Foo")),
            ("new self()", None),
            ("new Foo\\Bar()", None),
            ("new \\Foo()", None),
            ("$a + 1", None),
            ("'a' . $b", Some("string")),
            ("'a' . str_replace('a', 'b', $c)", None),
            ("(preg_replace('/a/', 'b', $c)) . 'a'", None),
            ("'a' . str_replace('a', 'b', $c) . 'd'", Some("string")),
        ] {
            let actual = with_expression(expression, |expr| expression_type(expr).map(str::to_string));
            assert_eq!(actual.as_deref(), expected, "{expression}");
        }
    }

    #[test]
    fn always_returns_cases() {
        for (body, expected) in [
            ("return 1;", true),
            ("return;", false),
            ("throw new E();", true),
            ("if ($a) { return 1; }", false),
            (
                "if ($a) { return 1; } elseif ($b) { return 2; } else { return 3; }",
                true,
            ),
            (
                "if ($a) { return 1; } elseif ($b) { $c = 1; } else { return 3; }",
                false,
            ),
            ("try { return 1; } catch (E $e) { return 2; }", true),
            ("try { return 1; } catch (E $e) { }", false),
            ("foreach ($a as $b) { return 1; }", false),
            ("switch ($a) { case 1: $b = 1; default: return 2; }", true),
            ("switch ($a) { case 1: return 1; }", false),
            ("switch ($a) { default: case 1: return 1; case 2: return 2; }", false),
            ("switch ($a) { case 1: break; default: return 2; }", false),
            ("exit;", false),
            ("while (true) { if ($a) { return 1; } }", true),
            ("while (true) { if ($a) { break; } return 1; }", false),
            (
                "while (true) { $f = function () { foreach ([] as $b) { break; } }; return 1; }",
                true,
            ),
            ("while ($a) { return 1; }", false),
            ("do { return 1; } while ($a);", true),
            ("do { if ($a) { continue; } return 1; } while ($a);", false),
            ("do { $a++; } while (true);", true),
        ] {
            let source = format!("<?php class A {{ function f() {{ {body} }} }}");
            method_body(&source, |stmt| assert_eq!(always_returns(stmt), expected, "{body}"));
        }
    }

    #[test]
    fn collects_own_returns_only() {
        let source = "<?php class A { function f() {
            if ($a) { return 1; }
            foreach ($b as $c) { try { return 2; } finally { return 3; } }
            $d = function () { return 4; };
            $e = fn () => 5;
            return 6;
        } }";
        method_body(source, |stmt| {
            let printed: Vec<String> = collect_returns(stmt)
                .into_iter()
                .map(|node| {
                    print(node.expr.as_ref().expect("expr"))
                        .trim_start_matches("<?php")
                        .trim()
                        .to_string()
                })
                .collect();
            assert_eq!(printed, ["1", "2", "3", "6"]);
        });
    }

    #[test]
    fn detects_yield() {
        method_body("<?php class A { function f() { yield 1; } }", |stmt| {
            assert!(contains_yield(stmt))
        });
        method_body("<?php class A { function f() { $a = yield from g(); } }", |stmt| {
            assert!(contains_yield(stmt))
        });
        method_body("<?php class A { function f() { return 1; } }", |stmt| {
            assert!(!contains_yield(stmt))
        });
        method_body(
            "<?php class A { function f() { return function () { yield 1; }; } }",
            |stmt| assert!(!contains_yield(stmt)),
        );
    }

    #[test]
    fn written_variables() {
        for (body, expected) in [
            ("return $a;", false),
            ("$a = 1;", true),
            ("$b = 1;", false),
            ("$a .= 'x';", true),
            ("$a++;", true),
            ("[$b, [$a]] = $c;", true),
            ("list($b) = $c;", false),
            ("foreach ($c as $a) {}", true),
            ("foreach ($c as $a => $b) {}", true),
            ("try {} catch (E $a) {}", true),
            ("unset($a);", true),
            ("global $a;", true),
            ("static $a;", true),
            ("$b = &$a;", true),
            ("$b = [&$a];", true),
            ("$f = function () use (&$a) {};", true),
            ("$f = function () use ($a) {};", false),
            ("$$b = 1;", true),
        ] {
            let source = format!("<?php class A {{ function f($a) {{ {body} }} }}");
            method_body(&source, |stmt| assert_eq!(is_written(stmt, "$a"), expected, "{body}"));
        }
    }

    #[test]
    fn renders_type_text() {
        for (declared, expected) in [
            ("int", Some("int")),
            ("?Foo", Some("?Foo")),
            ("Foo\\Bar", Some("Foo\\Bar")),
            ("\\Foo\\Bar", Some("\\Foo\\Bar")),
            ("int|string|null", Some("int|string|null")),
            ("A&B", Some("A&B")),
            ("(A&B)|null", Some("(A&B)|null")),
            ("namespace\\Foo", None),
        ] {
            let source = format!("<?php function f({declared} $a) {{}}");
            with_root(&source, |_, root| {
                let mut found = None;
                inspect(root, &mut |node| {
                    if let Node::Parameter(parameter) = node {
                        found = parameter.r#type.as_ref().map(type_text);
                    }
                    true
                });
                assert_eq!(found.flatten().as_deref(), expected, "{declared}");
            });
        }
    }

    #[test]
    fn adds_return_type() {
        with_root("<?php class A { private function f() { return 1; } }", |arena, root| {
            inspect_method_mut(root, &mut |method| add_type(arena, method, "int"));
            assert_eq!(print(root), "<?php class A { private function f(): int { return 1; } }");
        });
    }

    fn inspect_method_mut<'a>(root: &mut Node<'a>, edit: &mut dyn FnMut(&mut StmtClassMethod<'a>)) {
        super::super::nodewalk::inspect_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node {
                edit(method);
            }
            true
        });
    }

    #[test]
    fn overridden_methods_cases() {
        let source = "<?php
            class Base { public function kept() {} public function overridden() {} private function own() {} }
            class Child extends Base { public function overridden() {} }
            class Unknown extends Missing { public function a() {} }
            trait T { public function fromTrait() {} private function own() {} }
            class UsesTrait { use Other; public function b() {} }
            $x = new class { public function anonymous() {} };";
        with_root(source, |_, root| {
            let overridden = overridden_methods(root, None);
            let mut names = Vec::new();
            inspect(root, &mut |node| {
                if let Node::StmtClassMethod(method) = node
                    && overridden.contains(&std::ptr::from_ref(&**method))
                {
                    names.push(identifier_name(method.name.as_ref()).unwrap_or_default());
                }
                true
            });
            assert_eq!(names, ["overridden", "fromTrait", "b"]);
        });
    }

    #[test]
    fn gate_reads_every_parent_it_can() {
        let source = "<?php
            trait Draws { public function drawn() {} }
            abstract class Half extends Missing { use Draws; public function declared() {} }
            class OfHalf extends Half { public function drawn() {} public function declared() {} public function heldByMissing() {} }
            class OfMissing extends Missing { public function alsoHeld() {} private function own() {} }
            class OfNative extends \\ArrayObject { public function count() {} public function besideNative() {} }
            class OfVendor extends Vendor { public function inVendor() {} public function besideVendor() {} }
            $x = new class extends OfNative { public function anonymous() {} };
            $y = new class extends Missing { public function heldAnonymous() {} };";
        with_root(source, |_, root| {
            let passing = |class_registry: &crate::classresolver::Registry| {
                let gate = overridable_gate(root, class_registry);
                let mut names = Vec::new();
                inspect(root, &mut |node| {
                    if let Node::StmtClassMethod(method) = node
                        && gate(method)
                    {
                        names.push(identifier_name(method.name.as_ref()).unwrap_or_default());
                    }
                    true
                });
                names
            };
            let mut class_registry = file_registry(root);
            assert_eq!(
                passing(&class_registry),
                ["drawn", "drawn", "declared", "own", "besideNative", "anonymous"]
            );

            let mut signatures = crate::classsignature::Collector::new();
            with_root("<?php class Vendor { public function inVendor() {} }", |_, vendor| {
                signatures.collect(vendor);
            });
            class_registry.set_signatures(std::sync::Arc::new(signatures));
            assert_eq!(
                passing(&class_registry),
                [
                    "drawn",
                    "drawn",
                    "declared",
                    "own",
                    "besideNative",
                    "besideVendor",
                    "anonymous"
                ]
            );
        });
    }

    #[test]
    fn override_check_reads_child_classes() {
        let source = "<?php
            class Model {}
            class User extends Model {}
            class Base {
                public function declared() {}
                protected function plain() {}
                public function unknown() {}
                public function fluent() {}
                public function model() {}
                public function half() {}
                public function notOverridden() {}
                private function own() {}
            }
            class Child extends Base {
                public function declared(): string {}
                protected function plain() { return 'a'; }
                public function unknown() { return $this->load(); }
                public function fluent(): self {}
                public function model(): User {}
                public function own() { return 1; }
            }
            abstract class Half extends Base { public function half() { return 'a'; } }
            trait Draws { public function drawn() {} public function free() {} }
            class UsesTrait { use Draws; }
            class BelowTrait extends UsesTrait { public function drawn(): int {} }";
        with_root(source, |_, root| {
            let class_registry = file_registry(root);
            let check = OverrideCheck::new(root, &class_registry);
            let fits = |name: &str, type_name: &str| {
                let mut found = None;
                inspect(root, &mut |node| {
                    if let Node::StmtClassMethod(method) = node
                        && found.is_none()
                        && identifier_name(method.name.as_ref()) == Some(name)
                    {
                        found = Some(check.fits(method, type_name));
                    }
                    true
                });
                found.unwrap()
            };
            for (name, type_name, expected) in [
                ("declared", "string", true),
                ("declared", "?string", true),
                ("declared", "int|string", true),
                ("declared", "mixed", true),
                ("declared", "int", false),
                ("plain", "string", true),
                // the child gets `string` in a rule of its own, that may not run
                ("plain", "?string", false),
                ("unknown", "string", false),
                ("fluent", "self", true),
                ("fluent", "\\Base", true),
                ("fluent", "static", false),
                ("model", "\\Model", true),
                ("model", "\\User", true),
                ("model", "\\Child", false),
                ("half", "string", false),
                ("notOverridden", "string", true),
                ("own", "string", true),
                ("drawn", "int", true),
                ("drawn", "string", false),
                ("free", "string", true),
            ] {
                assert_eq!(fits(name, type_name), expected, "{name}(): {type_name}");
            }
        });
    }

    #[test]
    fn holds_back_trait_methods_as_rector() {
        let source = "<?php
            trait Contract { abstract public function locked(): int; abstract public function free(); }
            trait T {
                use Contract;
                public function locked() { return 'a'; }
                public function free() { return 'a'; }
                public function literal() { return 'a'; }
                public function concat() { return 'a' . $this->name; }
                public function fluent() { return $this; }
                private function ownFluent() { return $this; }
                public function property() { return $this->name; }
                public function call() { return $this->name()->first(); }
                public function branch($x) { return $x ? 1 : $this->count; }
                public function fallback() { return $this->count ?: 1; }
                public function variable() { $count = $this->count; return $count; }
                public function __get($name) { return 'a'; }
                public function __invoke() { return 'a'; }
            }";
        with_root(source, |_, root| {
            let overridden = overridden_methods_in(root, &file_registry(root));
            let mut names = Vec::new();
            inspect(root, &mut |node| {
                if let Node::StmtClassMethod(method) = node
                    && overridden.contains(&std::ptr::from_ref(&**method))
                {
                    names.push(identifier_name(method.name.as_ref()).unwrap_or_default());
                }
                true
            });
            assert_eq!(
                names,
                [
                    "locked",
                    "fluent",
                    "ownFluent",
                    "property",
                    "call",
                    "branch",
                    "fallback",
                    "variable",
                    "__get"
                ]
            );
        });
    }
}
