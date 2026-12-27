//! Drops a non-empty check that only guards a foreach over the same array:
//! `if ($items) { foreach ($items ...) }` - or `$items !== []`,
//! `!empty($items)`, `count($items) > 0` and friends - becomes the bare
//! foreach, and an `if (empty($items)) { return; }` right before a function's
//! closing foreach goes. The iterated expression must provably be an array,
//! by the checks below or by the native type the flow pass proves in the
//! condition, as Rector reads it in the scope of the if.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass, StmtIf, StmtStmtList};
use php_parser::token::{Token, TokenId};

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::flow::{Kind, TypeMap};
use rustor_base::rule::internal::nodeutil::node_id;
use rustor_base::rule::internal::scope::Scope;
use rustor_base::rule::internal::types::Types;
use rustor_base::rule::internal::{
    arrayvariable, funccall, nativeclass, nativefunction, nodeutil, nodewalk, sideeffect, tokens, variablescope,
};

/// Removes a non-empty array check before a foreach over it.
pub struct RemoveUnusedNonEmptyArrayBeforeForeach {
    collector: Arc<Collector>,
}

impl RemoveUnusedNonEmptyArrayBeforeForeach {
    /// The collector tells which project methods take an argument by
    /// reference, which may turn an array passed to them into something else.
    pub fn with_collector(collector: Arc<Collector>) -> Self {
        RemoveUnusedNonEmptyArrayBeforeForeach { collector }
    }
}

impl Rule for RemoveUnusedNonEmptyArrayBeforeForeach {
    fn name(&self) -> &'static str {
        "remove-unused-non-empty-array-before-foreach"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["foreach"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut unwraps = HashSet::new();
        let mut early_returns = HashSet::new();
        let shared: &Node<'a> = root;
        let resolver = context.file_object_types(shared);
        let types = context.types(shared, Some(&self.collector));
        nodewalk::inspect(shared, &mut |node| {
            match node {
                Node::StmtClass(class) => {
                    for member in class.stmts.iter().flatten() {
                        if let Node::StmtClassMethod(method) = member
                            && let Some(Node::StmtStmtList(body)) = method.stmt.as_ref()
                        {
                            let function = Function {
                                node: member,
                                params: method.params.as_deref().unwrap_or_default(),
                                statements: body.stmts.as_deref().unwrap_or_default(),
                                class: Some(class),
                                is_static: nodeutil::has_modifier(method, "static"),
                                collector: &self.collector,
                                resolver: &resolver,
                                types: &types,
                            };
                            function.analyze(&mut unwraps, &mut early_returns);
                        }
                    }
                }
                Node::StmtFunction(function) => Function {
                    node,
                    params: function.params.as_deref().unwrap_or_default(),
                    statements: function.stmts.as_deref().unwrap_or_default(),
                    class: None,
                    is_static: false,
                    collector: &self.collector,
                    resolver: &resolver,
                    types: &types,
                }
                .analyze(&mut unwraps, &mut early_returns),
                Node::ExprClosure(closure) => Function {
                    node,
                    params: closure.params.as_deref().unwrap_or_default(),
                    statements: closure.stmts.as_deref().unwrap_or_default(),
                    class: None,
                    is_static: false,
                    collector: &self.collector,
                    resolver: &resolver,
                    types: &types,
                }
                .analyze(&mut unwraps, &mut early_returns),
                _ => {}
            }
            true
        });
        if unwraps.is_empty() && early_returns.is_empty() {
            return false;
        }

        let arena = context.arena;
        nodewalk::rewrite_statements(root, &mut |statements| {
            if statements
                .iter()
                .any(|statement| early_returns.contains(&node_id(statement)))
            {
                nodewalk::remove_statements(arena, statements, &mut |statement| {
                    early_returns.contains(&node_id(statement))
                });
            }
            for statement in statements.iter_mut() {
                if !unwraps.contains(&node_id(statement)) {
                    continue;
                }
                if !matches!(statement, Node::StmtIf(_)) {
                    continue;
                }
                let if_indent = nodewalk::indentation(statement);
                let Node::StmtIf(if_node) = statement else {
                    continue;
                };
                let if_trivia = if_node.if_tkn.and_then(|token| token.free_floating);
                let Some(Node::StmtStmtList(body)) = if_node.stmt.as_mut() else {
                    continue;
                };
                let Some(mut foreach) = body.stmts.as_mut().and_then(|stmts| stmts.pop()) else {
                    continue;
                };
                let foreach_indent = nodewalk::indentation(&foreach);
                nodewalk::reindent(arena, &mut foreach, &foreach_indent, &if_indent);
                if let Node::StmtForeach(typed) = &mut foreach
                    && let Some(leading) = typed.foreach_tkn
                {
                    let mut trivia: Vec<Token<'_>> = if_trivia.unwrap_or_default().to_vec();
                    if has_comment(Some(leading)) {
                        let comments = leading.free_floating.unwrap_or_default();
                        let comments = match comments.first() {
                            Some(first) if first.id == TokenId::T_WHITESPACE => &comments[1..],
                            _ => comments,
                        };
                        trivia.extend_from_slice(comments);
                    }
                    let trivia = (!trivia.is_empty()).then(|| &*arena.alloc_slice_copy(&trivia));
                    typed.foreach_tkn = Some(tokens::with_trivia(arena, leading, trivia));
                }
                *statement = foreach;
            }
        });
        true
    }
}

