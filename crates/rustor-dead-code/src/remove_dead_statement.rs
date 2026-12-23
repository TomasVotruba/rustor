//! Drops an expression statement whose value is thrown away and whose
//! evaluation does nothing: a literal, a variable read, a comparison or
//! arithmetic over those, an `isset()`, a bare closure. Calls wrapped in
//! operators that run no user code are kept, each as its own statement. A
//! property fetch, `&&`, `||`, `??` and a statement carrying a comment stay,
//! so does a string conversion of what may be an object, as it runs __toString().
//! A lone read of an own property that cannot run code or throw goes.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use php_parser::ast::{Arena, Identifier, IntoNode, Node, StmtClass, StmtNop, Vec};
use php_parser::token::Token;
use php_parser::visitor::walk_mut::for_each_child_mut;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::flow::{Atom, TypeMap};
use rustor_base::rule::internal::nativetype::{Kind, LazyResolver};
use rustor_base::rule::internal::nodeutil::{has_modifier_in, identifier_name, name_text, node_id};
use rustor_base::rule::internal::nodewalk::{
    comment_text, expression_statements, inspect, leading_token, remove_statements, rewrite_statements,
    set_leading_trivia, token_text,
};

/// Removes expression statements that have no effect.
#[derive(Default)]
pub struct RemoveDeadStatement {
    signatures: Option<Arc<Collector>>,
}

impl RemoveDeadStatement {
    pub fn new() -> Self {
        Self::default()
    }

    /// Also types the calls of functions and methods of other scanned files.
    pub fn with_collector(signatures: Arc<Collector>) -> Self {
        RemoveDeadStatement {
            signatures: Some(signatures),
        }
    }
}

impl Rule for RemoveDeadStatement {
    fn name(&self) -> &'static str {
        "remove-dead-statement"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let analysis = Analysis::new(root, context, context.types(root, self.signatures.as_deref()));
        let arena = context.arena;
        let mut changed = false;
        rewrite_statements(root, &mut |statements| changed |= analysis.clean(arena, statements));
        changed
    }
}

/// What the file proves about the subscripted expressions.
struct Analysis {
    /// The subscripted expressions proven to hold an object
    objects: HashSet<usize>,
    /// The `$this->property` and `self::$property` reads that run no code and cannot throw
    quiet_property_reads: HashSet<usize>,
    types: Rc<TypeMap>,
}

