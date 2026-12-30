//! Drops an expression statement whose value is thrown away and whose
//! evaluation does nothing: a literal, a variable read, a comparison or
//! arithmetic over those, an `isset()`, a bare closure. Calls wrapped in
//! operators that run no user code are kept, each as its own statement. A
//! property fetch, `&&`, `||`, `??` and a statement carrying a comment stay,
//! so does a string conversion of what may be an object, as it runs __toString().
//! A read of an initialized property the class declares goes, unless it may run
//! __get() or a get hook. The `(void)` of a dynamic call goes, unless the callee may be `#[\NoDiscard]`.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use php_parser::ast::{Arena, Identifier, IntoNode, Node, StmtClass, StmtNop, Vec};
use php_parser::token::Token;
use php_parser::visitor::walk_mut::for_each_child_mut;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope;
use rustor_base::rule::internal::flow::{Atom, Type, TypeMap};
use rustor_base::rule::internal::nodeutil::{identifier_name, node_id};
use rustor_base::rule::internal::nodewalk::{
    comment_text, expression_statements, inspect, leading_token, remove_statements, rewrite_statements,
    set_leading_trivia, token_text,
};
use rustor_base::rule::internal::propertyinit::{has_modifier, variable_name};

use crate::remove_unused_variable_assign::has_no_discard_attribute;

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
        let analysis = Analysis::new(
            root,
            context.types(root, self.signatures.as_deref()),
            self.signatures.as_deref(),
        );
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
    /// The property fetches that only read an initialized declared property
    dead_fetches: HashSet<usize>,
    /// The `(void)` casts of a dynamic call that discards nothing marked `#[\NoDiscard]`
    needless_voids: HashSet<usize>,
    types: Rc<TypeMap>,
}