/// One function-like scope: its params, its statements and, for a method, the
/// class declaring it.
struct Function<'t, 'a> {
    node: &'t Node<'a>,
    params: &'t [Node<'a>],
    statements: &'t [Node<'a>],
    class: Option<&'t StmtClass<'a>>,
    is_static: bool,
    collector: &'t Collector,
    resolver: &'t Types<'t>,
    types: &'t TypeMap,
}

impl<'t, 'a> Function<'t, 'a> {
    /// Records the guarding ifs of the scope to replace by their foreach, and
    /// a dead early return to drop.
    fn analyze(&self, unwraps: &mut HashSet<usize>, early_returns: &mut HashSet<usize>) {
        if variablescope::has_hidden_access(self.node) || has_goto(self.node) {
            return;
        }
        let before = statements_before(self.node);
        for statement in self.statements {
            inspect_own(statement, &mut |node| {
                let Node::StmtIf(if_node) = node else {
                    return;
                };
                if self.is_guard(if_node, before.get(&node_id(node)).copied().unwrap_or_default()) {
                    unwraps.insert(node_id(node));
                }
            });
        }
        if let Some(if_address) = self.early_return() {
            early_returns.insert(if_address);
        }
    }

    /// Whether a bare if only wraps a foreach and checks nothing but that the
    /// iterated array is not empty.
    fn is_guard(&self, if_node: &StmtIf<'a>, before: &[Node<'_>]) -> bool {
        let Some(body) = plain_body(if_node) else {
            return false;
        };
        let [Node::StmtForeach(foreach)] = body.stmts.as_deref().unwrap_or_default() else {
            return false;
        };
        let (Some(condition), Some(array)) = (if_node.cond.as_ref(), foreach.expr.as_ref()) else {
            return false;
        };
        if !checks_not_empty(condition, array) {
            return false;
        }
        if !self.is_array(array)
            && !self.flow_proves_array(condition, array)
            && !before
                .last()
                .is_some_and(|previous| assigns_array_literal(previous, array))
            && !self.last_assigned_array(array, before)
            && !self.is_untouched_array_parameter(array, if_node)
        {
            return false;
        }
        // comments elsewhere than ahead of the if or inside the foreach would be lost
        nodewalk::comment_text(condition).is_empty()
            && !has_comment(if_node.open_parenthesis_tkn)
            && !has_comment(if_node.close_parenthesis_tkn)
            && !has_comment(body.open_curly_bracket_tkn)
            && !has_comment(body.close_curly_bracket_tkn)
    }

    /// The address of an `if (empty($items)) { return; }` right before the
    /// foreach over $items that closes the function.
    fn early_return(&self) -> Option<usize> {
        let [.., if_statement, Node::StmtForeach(foreach)] = self.statements else {
            return None;
        };
        let Node::StmtIf(if_node) = if_statement else {
            return None;
        };
        let body = plain_body(if_node)?;
        if !nodewalk::comment_text(if_statement).is_empty() {
            return None;
        }
        let Some(Node::ExprEmpty(empty)) = if_node.cond.as_ref() else {
            return None;
        };
        let array = foreach.expr.as_ref()?;
        if !same(empty.expr.as_ref(), Some(array)) || !self.is_array(array) {
            return None;
        }
        match body.stmts.as_deref().unwrap_or_default() {
            [] => {}
            [Node::StmtReturn(return_node)] if return_node.expr.is_none() => {}
            _ => return None,
        }
        Some(node_id(if_statement))
    }

    /// Whether the flow pass proves the native type of the array read in the condition an array, as PHPStan reads it
    /// in the scope of the if.
    fn flow_proves_array(&self, condition: &Node<'_>, array: &Node<'_>) -> bool {
        if let Node::ExprVariable(variable) = array
            && nodeutil::identifier_name(variable.name.as_ref())
                .is_none_or(|name| name == "$this" || name == "$GLOBALS" || name.starts_with("$_"))
        {
            return false;
        }
        let mut proven = false;
        nodewalk::inspect(condition, &mut |node| {
            if !proven && same(Some(node), Some(array)) {
                proven = self.types.get(node).is_some_and(|known| known.kind() == Kind::Array);
                return false;
            }
            !proven
        });
        proven
    }

    /// Whether an expression provably holds an array in the scope.
    fn is_array(&self, expr: &Node<'_>) -> bool {
        match expr {
            Node::ExprVariable(variable) => {
                let Some(name) = nodeutil::identifier_name(variable.name.as_ref()) else {
                    return false;
                };
                if name == "$this" || name == "$GLOBALS" || name.starts_with("$_") {
                    return false;
                }
                let (_, other_write) = arrayvariable::writes_reading_by_value(self.node, name, &|method, position| {
                    method_takes_by_reference(self.collector, method, position)
                });
                if other_write {
                    return false;
                }
                if let Some(parameter) = self.parameter(name) {
                    return is_array_parameter(parameter);
                }
                self.first_assigned_array(name)
            }
            Node::ExprPropertyFetch(fetch) => {
                let Some(Node::ExprVariable(this_variable)) = fetch.var.as_ref() else {
                    return false;
                };
                let Some(class) = self.class else {
                    return false;
                };
                if self.is_static || nodeutil::identifier_name(this_variable.name.as_ref()) != Some("$this") {
                    return false;
                }
                nodeutil::identifier_name(fetch.prop.as_ref())
                    .is_some_and(|property| has_array_property(class, &format!("${property}")))
            }
            _ => false,
        }
    }

    /// Whether the if is a top-level statement and checks an array parameter no statement before it mentions, so
    /// only the foreach itself may write it.
    fn is_untouched_array_parameter(&self, expr: &Node<'_>, if_node: &StmtIf<'a>) -> bool {
        let Node::ExprVariable(variable) = expr else {
            return false;
        };
        let Some(name) = nodeutil::identifier_name(variable.name.as_ref()) else {
            return false;
        };
        let Some(index) = self
            .statements
            .iter()
            .position(|statement| matches!(statement, Node::StmtIf(own) if std::ptr::eq(&**own, if_node)))
        else {
            return false;
        };
        self.parameter(name).is_some_and(is_array_parameter)
            && !self.is_referenced(name)
            && !self.statements[..index]
                .iter()
                .any(|statement| mentions(statement, name))
    }

    /// Whether the last statement before the if in its list that mentions a
    /// local variable assigns it an array, by a literal or a native function
    /// declaring an array return, with no reference to it anywhere in scope.
    fn last_assigned_array(&self, expr: &Node<'_>, before: &[Node<'_>]) -> bool {
        let Node::ExprVariable(variable) = expr else {
            return false;
        };
        let Some(name) = nodeutil::identifier_name(variable.name.as_ref()) else {
            return false;
        };
        if name == "$this" || name == "$GLOBALS" || name.starts_with("$_") || self.is_referenced(name) {
            return false;
        }
        let Some(last) = before.iter().rev().find(|statement| mentions(statement, name)) else {
            return false;
        };
        let Node::StmtExpression(expression) = last else {
            return false;
        };
        let Some(Node::ExprAssign(assign)) = expression.expr.as_ref() else {
            return false;
        };
        same(assign.var.as_ref(), Some(expr))
            && assign.expr.as_ref().is_some_and(|value| {
                matches!(value, Node::ExprArray(_))
                    || nativefunction::return_type(value) == Some("array")
                    || self.returns_array(value)
            })
    }

    /// Whether the value is a call to a method declaring an `array` return, on an object whose class the
    /// parameters, property types and method return types fix.
    fn returns_array(&self, value: &Node<'_>) -> bool {
        let Node::ExprMethodCall(call) = value else {
            return false;
        };
        let (Some(var), Some(method_name)) = (call.var.as_ref(), nodeutil::identifier_name(call.method.as_ref()))
        else {
            return false;
        };
        self.object_class(var)
            .and_then(|class_name| self.collector.reachable_method(&class_name, method_name))
            .is_some_and(|method| {
                method.return_type.comparable && method.return_type.text.eq_ignore_ascii_case("array")
            })
    }

    /// The one class an object expression holds: a parameter's, or a property's or method's declared type on it.
    fn object_class(&self, expr: &Node<'_>) -> Option<String> {
        match expr {
            Node::ExprVariable(_) => {
                let scope = Scope {
                    function: Some(self.node),
                    ..Scope::default()
                };
                let [class_name] = self.resolver.object_types(expr, &scope)?.try_into().ok()?;
                Some(class_name)
            }
            Node::ExprPropertyFetch(fetch) => {
                let class_name = self.object_class(fetch.var.as_ref()?)?;
                let property = nodeutil::identifier_name(fetch.prop.as_ref())?;
                single_class(self.collector.read_property_type(&class_name, property)?)
            }
            Node::ExprMethodCall(call) => {
                let class_name = self.object_class(call.var.as_ref()?)?;
                let method_name = nodeutil::identifier_name(call.method.as_ref())?;
                single_class(&self.collector.reachable_method(&class_name, method_name)?.return_type)
            }
            _ => None,
        }
    }

    /// Whether the variable is bound by reference somewhere in the scope, so a
    /// call may write it behind its back.
    fn is_referenced(&self, name: &str) -> bool {
        let named = |node: Option<&Node<'_>>| matches!(node, Some(Node::ExprVariable(variable)) if nodeutil::identifier_name(variable.name.as_ref()) == Some(name));
        let mut found = false;
        nodewalk::inspect(self.node, &mut |node| {
            found |= match node {
                Node::ExprAssignReference(assign) => named(assign.var.as_ref()) || named(assign.expr.as_ref()),
                Node::ExprArrayItem(item) => item.ampersand_tkn.is_some() && named(item.val.as_ref()),
                Node::ExprClosureUse(closure_use) => {
                    closure_use.ampersand_tkn.is_some() && named(closure_use.var.as_ref())
                }
                Node::StmtGlobal(global) => global.vars.iter().flatten().any(|var| named(Some(var))),
                Node::StmtStaticVar(static_var) => named(static_var.var.as_ref()),
                Node::Parameter(parameter) => parameter.ampersand_tkn.is_some() && named(parameter.var.as_ref()),
                _ => false,
            };
            !found
        });
        found
    }

    fn parameter(&self, name: &str) -> Option<&'t php_parser::ast::Parameter<'a>> {
        self.params.iter().find_map(|param| match param {
            Node::Parameter(parameter) => match parameter.var.as_ref() {
                Some(Node::ExprVariable(variable))
                    if nodeutil::identifier_name(variable.name.as_ref()) == Some(name) =>
                {
                    Some(&**parameter)
                }
                _ => None,
            },
            _ => None,
        })
    }

    /// Whether the first mention of a local variable is an array literal
    /// assigned at the top level of the function.
    fn first_assigned_array(&self, name: &str) -> bool {
        let mut top_level = HashSet::new();
        for statement in self.statements {
            if let Node::StmtExpression(expression) = statement
                && let Some(Node::ExprAssign(assign)) = expression.expr.as_ref()
                && matches!(assign.expr, Some(Node::ExprArray(_)))
                && let Some(var) = assign.var.as_ref()
            {
                top_level.insert(node_id(var));
            }
        }
        let mut first = None;
        nodewalk::inspect(self.node, &mut |node| {
            if first.is_some() {
                return false;
            }
            match node {
                Node::ExprVariable(variable) if nodeutil::identifier_name(variable.name.as_ref()) == Some(name) => {
                    first = Some(node_id(node));
                }
                Node::ScalarEncapsedStringVar(variable)
                    if nodeutil::identifier_name(variable.name.as_ref())
                        .is_some_and(|own| name.strip_prefix('$') == Some(own)) =>
                {
                    first = Some(node_id(node));
                }
                _ => {}
            }
            first.is_none()
        });
        first.is_some_and(|first| top_level.contains(&first))
    }
}