impl Analysis {
    fn new<'a>(root: &Node<'a>, context: &FileContext<'a>, types: Rc<TypeMap>) -> Self {
        let resolver = LazyResolver::cached(root, context);
        let mut objects = HashSet::new();
        let mut quiet_property_reads = HashSet::new();
        inspect(root, &mut |node| {
            if let Node::StmtClass(class) = node {
                collect_quiet_property_reads(class, &mut quiet_property_reads);
            }
            if let Node::ExprArrayDimFetch(dim_fetch) = node
                && let Some(var) = &dim_fetch.var
                && resolver.kind(var) == Kind::Object
            {
                objects.insert(node_id(var));
            }
            true
        });
        Analysis {
            objects,
            quiet_property_reads,
            types,
        }
    }

    /// Unwraps the statements that only need their calls kept and drops those
    /// that need nothing kept.
    fn clean<'a>(&self, arena: &'a Arena, statements: &mut Vec<'a, Node<'a>>) -> bool {
        let mut changed = false;
        let all = std::mem::replace(statements, Vec::new_in(arena));
        for mut statement in all {
            let Node::StmtExpression(expression) = &mut statement else {
                statements.push(statement);
                continue;
            };
            let Some(semicolon) = expression.semi_colon_tkn else {
                statements.push(statement);
                continue;
            };
            let living = expression
                .expr
                .as_ref()
                .map(|expr| self.living_code(expr))
                .unwrap_or_default();
            let own = expression.expr.as_ref().and_then(leading_token);
            changed |= !living.is_empty();
            if living.len() == 1 {
                if let Some(expr) = &mut expression.expr {
                    let mut taken = take_nodes(arena, expr, &living);
                    // the kept call takes over the statement's leading whitespace and comments
                    if let Some(own) = own {
                        set_leading_trivia(arena, &mut taken[0], own.free_floating);
                    }
                    expression.expr = taken.pop();
                }
            } else if living.len() > 1 {
                let taken = match &mut expression.expr {
                    Some(expr) => take_nodes(arena, expr, &living),
                    None => std::vec::Vec::new(),
                };
                let mut replacements = expression_statements(arena, taken, &statement);
                // like Rector's clone of the statement, the first keeps its leading blank line
                if let Some(trivia) = own.and_then(|own| own.free_floating)
                    && let Some(first) = replacements.first_mut()
                {
                    set_leading_trivia(arena, first, Some(trivia));
                }
                statements.extend(replacements);
                continue;
            }
            // a `?>` the parser merged into the semicolon is output, so it stays behind
            let value = semicolon.bytes();
            if value.len() > 1
                && value[0] == b';'
                && let Node::StmtExpression(expression) = &statement
                && self.is_removable(&statement, expression.expr.as_ref())
            {
                changed = true;
                let rest: &'a [u8] = arena.alloc_slice_copy(&value[1..]);
                let token = arena.alloc(Token {
                    id: semicolon.id,
                    value: Some(rest),
                    position: None,
                    free_floating: None,
                });
                statement = StmtNop {
                    semi_colon_tkn: Some(token),
                    ..Default::default()
                }
                .node(arena);
            }
            statements.push(statement);
        }

        remove_statements(arena, statements, &mut |statement| {
            let removed = matches!(statement, Node::StmtExpression(expression)
                if expression.semi_colon_tkn.is_some_and(|semicolon| semicolon.bytes() == b";")
                    && self.is_removable(statement, expression.expr.as_ref()));
            changed |= removed;
            removed
        });
        changed
    }

    /// Whether a statement does nothing and carries no comment.
    fn is_removable(&self, statement: &Node<'_>, expr: Option<&Node<'_>>) -> bool {
        comment_text(statement).is_empty()
            && (self.is_dead(expr) || expr.is_some_and(|node| self.quiet_property_reads.contains(&node_id(node))))
    }

    /// The addresses of the parts of an expression that must still run once
    /// its value is thrown away, when the rest is dead code or operators that
    /// run no user code.
    fn living_code(&self, expr: &Node<'_>) -> std::vec::Vec<usize> {
        if is_standalone(Some(expr)) || self.is_dead(Some(expr)) {
            return std::vec::Vec::new();
        }
        self.collect_living(Some(expr)).unwrap_or_default()
    }

    /// The standalone parts of an expression in evaluation order, none on a
    /// part that is neither standalone nor dead.
    fn collect_living(&self, expr: Option<&Node<'_>>) -> Option<std::vec::Vec<usize>> {
        let node = expr?;
        if is_standalone(expr) {
            return Some(vec![node_id(node)]);
        }
        if self.is_dead(expr) {
            return Some(std::vec::Vec::new());
        }
        if let Some(inner) = unwrap(node) {
            return self.collect_living(inner);
        }
        if let Some((left, right)) = evaluated_operands(node) {
            let mut living = self.collect_living(left)?;
            living.extend(self.collect_living(right)?);
            return Some(living);
        }
        match node {
            Node::ExprArrayDimFetch(dim_fetch) => {
                if dim_fetch.dim.is_none() || self.may_be_object(dim_fetch.var.as_ref()) {
                    return None;
                }
                return self.collect_all(&[dim_fetch.var.as_ref(), dim_fetch.dim.as_ref()]);
            }
            Node::ExprIsset(isset) => {
                let vars: std::vec::Vec<Option<&Node<'_>>> = isset.vars.iter().flatten().map(Some).collect();
                return self.collect_all(&vars);
            }
            Node::ExprCastString(n) => {
                if self.may_hold_object(n.expr.as_ref()) {
                    return Some(vec![node_id(node)]);
                }
                return self.collect_living(n.expr.as_ref());
            }
            Node::ExprBinaryConcat(n) => {
                let mut living = self.collect_living(n.left.as_ref())?;
                let right = self.collect_living(n.right.as_ref())?;
                if (living.is_empty() && self.may_hold_object(n.left.as_ref()))
                    || (right.is_empty() && self.may_hold_object(n.right.as_ref()))
                {
                    return Some(vec![node_id(node)]);
                }
                living.extend(right);
                return Some(living);
            }
            Node::ScalarEncapsed(n) => return self.collect_interpolation(node, n.parts.as_deref()),
            Node::ScalarHeredoc(n) => return self.collect_interpolation(node, n.parts.as_deref()),
            // `call()::CONSTANT` only reads a constant of the class the call returns
            Node::ExprClassConstFetch(fetch)
                if !is_name(fetch.class.as_ref()) && identifier_name(fetch.r#const.as_ref()).is_some() =>
            {
                return self.collect_living(fetch.class.as_ref());
            }
            _ => {}
        }
        None
    }

    /// The living parts of an interpolated string, all of it when a part may be an object.
    fn collect_interpolation(&self, node: &Node<'_>, parts: Option<&[Node<'_>]>) -> Option<std::vec::Vec<usize>> {
        let mut living = std::vec::Vec::new();
        for part in interpolated(parts)? {
            if self.may_hold_object(Some(part)) {
                return Some(vec![node_id(node)]);
            }
            living.extend(self.collect_living(Some(part))?);
        }
        Some(living)
    }

    fn collect_all(&self, exprs: &[Option<&Node<'_>>]) -> Option<std::vec::Vec<usize>> {
        let mut living = std::vec::Vec::new();
        for expr in exprs {
            living.extend(self.collect_living(*expr)?);
        }
        Some(living)
    }

    /// Whether a subscripted expression may hold an object implementing
    /// ArrayAccess: `$this`, a variable proven to hold an object, a `new`, or
    /// a call or fetch whose value the subscript reads.
    fn may_be_object(&self, expr: Option<&Node<'_>>) -> bool {
        if let Some(node) = expr
            && self.objects.contains(&node_id(node))
        {
            return true;
        }
        match expr {
            Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()) == Some("$this"),
            Some(Node::ExprArrayDimFetch(dim_fetch)) => {
                dim_fetch.dim.is_none() || self.may_be_object(dim_fetch.var.as_ref())
            }
            _ => !self.is_dead(expr) && !is_variable_variable(expr),
        }
    }

    /// Whether evaluating an expression and dropping its value does nothing.
    fn is_dead(&self, expr: Option<&Node<'_>>) -> bool {
        let Some(node) = expr else {
            return false;
        };
        match node {
            Node::ScalarString(_)
            | Node::ScalarLnumber(_)
            | Node::ScalarDnumber(_)
            | Node::ScalarMagicConstant(_)
            | Node::ExprClosure(_) => return true,
            Node::ExprConstFetch(fetch) => {
                // an undefined constant throws
                let name = fetch
                    .r#const
                    .as_ref()
                    .map(token_text)
                    .unwrap_or_default()
                    .trim_start_matches('\\')
                    .to_lowercase();
                return name == "true" || name == "false" || name == "null";
            }
            Node::ExprClassConstFetch(fetch) => {
                return identifier_name(fetch.r#const.as_ref())
                    .is_some_and(|constant| constant.eq_ignore_ascii_case("class"))
                    && is_name(fetch.class.as_ref());
            }
            Node::ExprVariable(variable) => return matches!(variable.name, Some(Node::Identifier(_))),
            Node::ExprBrackets(n) => return self.is_dead(n.expr.as_ref()),
            Node::ExprBooleanNot(n) => return self.is_dead(n.expr.as_ref()),
            Node::ExprUnaryMinus(n) => return self.is_dead(n.expr.as_ref()),
            Node::ExprUnaryPlus(n) => return self.is_dead(n.expr.as_ref()),
            Node::ExprBitwiseNot(n) => return self.is_dead(n.expr.as_ref()),
            Node::ExprCastBool(n) => return self.is_dead(n.expr.as_ref()),
            Node::ExprCastInt(n) => return self.is_dead(n.expr.as_ref()),
            Node::ExprCastDouble(n) => return self.is_dead(n.expr.as_ref()),
            Node::ExprCastArray(n) => return self.is_dead(n.expr.as_ref()),
            Node::ExprCastObject(n) => return self.is_dead(n.expr.as_ref()),
            // a string cast of an object runs __toString()
            Node::ExprCastString(n) => return self.is_dead_string(n.expr.as_ref()),
            Node::ExprBinaryConcat(n) => {
                return self.is_dead_string(n.left.as_ref()) && self.is_dead_string(n.right.as_ref());
            }
            Node::ScalarEncapsed(n) => return self.is_dead_interpolation(n.parts.as_deref()),
            Node::ScalarHeredoc(n) => return self.is_dead_interpolation(n.parts.as_deref()),
            Node::ExprInstanceOf(n) => {
                return is_class_reference(n.class.as_ref()) && self.is_dead(n.expr.as_ref());
            }
            Node::ExprIsset(isset) => {
                return isset
                    .vars
                    .iter()
                    .flatten()
                    .all(|variable| self.is_quiet_fetch(Some(variable)));
            }
            Node::ExprArrayDimFetch(dim_fetch) => {
                return self.is_quiet_fetch(expr) && !self.may_be_object(dim_fetch.var.as_ref());
            }
            Node::ExprEmpty(empty) => return self.is_quiet_fetch(empty.expr.as_ref()),
            _ => {}
        }
        match evaluated_operands(node) {
            Some((left, right)) => self.is_dead(left) && self.is_dead(right),
            None => false,
        }
    }

    /// Whether converting an expression to string does nothing.
    fn is_dead_string(&self, expr: Option<&Node<'_>>) -> bool {
        is_scalar(expr) || (self.is_dead(expr) && !self.may_hold_object(expr))
    }

    fn is_dead_interpolation(&self, parts: Option<&[Node<'_>]>) -> bool {
        interpolated(parts).is_some_and(|parts| parts.iter().all(|part| self.is_dead_string(Some(part))))
    }

    /// Whether an expression may hold an object, unless its type proves otherwise.
    fn may_hold_object(&self, expr: Option<&Node<'_>>) -> bool {
        let Some(node) = expr else {
            return false;
        };
        match self.types.get(node) {
            Some(known) => known
                .atoms()
                .iter()
                .any(|atom| atom.is_object() || matches!(atom, Atom::Iterable | Atom::Callable)),
            None => !is_scalar(expr),
        }
    }

    /// Whether an isset() or empty() operand is a plain variable, or an array
    /// subscript of one with dead keys.
    fn is_quiet_fetch(&self, expr: Option<&Node<'_>>) -> bool {
        match expr {
            Some(Node::ExprVariable(variable)) => matches!(variable.name, Some(Node::Identifier(_))),
            Some(Node::ExprArrayDimFetch(dim_fetch)) => {
                dim_fetch.dim.is_some()
                    && self.is_dead(dim_fetch.dim.as_ref())
                    && self.is_quiet_fetch(dim_fetch.var.as_ref())
            }
            _ => false,
        }
    }
}

/// Collects the reads of the class's own properties, in its methods, that run no code and cannot throw: of a
/// property without a get hook and with a default value, an untyped or a promoted one. Like Rector, which keeps
/// a read that may call __get(), it skips a class with a parent, a trait or a __get() method.
fn collect_quiet_property_reads(class: &StmtClass<'_>, reads: &mut HashSet<usize>) {
    if class.extends.is_some() {
        return;
    }
    let members = class.stmts.as_deref().unwrap_or_default();
    // the name and whether the property is static, of each quiet property
    let mut quiet: HashSet<(&str, bool)> = HashSet::new();
    for member in members {
        match member {
            Node::StmtTraitUse(_) => return,
            Node::StmtClassMethod(method) => {
                if identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("__get")) {
                    return;
                }
                for param in method.params.as_deref().unwrap_or_default() {
                    if let Node::Parameter(param) = param
                        && param.modifiers.as_ref().is_some_and(|modifiers| !modifiers.is_empty())
                        && param.hooks.is_none()
                        && let Some(name) = variable_name(param.var.as_ref())
                    {
                        quiet.insert((name, false));
                    }
                }
            }
            Node::StmtPropertyList(list) if list.hooks.is_none() => {
                let is_static = has_modifier_in(list.modifiers.as_deref(), "static");
                for property in list.props.as_deref().unwrap_or_default() {
                    if let Node::StmtProperty(property) = property
                        && (list.r#type.is_none() || property.expr.is_some())
                        && let Some(name) = variable_name(property.var.as_ref())
                    {
                        quiet.insert((name, is_static));
                    }
                }
            }
            _ => {}
        }
    }
    if quiet.is_empty() {
        return;
    }
    for member in members {
        let Node::StmtClassMethod(method) = member else {
            continue;
        };
        let Some(body) = &method.stmt else {
            continue;
        };
        inspect(body, &mut |node| {
            let read = match node {
                // `$this` there is another object
                Node::StmtClass(_) => return false,
                Node::ExprPropertyFetch(fetch) => {
                    variable_name(fetch.var.as_ref()) == Some("this")
                        && identifier_name(fetch.prop.as_ref()).is_some_and(|name| quiet.contains(&(name, false)))
                }
                Node::ExprStaticPropertyFetch(fetch) => {
                    fetch.class.as_ref().is_some_and(|class| {
                        let class = identifier_name(Some(class)).map_or_else(|| name_text(class), str::to_string);
                        class.eq_ignore_ascii_case("self") || class.eq_ignore_ascii_case("static")
                    }) && variable_name(fetch.prop.as_ref()).is_some_and(|name| quiet.contains(&(name, true)))
                }
                _ => false,
            };
            if read {
                reads.insert(node_id(node));
            }
            true
        });
    }
}

/// The name of a plain variable, without the `$`.
fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    match node {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref())?.strip_prefix('$'),
        _ => None,
    }
}