impl Analysis {
    fn new(root: &Node<'_>, types: Rc<TypeMap>, signatures: Option<&Collector>) -> Self {
        let mut objects = HashSet::new();
        let mut needless_voids = HashSet::new();
        let has_no_discard = has_no_discard_attribute(root);
        inspect(root, &mut |node| {
            if let Node::ExprArrayDimFetch(dim_fetch) = node
                && let Some(var) = &dim_fetch.var
                && types.bound(var).is_some_and(Type::is_object)
            {
                objects.insert(node_id(var));
            }
            if !has_no_discard
                && let Node::ExprCastVoid(cast) = node
                && let Some(Node::ExprFunctionCall(call)) = &cast.expr
                && let Some(callee) = &call.function
                && !is_name(Some(callee))
                && !may_be_no_discard(types.bound(callee), signatures)
            {
                needless_voids.insert(node_id(node));
            }
            true
        });
        let mut classes: HashMap<usize, Properties> = HashMap::new();
        let mut dead_fetches = HashSet::new();
        classscope::walk(root, &mut |node, scope| {
            if let Some(class) = scope.class
                && !scope.in_closure
                && matches!(node, Node::ExprPropertyFetch(_) | Node::ExprStaticPropertyFetch(_))
            {
                let properties = classes
                    .entry(std::ptr::from_ref(class) as usize)
                    .or_insert_with(|| Properties::of(class));
                if properties.is_dead_fetch(node) {
                    dead_fetches.insert(node_id(node));
                }
            }
            true
        });
        Analysis {
            objects,
            dead_fetches,
            needless_voids,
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
        comment_text(statement).is_empty() && self.is_dead(expr)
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
            Node::ExprCastVoid(cast) if self.needless_voids.contains(&node_id(node)) => {
                return self.collect_living(cast.expr.as_ref());
            }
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
            Node::ExprPropertyFetch(_) | Node::ExprStaticPropertyFetch(_) => {
                return self.dead_fetches.contains(&node_id(node));
            }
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

    /// Whether an expression may hold an object, unless its type, the `@var` of a property included, proves otherwise.
    fn may_hold_object(&self, expr: Option<&Node<'_>>) -> bool {
        let Some(node) = expr else {
            return false;
        };
        match self.types.documented(node) {
            Some(known) => known
                .atoms()
                .iter()
                .any(|atom| atom.is_object() || matches!(atom, Atom::Iterable(_) | Atom::Callable)),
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

/// A property a class declares.
struct Property {
    is_static: bool,
    /// Whether it holds a value before any write: untyped, promoted or with a default
    initialized: bool,
    get_hook: bool,
}

/// The properties a class declares, and whether reading `$this->name` may run __get().
struct Properties {
    declared: HashMap<String, Property>,
    may_get_magic: bool,
}

impl Properties {
    fn of(class: &StmtClass<'_>) -> Self {
        let mut declared = HashMap::new();
        // a parent class or a trait may declare __get()
        let mut may_get_magic = class.extends.is_some();
        for statement in class.stmts.iter().flatten() {
            match statement {
                Node::StmtTraitUse(_) => may_get_magic = true,
                Node::StmtPropertyList(list) => {
                    let is_static = has_modifier(list.modifiers.as_deref(), "static");
                    let get_hook = has_get_hook(list.hooks.as_deref());
                    for property in list.props.iter().flatten() {
                        if let Node::StmtProperty(property) = property
                            && let Some(name) = variable_name(property.var.as_ref())
                        {
                            let initialized = list.r#type.is_none() || property.expr.is_some();
                            declared.insert(
                                name.to_string(),
                                Property {
                                    is_static,
                                    initialized,
                                    get_hook,
                                },
                            );
                        }
                    }
                }
                Node::StmtClassMethod(method) => {
                    let name = identifier_name(method.name.as_ref()).unwrap_or_default();
                    if name.eq_ignore_ascii_case("__get") {
                        may_get_magic = true;
                    }
                    if !name.eq_ignore_ascii_case("__construct") {
                        continue;
                    }
                    for parameter in method.params.iter().flatten() {
                        if let Node::Parameter(parameter) = parameter
                            && parameter
                                .modifiers
                                .as_ref()
                                .is_some_and(|modifiers| !modifiers.is_empty())
                            && let Some(name) = variable_name(parameter.var.as_ref())
                        {
                            declared.insert(
                                name.to_string(),
                                Property {
                                    is_static: false,
                                    initialized: true,
                                    get_hook: has_get_hook(parameter.hooks.as_deref()),
                                },
                            );
                        }
                    }
                }
                _ => {}
            }
        }
        Properties {
            declared,
            may_get_magic,
        }
    }

    /// Whether a `$this->name` or `self::$name` fetch only reads an initialized
    /// declared property, running neither __get() nor a get hook.
    fn is_dead_fetch(&self, node: &Node<'_>) -> bool {
        match node {
            Node::ExprPropertyFetch(fetch) => {
                if self.may_get_magic || variable_name(fetch.var.as_ref()) != Some("this") {
                    return false;
                }
                identifier_name(fetch.prop.as_ref())
                    .and_then(|name| self.declared.get(name))
                    .is_some_and(|property| !property.is_static && property.initialized && !property.get_hook)
            }
            Node::ExprStaticPropertyFetch(fetch) => {
                let class = fetch.class.as_ref().map(token_text).unwrap_or_default();
                if !class.eq_ignore_ascii_case("self") && !class.eq_ignore_ascii_case("static") {
                    return false;
                }
                variable_name(fetch.prop.as_ref())
                    .and_then(|name| self.declared.get(name))
                    .is_some_and(|property| property.is_static && property.initialized)
            }
            _ => false,
        }
    }
}

fn has_get_hook(hooks: Option<&[Node<'_>]>) -> bool {
    hooks.unwrap_or_default().iter().any(|hook| {
        matches!(hook, Node::PropertyHook(hook)
            if identifier_name(hook.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("get")))
    })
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

/// Whether calling a value of the type may reach an `__invoke()` marked `#[\NoDiscard]` in another file.
fn may_be_no_discard(callee: Option<&Type>, signatures: Option<&Collector>) -> bool {
    callee.is_some_and(|callee| {
        callee.atoms().iter().any(|atom| match atom {
            Atom::Class(name) if name.eq_ignore_ascii_case("Closure") => false,
            Atom::Class(name) => signatures
                .and_then(|signatures| signatures.method(name, "__invoke"))
                .is_none_or(|method| method.has_attributes),
            Atom::Object | Atom::Static | Atom::Intersection(_) => true,
            _ => false,
        })
    })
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
    fn unwraps_the_void_cast_of_a_dynamic_call() {
        check(
            "<?php\nfinal class A\n{\n    public function __invoke(): int\n    {\n        return 1;\n    }\n\n    public function run(self $service, \\Closure $closure, $unknown): void\n    {\n        // kept comment\n        (void) $service();\n        (void) $closure();\n        (void) $unknown();\n    }\n}",
            "<?php\nfinal class A\n{\n    public function __invoke(): int\n    {\n        return 1;\n    }\n\n    public function run(self $service, \\Closure $closure, $unknown): void\n    {\n        // kept comment\n        $service();\n        $closure();\n        $unknown();\n    }\n}",
        );
    }

    #[test]
    fn keeps_the_void_cast_of_what_may_be_no_discard() {
        for source in [
            "<?php\n$closure = #[\\NoDiscard] fn (): int => 1;\n(void) $closure();",
            "<?php\nfunction run(\\App\\Unknown $service): void\n{\n    (void) $service();\n}",
            "<?php\nfunction run(object $service): void\n{\n    (void) $service();\n}",
        ] {
            check(source, source);
        }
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

    #[test]
    fn drops_a_read_of_an_initialized_declared_property() {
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
    fn keeps_a_property_read_that_may_run_get_magic_a_get_hook_or_throw() {
        let source = "<?php
final class SomeClass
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
    }
}

final class WithMagic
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

final class WithParent extends ParentClass
{
    public array $groups = [];

    public function run()
    {
        $this->groups;
    }
}";
        check(source, source);
    }

    #[test]
    fn drops_an_interpolated_property_documented_as_a_string() {
        check(
            "<?php
class Foo
{
    /** @var string */
    private $name = '';
    /** @var \\stdClass */
    private $object;

    public function run()
    {
        \"{$this->name}\";
        \"{$this->object}\";
    }
}",
            "<?php
class Foo
{
    /** @var string */
    private $name = '';
    /** @var \\stdClass */
    private $object;

    public function run()
    {
        \"{$this->object}\";
    }
}",
        );
    }
}