/// The class a declared type names alone, not nullable.
fn single_class(declared: &rustor_base::classsignature::Type) -> Option<String> {
    let text = declared.text.strip_prefix('\\').unwrap_or(&declared.text);
    if !declared.comparable || text.is_empty() || text.contains(['?', '|', '&', '(']) {
        return None;
    }
    let lowered = text.to_lowercase();
    let keyword = matches!(
        lowered.as_str(),
        "self"
            | "static"
            | "parent"
            | "mixed"
            | "object"
            | "iterable"
            | "callable"
            | "array"
            | "string"
            | "int"
            | "float"
            | "bool"
            | "null"
            | "void"
            | "never"
            | "false"
            | "true"
    );
    (!keyword).then(|| text.to_string())
}

/// Whether a project or native method of the name may take the argument at
/// position, or a named one when none, by reference.
fn method_takes_by_reference(collector: &Collector, method: &str, position: Option<usize>) -> bool {
    collector.any_method_takes_by_reference(method, position)
        || nativeclass::any_method_takes_by_reference(method, position)
}

/// Whether the statement names the variable, nested functions included, which
/// may take it by reference.
fn mentions(statement: &Node<'_>, name: &str) -> bool {
    let mut found = false;
    nodewalk::inspect(statement, &mut |node| {
        found |= match node {
            Node::ExprVariable(variable) => nodeutil::identifier_name(variable.name.as_ref()) == Some(name),
            Node::ScalarEncapsedStringVar(variable) => {
                nodeutil::identifier_name(variable.name.as_ref()).is_some_and(|own| name.strip_prefix('$') == Some(own))
            }
            _ => false,
        };
        !found
    });
    found
}