/// Moves the nodes at the addresses out of the expression, in the order of
/// the addresses. Each slot keeps a token-only stand-in carrying the moved
/// node's leading token, so the statement still prints its leading trivia.
fn take_nodes<'a>(arena: &'a Arena, expr: &mut Node<'a>, addresses: &[usize]) -> std::vec::Vec<Node<'a>> {
    let wanted: HashSet<usize> = addresses.iter().copied().collect();
    let mut taken = HashMap::new();
    if wanted.contains(&node_id(expr)) {
        let stand_in = stand_in(arena, expr);
        taken.insert(node_id(expr), std::mem::replace(expr, stand_in));
    } else {
        take_children(arena, expr, &wanted, &mut taken);
    }
    addresses.iter().filter_map(|address| taken.remove(address)).collect()
}

fn take_children<'a>(
    arena: &'a Arena,
    node: &mut Node<'a>,
    wanted: &HashSet<usize>,
    taken: &mut HashMap<usize, Node<'a>>,
) {
    for_each_child_mut(node, &mut |child| {
        let child_address = node_id(child);
        if wanted.contains(&child_address) {
            let stand_in = stand_in(arena, child);
            taken.insert(child_address, std::mem::replace(child, stand_in));
        } else {
            take_children(arena, child, wanted, taken);
        }
    });
}

fn stand_in<'a>(arena: &'a Arena, node: &Node<'a>) -> Node<'a> {
    Identifier {
        identifier_tkn: leading_token(node),
        ..Default::default()
    }
    .node(arena)
}

/// The expressions an interpolated string converts, none when one is not a plain expression.
fn interpolated<'t, 'a>(parts: Option<&'t [Node<'a>]>) -> Option<std::vec::Vec<&'t Node<'a>>> {
    let mut exprs = std::vec::Vec::new();
    for part in parts.unwrap_or_default() {
        match part {
            Node::ScalarEncapsedStringPart(_) => {}
            Node::ScalarEncapsedStringBrackets(brackets) => exprs.push(brackets.var.as_ref()?),
            Node::ScalarEncapsedStringVar(_) => return None,
            expr => exprs.push(expr),
        }
    }
    Some(exprs)
}

fn is_variable_variable(expr: Option<&Node<'_>>) -> bool {
    matches!(expr, Some(Node::ExprVariable(variable)) if !matches!(variable.name, Some(Node::Identifier(_))))
}

/// The operand of an operator that runs no user code on it.
fn unwrap<'t, 'a>(node: &'t Node<'a>) -> Option<Option<&'t Node<'a>>> {
    match node {
        Node::ExprBrackets(n) => Some(n.expr.as_ref()),
        Node::ExprBooleanNot(n) => Some(n.expr.as_ref()),
        Node::ExprCastBool(n) => Some(n.expr.as_ref()),
        Node::ExprCastInt(n) => Some(n.expr.as_ref()),
        Node::ExprCastDouble(n) => Some(n.expr.as_ref()),
        Node::ExprCastArray(n) => Some(n.expr.as_ref()),
        Node::ExprCastObject(n) => Some(n.expr.as_ref()),
        // empty() of a fetch asks __isset(), of a call it only reads the value
        Node::ExprEmpty(n) => is_standalone(n.expr.as_ref()).then_some(n.expr.as_ref()),
        Node::ExprInstanceOf(n) => is_class_reference(n.class.as_ref()).then_some(n.expr.as_ref()),
        // `${call()}` only reads the variable the call names
        Node::ExprVariable(n) => (!matches!(n.name, Some(Node::Identifier(_)))).then_some(n.name.as_ref()),
        _ => None,
    }
}