/// Maps every statement under the node to the statements before it in the
/// same list.
fn statements_before<'t, 'a>(node: &'t Node<'a>) -> HashMap<usize, &'t [Node<'a>]> {
    let mut previous = HashMap::new();
    nodewalk::inspect(node, &mut |node| {
        let statements = match node {
            Node::Root(n) => n.stmts.as_deref(),
            Node::StmtCase(n) => n.stmts.as_deref(),
            Node::StmtCatch(n) => n.stmts.as_deref(),
            Node::StmtClass(n) => n.stmts.as_deref(),
            Node::StmtDefault(n) => n.stmts.as_deref(),
            Node::StmtFinally(n) => n.stmts.as_deref(),
            Node::StmtFunction(n) => n.stmts.as_deref(),
            Node::StmtEnum(n) => n.stmts.as_deref(),
            Node::StmtInterface(n) => n.stmts.as_deref(),
            Node::StmtNamespace(n) => n.stmts.as_deref(),
            Node::StmtStmtList(n) => n.stmts.as_deref(),
            Node::StmtTrait(n) => n.stmts.as_deref(),
            Node::StmtTry(n) => n.stmts.as_deref(),
            Node::ExprClosure(n) => n.stmts.as_deref(),
            _ => None,
        };
        let statements = statements.unwrap_or_default();
        for (index, statement) in statements.iter().enumerate() {
            previous.insert(node_id(statement), &statements[..index]);
        }
        true
    });
    previous
}

/// Whether the statement is `$expr = [...];`, which leaves a side-effect-free
/// $expr holding an array for the statement after it.
fn assigns_array_literal(statement: &Node<'_>, expr: &Node<'_>) -> bool {
    let Node::StmtExpression(expression) = statement else {
        return false;
    };
    let Some(Node::ExprAssign(assign)) = expression.expr.as_ref() else {
        return false;
    };
    is_plain_fetch(expr) && same(assign.var.as_ref(), Some(expr)) && matches!(assign.expr, Some(Node::ExprArray(_)))
}

/// A variable, `self::$static` or a property, and an offset of one with
/// side-effect-free keys.
fn is_plain_fetch(expr: &Node<'_>) -> bool {
    match expr {
        Node::ExprArrayDimFetch(fetch) => {
            fetch.dim.as_ref().is_some_and(sideeffect::free) && fetch.var.as_ref().is_some_and(is_plain_fetch)
        }
        Node::ExprStaticPropertyFetch(_) => sideeffect::pure(Some(expr)),
        _ => sideeffect::free(expr),
    }
}