/// Whether an expression has an effect worth its own statement.
fn is_standalone(expr: Option<&Node<'_>>) -> bool {
    matches!(
        expr,
        Some(
            Node::ExprFunctionCall(_)
                | Node::ExprMethodCall(_)
                | Node::ExprNullsafeMethodCall(_)
                | Node::ExprStaticCall(_)
                | Node::ExprNew(_)
                | Node::ExprAssign(_)
                | Node::ExprAssignReference(_)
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
                | Node::ExprAssignShiftLeft(_)
                | Node::ExprAssignShiftRight(_)
                | Node::ExprPreInc(_)
                | Node::ExprPreDec(_)
                | Node::ExprPostInc(_)
                | Node::ExprPostDec(_)
        )
    )
}

fn is_scalar(expr: Option<&Node<'_>>) -> bool {
    matches!(
        expr,
        Some(Node::ScalarString(_) | Node::ScalarLnumber(_) | Node::ScalarDnumber(_) | Node::ScalarMagicConstant(_))
    )
}

/// Whether an `instanceof` right side is a class name or a plain variable,
/// neither of which runs user code.
fn is_class_reference(node: Option<&Node<'_>>) -> bool {
    if let Some(Node::ExprVariable(variable)) = node {
        return matches!(variable.name, Some(Node::Identifier(_)));
    }
    is_name(node)
}