fn is_array_parameter(parameter: &php_parser::ast::Parameter<'_>) -> bool {
    if parameter.ampersand_tkn.is_some() || parameter.variadic_tkn.is_some() {
        return false;
    }
    // a null default makes the type implicitly nullable
    if parameter
        .default_value
        .as_ref()
        .is_some_and(|default| funccall::is_constant(default, "null"))
    {
        return false;
    }
    is_array_type(parameter.r#type.as_ref())
}

/// Whether a class declares a hook-less property typed `array` under the
/// name, and no __get that could answer for it once unset.
fn has_array_property(class: &StmtClass<'_>, name: &str) -> bool {
    let mut found = false;
    for member in class.stmts.iter().flatten() {
        match member {
            Node::StmtClassMethod(method) => {
                if nodeutil::identifier_name(method.name.as_ref())
                    .is_some_and(|method| method.eq_ignore_ascii_case("__get"))
                {
                    return false;
                }
            }
            Node::StmtPropertyList(list) => {
                if list.hooks.is_some() || !is_array_type(list.r#type.as_ref()) {
                    continue;
                }
                for property in list.props.iter().flatten() {
                    if let Node::StmtProperty(property) = property
                        && let Some(Node::ExprVariable(variable)) = property.var.as_ref()
                        && nodeutil::identifier_name(variable.name.as_ref()) == Some(name)
                    {
                        found = true;
                    }
                }
            }
            _ => {}
        }
    }
    found
}

fn is_array_type(type_node: Option<&Node<'_>>) -> bool {
    match type_node {
        Some(Node::Identifier(identifier)) => nodeutil::text(identifier.value).eq_ignore_ascii_case("array"),
        Some(Node::Name(name)) => matches!(name.parts.as_deref(), Some([Node::NamePart(part)])
            if nodeutil::text(part.value).eq_ignore_ascii_case("array")),
        _ => false,
    }
}

/// Whether a condition is true exactly when the array is not empty.
fn checks_not_empty(condition: &Node<'_>, array: &Node<'_>) -> bool {
    match condition {
        Node::ExprVariable(_) | Node::ExprPropertyFetch(_) => same(Some(condition), Some(array)),
        Node::ExprBinaryNotIdentical(binary) => {
            is_empty_array_against(binary.left.as_ref(), binary.right.as_ref(), array)
        }
        Node::ExprBinaryNotEqual(binary) => is_empty_array_against(binary.left.as_ref(), binary.right.as_ref(), array),
        Node::ExprBooleanNot(boolean_not) => {
            matches!(boolean_not.expr.as_ref(), Some(Node::ExprEmpty(empty)) if same(empty.expr.as_ref(), Some(array)))
        }
        Node::ExprBinaryBooleanAnd(binary) => {
            same(binary.left.as_ref(), Some(array))
                && binary
                    .right
                    .as_ref()
                    .is_some_and(|right| counts_more_than_zero(right, array))
        }
        _ => counts_more_than_zero(condition, array),
    }
}

fn is_empty_array_against(left: Option<&Node<'_>>, right: Option<&Node<'_>>, array: &Node<'_>) -> bool {
    (is_empty_array(left) && same(right, Some(array))) || (is_empty_array(right) && same(left, Some(array)))
}

fn is_empty_array(expr: Option<&Node<'_>>) -> bool {
    matches!(expr, Some(Node::ExprArray(literal)) if literal.items.as_ref().is_none_or(|items| items.is_empty()))
}

/// Matches `count($a) > 0`, `count($a) >= 1`, `0 < count($a)` and
/// `1 <= count($a)`.
fn counts_more_than_zero(condition: &Node<'_>, array: &Node<'_>) -> bool {
    match condition {
        Node::ExprBinaryGreater(binary) => {
            is_number(binary.right.as_ref(), "0") && is_count_of(binary.left.as_ref(), array)
        }
        Node::ExprBinaryGreaterOrEqual(binary) => {
            is_number(binary.right.as_ref(), "1") && is_count_of(binary.left.as_ref(), array)
        }
        Node::ExprBinarySmaller(binary) => {
            is_number(binary.left.as_ref(), "0") && is_count_of(binary.right.as_ref(), array)
        }
        Node::ExprBinarySmallerOrEqual(binary) => {
            is_number(binary.left.as_ref(), "1") && is_count_of(binary.right.as_ref(), array)
        }
        _ => false,
    }
}

fn is_number(expr: Option<&Node<'_>>, value: &str) -> bool {
    matches!(expr, Some(Node::ScalarLnumber(number)) if nodeutil::text(number.value) == value)
}

fn is_count_of(expr: Option<&Node<'_>>, array: &Node<'_>) -> bool {
    let Some(Node::ExprFunctionCall(call)) = expr else {
        return false;
    };
    let [Node::Argument(argument)] = call.args.as_deref().unwrap_or_default() else {
        return false;
    };
    funccall::single_name_part(call.function.as_ref())
        .is_some_and(|part| nodeutil::text(part.value).eq_ignore_ascii_case("count"))
        && argument.name.is_none()
        && argument.variadic_tkn.is_none()
        && same(argument.expr.as_ref(), Some(array))
}

fn same(left: Option<&Node<'_>>, right: Option<&Node<'_>>) -> bool {
    left.map(nodewalk::token_text).unwrap_or_default() == right.map(nodewalk::token_text).unwrap_or_default()
}

fn plain_body<'t, 'a>(if_node: &'t StmtIf<'a>) -> Option<&'t StmtStmtList<'a>> {
    if if_node.colon_tkn.is_some()
        || if_node.else_if.as_ref().is_some_and(|else_if| !else_if.is_empty())
        || if_node.r#else.is_some()
    {
        return None;
    }
    match if_node.stmt.as_ref() {
        Some(Node::StmtStmtList(body)) => Some(body),
        _ => None,
    }
}

/// Visits the ifs of a statement that belong to its own scope, not to a
/// nested function or class.
fn inspect_own<'t, 'a>(statement: &'t Node<'a>, visit: &mut dyn FnMut(&'t Node<'a>)) {
    nodewalk::inspect(statement, &mut |node| match node {
        Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => false,
        Node::StmtIf(_) => {
            visit(node);
            true
        }
        _ => true,
    });
}

fn has_goto(node: &Node<'_>) -> bool {
    let mut found = false;
    nodewalk::inspect(node, &mut |child| {
        if matches!(child, Node::StmtGoto(_)) {
            found = true;
        }
        !found
    });
    found
}

fn has_comment(carrier: Option<&Token<'_>>) -> bool {
    !nodewalk::token_comments(carrier).is_empty()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::RemoveUnusedNonEmptyArrayBeforeForeach;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::{assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        let mut collector = Collector::new();
        with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &RemoveUnusedNonEmptyArrayBeforeForeach::with_collector(Arc::new(collector)),
            source,
            expected,
        );
    }

    /// Checks with a collector of the declarations too, as a project run does.
    fn check_with_collector(declarations: &str, source: &str, expected: &str) {
        let mut collector = Collector::new();
        with_root(declarations, |_, root| collector.collect(root));
        with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &RemoveUnusedNonEmptyArrayBeforeForeach::with_collector(Arc::new(collector)),
            source,
            expected,
        );
    }

    const REQUEST: &str = "<?php namespace Http; class ParameterBag { public function all(?string $key = null): array {} public function get(string $key) {} } final class InputBag extends ParameterBag {} class Request { public InputBag $request { set { $this->request = $value; } } public ?InputBag $files; }";

    #[test]
    fn unwraps_an_array_parameter_only_its_own_foreach_writes() {
        check(
            r#"<?php
function replace(array $items)
{
    if (! empty($items)) {
        foreach ($items as $search => $items) {
            run($search, $items);
        }
    }
}"#,
            r#"<?php
function replace(array $items)
{
    foreach ($items as $search => $items) {
        run($search, $items);
    }
}"#,
        );
    }

    #[test]
    fn keeps_an_array_parameter_written_before_the_check() {
        let source = r#"<?php
function replace(array $items)
{
    $items = load();
    if (! empty($items)) {
        foreach ($items as $search => $items) {
            run($search, $items);
        }
    }
}"#;
        check(source, source);
    }

    #[test]
    fn unwraps_a_local_last_assigned_a_method_returning_an_array() {
        check_with_collector(
            REQUEST,
            "<?php
use Http\\Request;
class RoleController
{
    public function put(Request $request)
    {
        $permissions = $request->request->all('permissions');

        if (!empty($permissions)) {
            foreach ($permissions as $permissionData) {
                $this->addPermission($permissionData);
            }
        }
    }
}",
            "<?php
use Http\\Request;
class RoleController
{
    public function put(Request $request)
    {
        $permissions = $request->request->all('permissions');

        foreach ($permissions as $permissionData) {
            $this->addPermission($permissionData);
        }
    }
}",
        );
    }

    #[test]
    fn keeps_a_local_last_assigned_a_method_of_unsure_return_or_receiver() {
        let source = "<?php
use Http\\Request;
class RoleController
{
    public function put(Request $request, $other)
    {
        $values = $request->request->get('permissions');
        if (!empty($values)) {
            foreach ($values as $value) {
                echo $value;
            }
        }
        $items = $other->request->all();
        if (!empty($items)) {
            foreach ($items as $item) {
                echo $item;
            }
        }
    }
}";
        check_with_collector(REQUEST, source, source);
    }

    #[test]
    fn unwraps_a_foreach_over_an_array_typed_param() {
        check(
            r#"<?php
function run(array $items)
{
    if ($items !== []) {
        foreach ($items as $item) {
            echo $item;
        }
    }
    if (!empty($items)) {
        foreach ($items as $item) {
            echo $item;
        }
    }
    if (count($items) > 0) {
        foreach ($items as $item) {
            echo $item;
        }
    }
    if ($items && count($items) > 0) {
        foreach ($items as $item) {
            echo $item;
        }
    }
}"#,
            r#"<?php
function run(array $items)
{
    foreach ($items as $item) {
        echo $item;
    }
    foreach ($items as $item) {
        echo $item;
    }
    foreach ($items as $item) {
        echo $item;
    }
    foreach ($items as $item) {
        echo $item;
    }
}"#,
        );
    }

    #[test]
    fn unwraps_an_array_param_passed_to_a_method() {
        check(
            r#"<?php
final class Repository
{
    public function createQueryBuilder(array $filters, array $sortBy = [])
    {
        if ([] === $filters && [] !== $sortBy) {
            $this->enhancer->addFilters($filters, $sortBy);
        }

        if ([] !== $sortBy) {
            foreach ($sortBy as $field => $order) {
                if ('uuid' === $field) {
                    $this->addOrderBy('uuid', $order);
                } elseif ('created' === $field) {
                    $this->addOrderBy('created', $order);
                }
            }
        }
    }
}"#,
            r#"<?php
final class Repository
{
    public function createQueryBuilder(array $filters, array $sortBy = [])
    {
        if ([] === $filters && [] !== $sortBy) {
            $this->enhancer->addFilters($filters, $sortBy);
        }

        foreach ($sortBy as $field => $order) {
            if ('uuid' === $field) {
                $this->addOrderBy('uuid', $order);
            } elseif ('created' === $field) {
                $this->addOrderBy('created', $order);
            }
        }
    }
}"#,
        );
    }

    #[test]
    fn keeps_an_array_param_a_method_may_take_by_reference() {
        let source = r#"<?php
final class Enhancer
{
    public function fill($first, &$items)
    {
    }
}

function run(Enhancer $enhancer, array $items, array $other, array $bound)
{
    $enhancer->fill(1, $items);
    if ([] !== $items) {
        foreach ($items as $item) {
        }
    }
    $enhancer->fill(items: $other);
    if ([] !== $other) {
        foreach ($other as $item) {
        }
    }
    $statement->bindParam('id', $bound);
    if ([] !== $bound) {
        foreach ($bound as $item) {
        }
    }
}"#;
        check(source, source);
    }

    #[test]
    fn unwraps_a_local_array_and_keeps_both_comments() {
        check(
            r#"<?php
function run()
{
    $values = [];

    // put values
    if ($values) {
        // loop
        foreach ($values as $value) {
            echo $value;
        }
    }
}"#,
            r#"<?php
function run()
{
    $values = [];

    // put values
    // loop
    foreach ($values as $value) {
        echo $value;
    }
}"#,
        );
    }

    #[test]
    fn unwraps_a_local_last_assigned_a_native_array_function() {
        check(
            r#"<?php
final class ListBuilder
{
    public function cleanup(string $path, string $locale): string
    {
        $replacers = $this->replacers['default'] ?? [];

        $replacers = \array_merge(
            $replacers,
            $this->replacers[$locale] ?? []
        );
        $locale = \str_replace('-', '_', $locale);

        if (\count($replacers) > 0) {
            foreach ($replacers as $key => $value) {
                $path = \str_replace($key, $value, $path);
            }
        }

        return $path;
    }

    protected function assignGroupBy($queryBuilder)
    {
        $groupByFields = \array_merge($this->groupByFields, $this->sortFields);

        if (!empty($groupByFields)) {
            foreach ($groupByFields as $field) {
                // aggregate fields must
                // not be grouped by
                if ($field instanceof FieldDescriptor) {
                    $queryBuilder->addGroupBy($field->getSelect());
                }
            }
        }
    }
}"#,
            r#"<?php
final class ListBuilder
{
    public function cleanup(string $path, string $locale): string
    {
        $replacers = $this->replacers['default'] ?? [];

        $replacers = \array_merge(
            $replacers,
            $this->replacers[$locale] ?? []
        );
        $locale = \str_replace('-', '_', $locale);

        foreach ($replacers as $key => $value) {
            $path = \str_replace($key, $value, $path);
        }

        return $path;
    }

    protected function assignGroupBy($queryBuilder)
    {
        $groupByFields = \array_merge($this->groupByFields, $this->sortFields);

        foreach ($groupByFields as $field) {
            // aggregate fields must
            // not be grouped by
            if ($field instanceof FieldDescriptor) {
                $queryBuilder->addGroupBy($field->getSelect());
            }
        }
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_local_whose_last_mention_is_no_array_assignment() {
        let source = r#"<?php
function run($values, &$byReference)
{
    $mentioned = array_merge($values, []);
    normalize($mentioned);
    if ($mentioned) {
        foreach ($mentioned as $value) {
        }
    }
    $loaded = load();
    if (!empty($loaded)) {
        foreach ($loaded as $value) {
        }
    }
    $reset = function () use (&$captured) {
        $captured = null;
    };
    $captured = array_values($values);
    $reset();
    if (!empty($captured)) {
        foreach ($captured as $value) {
        }
    }
}"#;
        check(source, source);
    }

    #[test]
    fn unwraps_a_local_the_flow_pass_proves_an_array() {
        check(
            r#"<?php
function run($values, &$byReference)
{
    $byReference = array_values($values);
    if (!empty($byReference)) {
        foreach ($byReference as $value) {
        }
    }
    if ($values) {
        $nested = array_values($values);
    }
    if (!empty($nested)) {
        foreach ($nested as $value) {
        }
    }
}"#,
            r#"<?php
function run($values, &$byReference)
{
    $byReference = array_values($values);
    foreach ($byReference as $value) {
    }
    if ($values) {
        $nested = array_values($values);
    }
    foreach ($nested as $value) {
    }
}"#,
        );
    }

    #[test]
    fn unwraps_a_local_assigned_a_method_of_a_nullable_receiver() {
        let source = "<?php
use Http\\Request;
class RoleController
{
    public function put(Request $request)
    {
        $files = $request->files->all();
        if (!empty($files)) {
            foreach ($files as $file) {
                echo $file;
            }
        }
    }
}";
        let expected = "<?php
use Http\\Request;
class RoleController
{
    public function put(Request $request)
    {
        $files = $request->files->all();
        foreach ($files as $file) {
            echo $file;
        }
    }
}";
        check_with_collector(REQUEST, source, expected);
    }

    #[test]
    fn unwraps_an_offset_assigned_an_array_literal_right_before() {
        check(
            r#"<?php
class Some
{
    private static $groups = [];

    public static function run($group)
    {
        self::$groups[$group] = ['foo'];

        if (!empty(self::$groups[$group])) {
            foreach (self::$groups[$group] as $note) {
                echo $note;
            }
        }
    }
}"#,
            r#"<?php
class Some
{
    private static $groups = [];

    public static function run($group)
    {
        self::$groups[$group] = ['foo'];

        foreach (self::$groups[$group] as $note) {
            echo $note;
        }
    }
}"#,
        );
    }

    #[test]
    fn keeps_an_offset_assigned_an_array_literal_earlier() {
        check(
            r#"<?php
function run($groups, $group)
{
    $groups[$group] = ['foo'];
    echo 1;
    if (!empty($groups[$group])) {
        foreach ($groups[$group] as $note) {
            echo $note;
        }
    }
}"#,
            r#"<?php
function run($groups, $group)
{
    $groups[$group] = ['foo'];
    echo 1;
    if (!empty($groups[$group])) {
        foreach ($groups[$group] as $note) {
            echo $note;
        }
    }
}"#,
        );
    }

    #[test]
    fn unwraps_a_foreach_over_an_array_property() {
        check(
            r#"<?php
final class SomeClass
{
    private array $items = [];

    public function run()
    {
        if ($this->items) {
            foreach ($this->items as $item) {
            }
        }
    }
}"#,
            r#"<?php
final class SomeClass
{
    private array $items = [];

    public function run()
    {
        foreach ($this->items as $item) {
        }
    }
}"#,
        );
    }

    #[test]
    fn drops_an_empty_early_return_before_the_closing_foreach() {
        check(
            r#"<?php
function run(array $items, array $other)
{
    if (empty($items)) {
        return;
    }

    foreach ($items as $item) {
        echo $item;
    }

    if (empty($other)) {
        return;
    }

    foreach ($other as $item) {
        echo $item;
    }
}"#,
            r#"<?php
function run(array $items, array $other)
{
    if (empty($items)) {
        return;
    }

    foreach ($items as $item) {
        echo $item;
    }

    foreach ($other as $item) {
        echo $item;
    }
}"#,
        );
    }

    #[test]
    fn keeps_checks_over_values_that_may_not_be_arrays() {
        check(
            r#"<?php
class SomeClass
{
    private $items = null;

    public function run(?array $nullable, $untyped, array $default = null, array $written)
    {
        if (!empty($nullable)) {
            foreach ($nullable as $value) {
            }
        }
        if (count($untyped) > 0) {
            foreach ($untyped as $value) {
            }
        }
        if (!empty($default)) {
            foreach ($default as $value) {
            }
        }
        $written = load();
        if ($written) {
            foreach ($written as $value) {
            }
        }
        if ($this->items) {
            foreach ($this->items as $value) {
            }
        }
        if (!empty($_SESSION)) {
            foreach ($_SESSION as $value) {
            }
        }
        if ($local) {
            foreach ($local as $value) {
            }
        }
        $local = [];
    }
}"#,
            r#"<?php
class SomeClass
{
    private $items = null;

    public function run(?array $nullable, $untyped, array $default = null, array $written)
    {
        if (!empty($nullable)) {
            foreach ($nullable as $value) {
            }
        }
        if (count($untyped) > 0) {
            foreach ($untyped as $value) {
            }
        }
        if (!empty($default)) {
            foreach ($default as $value) {
            }
        }
        $written = load();
        if ($written) {
            foreach ($written as $value) {
            }
        }
        if ($this->items) {
            foreach ($this->items as $value) {
            }
        }
        if (!empty($_SESSION)) {
            foreach ($_SESSION as $value) {
            }
        }
        if ($local) {
            foreach ($local as $value) {
            }
        }
        $local = [];
    }
}"#,
        );
    }

    #[test]
    fn keeps_an_if_with_an_else_a_throw_or_a_different_foreach() {
        check(
            r#"<?php
function run(array $items, array $other)
{
    if ($items !== []) {
        foreach ($items as $value) {
        }
    } else {
        return;
    }
    if ($items !== []) {
        foreach ($other as $value) {
        }
    }
    if (empty($items)) {
        throw new Exception('empty');
    }
    foreach ($items as $item) {
    }
}"#,
            r#"<?php
function run(array $items, array $other)
{
    if ($items !== []) {
        foreach ($items as $value) {
        }
    } else {
        return;
    }
    if ($items !== []) {
        foreach ($other as $value) {
        }
    }
    if (empty($items)) {
        throw new Exception('empty');
    }
    foreach ($items as $item) {
    }
}"#,
        );
    }

    #[test]
    fn unwraps_a_check_on_a_variable_the_flow_pass_proves_an_array() {
        check(
            "<?php\nfinal class SomeClass\n{\n    public function run(?array $items = null): void\n    {\n        $items ??= [];\n        echo count($items);\n        if ($items) {\n            foreach ($items as $item) {\n                echo $item;\n            }\n        }\n    }\n}",
            "<?php\nfinal class SomeClass\n{\n    public function run(?array $items = null): void\n    {\n        $items ??= [];\n        echo count($items);\n        foreach ($items as $item) {\n            echo $item;\n        }\n    }\n}",
        );
    }
}