fn is_name(node: Option<&Node<'_>>) -> bool {
    matches!(
        node,
        Some(Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_))
    )
}

type Operands<'t, 'a> = (Option<&'t Node<'a>>, Option<&'t Node<'a>>);

/// Both sides of a binary operator that always evaluates both, unlike the
/// control flow of `&&`, `||` and `??`. Concatenation is handled on its own.
fn evaluated_operands<'t, 'a>(node: &'t Node<'a>) -> Option<Operands<'t, 'a>> {
    macro_rules! operands {
        ($($variant:ident),*) => {
            match node {
                $(Node::$variant(n) => Some((n.left.as_ref(), n.right.as_ref())),)*
                _ => None,
            }
        };
    }
    operands!(
        ExprBinaryBitwiseAnd,
        ExprBinaryBitwiseOr,
        ExprBinaryBitwiseXor,
        ExprBinaryLogicalXor,
        ExprBinaryDiv,
        ExprBinaryEqual,
        ExprBinaryGreater,
        ExprBinaryGreaterOrEqual,
        ExprBinaryIdentical,
        ExprBinaryMinus,
        ExprBinaryMod,
        ExprBinaryMul,
        ExprBinaryNotEqual,
        ExprBinaryNotIdentical,
        ExprBinaryPlus,
        ExprBinaryPow,
        ExprBinaryShiftLeft,
        ExprBinaryShiftRight,
        ExprBinarySmaller,
        ExprBinarySmallerOrEqual,
        ExprBinarySpaceship
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::RemoveDeadStatement;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::{assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        let mut collector = Collector::new();
        with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &RemoveDeadStatement::with_collector(Arc::new(collector)),
            source,
            expected,
        );
    }

    #[test]
    fn drops_literals_constants_and_variable_reads() {
        check(
            "<?php
function run($a)
{
    $b = 1;
    'a';
    1.0;
    null;
    $a;
    SomeClass::class;
    return $b;
}",
            "<?php
function run($a)
{
    $b = 1;
    return $b;
}",
        );
    }

    #[test]
    fn drops_operators_over_dead_operands() {
        check(
            "<?php
function run($a)
{
    $a + 1;
    !$a;
    -$a;
    $a === 2;
    $a instanceof \\Exception;
    isset($a, $b['key']);
    empty($a);
    function () {};
    return $a;
}",
            "<?php
function run($a)
{
    return $a;
}",
        );
    }

    #[test]
    fn keeps_the_call_wrapped_in_an_operator_that_runs_no_user_code() {
        check(
            "<?php
function run()
{
    // keep comment
    foo() instanceof \\Exception;
    !bar();
    (int) baz();
}",
            "<?php
function run()
{
    // keep comment
    foo();
    bar();
    baz();
}",
        );
    }

    #[test]
    fn keeps_the_call_checked_against_a_class_variable_or_naming_a_variable() {
        check(
            "<?php
function run($className)
{
    $a instanceof $className;
    foo() instanceof $className;
    // keep comment
    ${bar()};
}",
            "<?php
function run($className)
{
    foo();
    // keep comment
    bar();
}",
        );
    }

    #[test]
    fn keeps_the_closing_tag_of_a_removed_last_statement() {
        check(
            "<?php
$a = 1;

'a';
1;

?>
",
            "<?php
$a = 1;

?>
",
        );
    }

    #[test]
    fn unwraps_a_cast_assignment() {
        check(
            "<?php
(float)$var = 5;",
            "<?php
$var = 5;",
        );
    }

    #[test]
    fn drops_a_read_of_an_own_initialized_untyped_or_promoted_property() {
        check(
            "<?php
final class SomeClass
{
    public array $groups = [];
    private $untyped;
    private static array $items = [];

    public function __construct(private string $name)
    {
    }

    public function run()
    {
        $this->groups;
        $this->untyped;
        $this->name;
        self::$items;
        static::$items;
        return $this->groups;
    }
}",
            "<?php
final class SomeClass
{
    public array $groups = [];
    private $untyped;
    private static array $items = [];

    public function __construct(private string $name)
    {
    }

    public function run()
    {
        return $this->groups;
    }
}",
        );
    }

    #[test]
    fn keeps_a_property_read_that_may_throw_or_run_code() {
        let source = "<?php
final class Uninitialized
{
    private string $name;
    private static array $items;
    public array $loaded {
        get => ['first'];
    }

    public function run()
    {
        $this->name;
        self::$items;
        $this->loaded;
        $this->undeclared;
        $other->name;
        new class {
            public function run()
            {
                $this->name;
            }
        };
    }
}

final class WithGetMagic
{
    public ?array $groups = null;

    public function __get(string $name)
    {
        return $this->groups = ['Default'];
    }

    public function run()
    {
        $this->groups;
    }
}

final class WithParent extends Base
{
    public array $groups = [];

    public function run()
    {
        $this->groups;
    }
}

final class WithTrait
{
    use SomeTrait;

    public array $groups = [];

    public function run()
    {
        $this->groups;
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_fetch_that_may_reach_magic_drops_an_untyped_array_subscript_as_rector_does() {
        check(
            "<?php
function run($object)
{
    $object->property;
    $object['key'];
    SomeClass::$property;
    clone $object;
    (string) $object;
    $object . 'suffix';
}",
            "<?php
function run($object)
{
    $object->property;
    SomeClass::$property;
    clone $object;
    (string) $object;
    $object . 'suffix';
}",
        );
    }

    #[test]
    fn keeps_a_subscript_of_this_or_a_call_which_may_reach_array_access() {
        let source = "<?php
function run()
{
    $this['key'];
    foo()['key'];
}";
        check(source, source);
    }

    #[test]
    fn keeps_control_flow_operators_and_undefined_constants_unwraps_calls_in_isset() {
        check(
            "<?php
function run($a)
{
    $a && foo();
    $a ?? 1;
    SOME_CONSTANT;
    SomeClass::CONSTANT;
    isset($a[foo()], $a[bar()]);
}",
            "<?php
function run($a)
{
    $a && foo();
    $a ?? 1;
    SOME_CONSTANT;
    SomeClass::CONSTANT;
    foo();
    bar();
}",
        );
    }

    #[test]
    fn keeps_the_calls_in_arithmetic_and_a_class_constant_fetch_each_on_its_own() {
        check(
            "<?php
function run($a)
{
    1 + foo();
    foo() + 1;
    foo2() + foo3();
    bar()::FOO;
    $a + 1 + $a->property;
}",
            "<?php
function run($a)
{
    foo();
    foo();
    foo2();
    foo3();
    bar();
    $a + 1 + $a->property;
}",
        );
    }

    #[test]
    fn keeps_a_dead_statement_carrying_a_comment() {
        let source = "<?php
function run($a)
{
    // explain
    $a;
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_string_conversion_of_what_may_be_an_object() {
        check(
            r#"<?php
final class SomeClass
{
    public function run(\Stringable $oid, int $number, string $name, $value)
    {
        (string) $oid;
        (string) $number;
        $oid . '';
        '' . $oid;
        $name . '';
        "$oid";
        "$name";
        "$value";
    }
}"#,
            r#"<?php
final class SomeClass
{
    public function run(\Stringable $oid, int $number, string $name, $value)
    {
        (string) $oid;
        $oid . '';
        '' . $oid;
        "$oid";
        "$value";
    }
}"#,
        );
    }

    #[test]
    fn keeps_the_call_interpolated_in_a_string() {
        check(
            r#"<?php
final class SomeClass
{
    public function run()
    {
        "{$this->name()}";
    }

    private function name(): string
    {
        return 'name';
    }
}"#,
            r#"<?php
final class SomeClass
{
    public function run()
    {
        $this->name();
    }

    private function name(): string
    {
        return 'name';
    }
}"#,
        );
    }
}
