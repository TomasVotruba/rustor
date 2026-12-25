//! The values a local variable is written: its only definition, or every assignment of it.

use std::cell::OnceCell;
use std::collections::HashMap;
use std::rc::Rc;

use php_parser::ast::Node;
use php_parser::visitor::walk::for_each_child;

use super::flow::TypeMap;
use super::nodeutil::{identifier_name, node_id};
use super::nodewalk::inspect;
use super::scope::Scope;
use super::variablescope::has_hidden_access;
use crate::rector::FileContext;

/// The expression a variable read was assigned, as the flow pass follows it: the one every path to the read
/// assigned it last.
pub struct Values<'t, 'a> {
    root: &'t Node<'a>,
    /// Asks the flow pass of the file
    load: Box<dyn Fn() -> Rc<TypeMap> + 't>,
    types: OnceCell<Rc<TypeMap>>,
    /// The assigned expressions by id, found on first use
    assigned: OnceCell<HashMap<usize, &'t Node<'a>>>,
}

impl<'t, 'a> Values<'t, 'a> {
    /// Walks nothing until the first question.
    pub fn new(root: &'t Node<'a>, context: &'t FileContext<'_>) -> Self {
        Values {
            root,
            load: Box::new(move || context.file_types_alone(root)),
            types: OnceCell::new(),
            assigned: OnceCell::new(),
        }
    }

    /// Like [`Self::new`], reading the flow pass the rule already has.
    pub fn of(root: &'t Node<'a>, types: Rc<TypeMap>) -> Self {
        Values {
            root,
            load: Box::new(move || Rc::clone(&types)),
            types: OnceCell::new(),
            assigned: OnceCell::new(),
        }
    }

    /// The expression the variable holds at this read, None for another expression or a variable the pass lost.
    pub fn get(&self, expr: &Node<'_>) -> Option<&'t Node<'a>> {
        let types = self.types.get_or_init(|| (self.load)());
        let id = types.value_id(expr)?;
        let assigned = self.assigned.get_or_init(|| {
            let mut assigned = HashMap::new();
            inspect(self.root, &mut |node| {
                if let Node::ExprAssign(assign) = node
                    && let Some(value) = &assign.expr
                {
                    assigned.insert(node_id(value), value);
                }
                true
            });
            assigned
        });
        assigned.get(&id).copied()
    }
}

/// The definition a local variable gets: the value of its one plain assignment, or the parameter declaring it
/// when it is never assigned.
pub type SoleDefinition<'t, 'a> = (Option<&'t Node<'a>>, Option<&'t Node<'a>>);

/// The only definition of the variable (named with its `$`) in its scope, none when it is written any
/// other way or the scope hides access to it.
pub fn sole_definition<'t, 'a>(
    root: &'t Node<'a>,
    name: &str,
    scope: &Scope<'t, 'a>,
) -> Option<SoleDefinition<'t, 'a>> {
    let (body, parameters) = function_body(root, scope.function, name)?;
    if body.has_hidden_access() {
        return None;
    }
    let (values, written) = body.assigned_values(name);
    if written {
        return None;
    }
    if let Some(parameter) = find_parameter(parameters, name) {
        let Node::Parameter(typed) = parameter else {
            return None;
        };
        if !values.is_empty() || typed.ampersand_tkn.is_some() || typed.variadic_tkn.is_some() {
            return None;
        }
        return Some((None, Some(parameter)));
    }
    let [value] = values.as_slice() else {
        return None;
    };
    Some((Some(*value), None))
}

/// The statements a variable lives in and the parameters that define it.
/// Top-level code counts only when nothing in the file can reach a global from
/// elsewhere. A closure importing the variable is declined.
fn function_body<'t, 'a>(
    root: &'t Node<'a>,
    function: Option<&'t Node<'a>>,
    name: &str,
) -> Option<(Body<'t, 'a>, &'t [Node<'a>])> {
    match function {
        Some(Node::StmtClassMethod(method)) => Some((
            Body::Node(method.stmt.as_ref()?),
            method.params.as_deref().unwrap_or_default(),
        )),
        Some(Node::StmtFunction(function)) => Some((
            Body::Statements(function.stmts.as_deref().unwrap_or_default()),
            function.params.as_deref().unwrap_or_default(),
        )),
        Some(Node::ExprClosure(closure)) => {
            let imports = closure.uses.iter().flatten().any(
                |closure_use| {
                    matches!(closure_use, Node::ExprClosureUse(used) if variable_name_of(used.var.as_ref()) == name)
                },
            );
            if imports {
                return None;
            }
            Some((
                Body::Statements(closure.stmts.as_deref().unwrap_or_default()),
                closure.params.as_deref().unwrap_or_default(),
            ))
        }
        None if !reaches_globals(root) => Some((Body::Node(root), &[])),
        _ => None,
    }
}

/// Whether two references point at the same node.
fn same(left: &Node<'_>, right: &Node<'_>) -> bool {
    node_id(left) == node_id(right)
}

fn holds(slot: &Option<Node<'_>>, node: &Node<'_>) -> bool {
    slot.as_ref().is_some_and(|held| same(held, node))
}

/// The last parameter declaring the variable, as PHP lets it shadow earlier ones.
fn find_parameter<'t, 'a>(parameters: &'t [Node<'a>], name: &str) -> Option<&'t Node<'a>> {
    parameters.iter().rev().find(
        |candidate| matches!(candidate, Node::Parameter(parameter) if variable_name_of(parameter.var.as_ref()) == name),
    )
}

fn variable_name_of<'a>(node: Option<&Node<'a>>) -> &'a str {
    match node {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()).unwrap_or_default(),
        _ => "",
    }
}

/// Whether the file names a `global` or `$GLOBALS`, so a top-level variable may
/// be written from inside a function.
fn reaches_globals(root: &Node<'_>) -> bool {
    let mut found = false;
    inspect(root, &mut |node| {
        match node {
            Node::StmtGlobal(_) => found = true,
            Node::ExprVariable(_) if variable_name_of(Some(node)) == "$GLOBALS" => found = true,
            _ => {}
        }
        !found
    });
    found
}

/// The code a local variable lives in: a statement node, or a function's statement list.
enum Body<'t, 'a> {
    Node(&'t Node<'a>),
    Statements(&'t [Node<'a>]),
}

impl<'t, 'a> Body<'t, 'a> {
    fn has_hidden_access(&self) -> bool {
        match self {
            Body::Node(node) => has_hidden_access(node),
            Body::Statements(statements) => statements.iter().any(has_hidden_access),
        }
    }

    fn assigned_values(&self, name: &str) -> (Vec<&'t Node<'a>>, bool) {
        self.collect_assigned_values(name, false)
    }

    /// Like [`Body::assigned_values`], also counting the right-hand side of a `??=` to the variable as a
    /// value it may take when with_coalesce is set.
    fn collect_assigned_values(&self, name: &str, with_coalesce: bool) -> (Vec<&'t Node<'a>>, bool) {
        let mut values = Vec::new();
        let mut written = false;
        match self {
            Body::Node(root) => for_each_child(root, &mut |child| {
                collect_assigned(child, Some(root), name, with_coalesce, &mut values, &mut written)
            }),
            Body::Statements(statements) => {
                for statement in statements.iter() {
                    collect_assigned(statement, None, name, with_coalesce, &mut values, &mut written);
                }
            }
        }
        (values, written)
    }
}

/// The right-hand sides of the plain assignments to the variable (named with its
/// `$`) within body, and whether it is also written any other way - by reference,
/// as a parameter, in a list() and the like.
pub fn assigned_values<'t, 'a>(body: &'t Node<'a>, name: &str) -> (Vec<&'t Node<'a>>, bool) {
    Body::Node(body).assigned_values(name)
}

/// Like [`assigned_values`], over a function's statement list.
pub fn assigned_values_in<'t, 'a>(statements: &'t [Node<'a>], name: &str) -> (Vec<&'t Node<'a>>, bool) {
    Body::Statements(statements).assigned_values(name)
}

/// Nested functions, closures and classes are their own scopes and are skipped,
/// except that a closure importing the variable by reference writes it.
fn collect_assigned<'t, 'a>(
    node: &'t Node<'a>,
    parent: Option<&'t Node<'a>>,
    name: &str,
    with_coalesce: bool,
    values: &mut Vec<&'t Node<'a>>,
    written: &mut bool,
) {
    if *written {
        return;
    }
    match node {
        Node::StmtFunction(_)
        | Node::StmtClass(_)
        | Node::StmtTrait(_)
        | Node::StmtInterface(_)
        | Node::StmtEnum(_) => {
            return;
        }
        Node::ExprClosure(closure) => {
            *written = closure.uses.iter().flatten().any(|closure_use| {
                matches!(closure_use, Node::ExprClosureUse(used)
                    if used.ampersand_tkn.is_some() && variable_name_of(used.var.as_ref()) == name)
            });
            return;
        }
        // a parameter of the same name shadows the variable in the whole arrow function
        Node::ExprArrowFunction(arrow)
            if arrow.params.iter().flatten().any(
                |parameter| matches!(parameter, Node::Parameter(declared) if variable_name_of(declared.var.as_ref()) == name),
            ) =>
        {
            return;
        }
        Node::ExprAssign(assign) if destructures(assign.var.as_ref(), name) => {
            *written = true;
            return;
        }
        Node::StmtForeach(foreach) if destructures(foreach.var.as_ref(), name) => {
            *written = true;
            return;
        }
        Node::ExprVariable(variable) if identifier_name(variable.name.as_ref()) == Some(name) => match parent {
            Some(Node::ExprAssign(assign)) if holds(&assign.var, node) => values.extend(assign.expr.as_ref()),
            Some(Node::ExprAssignCoalesce(assign)) if with_coalesce && holds(&assign.var, node) => {
                values.extend(assign.expr.as_ref())
            }
            _ => *written = writes(node, parent),
        },
        _ => {}
    }
    for_each_child(node, &mut |child| {
        collect_assigned(child, Some(node), name, with_coalesce, values, written)
    });
}

/// Whether the `[...]` or `list()` destructuring target binds the variable, nested patterns included.
pub(crate) fn destructures(target: Option<&Node<'_>>, name: &str) -> bool {
    let items = match target {
        Some(Node::ExprArray(array)) => array.items.as_deref(),
        Some(Node::ExprList(list)) => list.items.as_deref(),
        _ => return false,
    };
    items.unwrap_or_default().iter().any(|item| match item {
        Node::ExprArrayItem(item) => {
            variable_name_of(item.val.as_ref()) == name || destructures(item.val.as_ref(), name)
        }
        _ => false,
    })
}

/// Whether parent may write the variable node it holds; an array item only by reference, destructuring is
/// caught at its assignment.
fn writes(node: &Node<'_>, parent: Option<&Node<'_>>) -> bool {
    let Some(parent) = parent else {
        return false;
    };
    match parent {
        Node::ExprAssignReference(_)
        | Node::ExprPreInc(_)
        | Node::ExprPreDec(_)
        | Node::ExprPostInc(_)
        | Node::ExprPostDec(_)
        | Node::ExprList(_)
        | Node::StmtUnset(_)
        | Node::StmtGlobal(_)
        | Node::StmtStaticVar(_)
        | Node::Parameter(_)
        | Node::ExprClosureUse(_) => true,
        Node::ExprArrayItem(item) => item.ampersand_tkn.is_some(),
        Node::ExprAssignBitwiseAnd(typed) => holds(&typed.var, node),
        Node::ExprAssignBitwiseOr(typed) => holds(&typed.var, node),
        Node::ExprAssignBitwiseXor(typed) => holds(&typed.var, node),
        Node::ExprAssignCoalesce(typed) => holds(&typed.var, node),
        Node::ExprAssignConcat(typed) => holds(&typed.var, node),
        Node::ExprAssignDiv(typed) => holds(&typed.var, node),
        Node::ExprAssignMinus(typed) => holds(&typed.var, node),
        Node::ExprAssignMod(typed) => holds(&typed.var, node),
        Node::ExprAssignMul(typed) => holds(&typed.var, node),
        Node::ExprAssignPlus(typed) => holds(&typed.var, node),
        Node::ExprAssignPow(typed) => holds(&typed.var, node),
        Node::ExprAssignShiftLeft(typed) => holds(&typed.var, node),
        Node::ExprAssignShiftRight(typed) => holds(&typed.var, node),
        Node::ExprArrayDimFetch(typed) => holds(&typed.var, node),
        Node::StmtForeach(typed) => holds(&typed.key, node) || holds(&typed.var, node),
        Node::StmtCatch(typed) => holds(&typed.var, node),
        Node::Argument(argument) => argument.ampersand_tkn.is_some(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rule::internal::scope::walk;
    use crate::testing::with_root;

    #[test]
    fn sole_definition_of_a_variable() {
        let cases = [
            ("function run() { $value = 1; return $value; }", "value"),
            ("function run($value) { return $value; }", "parameter"),
            ("function run($value) { $value = 1; return $value; }", "-"),
            ("function run() { $value = 1; $value = 2; return $value; }", "-"),
            ("function run() { $value = 1; $value++; return $value; }", "-"),
            ("function run() { $value = 1; extract([]); return $value; }", "-"),
            ("function run() { $value = 1; $alias = &$value; return $value; }", "-"),
            ("function run() { return $value; }", "-"),
            ("$value = 1; return $value;", "value"),
            ("$value = 1; return $value; function run() { global $value; }", "-"),
        ];
        for (source, expected) in cases {
            with_root(&format!("<?php {source}"), |_, root| {
                walk(root, &mut |node, scope| {
                    if matches!(node, Node::StmtReturn(_)) {
                        let found = match sole_definition(root, "$value", scope) {
                            Some((Some(_), _)) => "value",
                            Some((None, Some(_))) => "parameter",
                            _ => "-",
                        };
                        assert_eq!(found, expected, "{source}");
                    }
                });
            });
        }
    }

    #[test]
    fn collects_assigned_values() {
        with_root("<?php function f() { $a = 1; $a = 2; $b = &$c; }", |_, root| {
            let Node::Root(file) = &*root else { panic!("root") };
            let Some(Node::StmtFunction(function)) = file.stmts.iter().flatten().next() else {
                panic!("function")
            };
            let Some(body) = function.stmts.as_deref() else {
                panic!("body")
            };
            let (values, written) = assigned_values_in(body, "$a");
            assert_eq!(values.len(), 2);
            assert!(!written);
            assert!(assigned_values_in(body, "$b").1);
        });
    }

    #[test]
    fn array_item_writes_only_by_reference_or_destructuring() {
        let code = "<?php function f() { $a = 1; $x = ['k' => $a, [$a]]; [$b, [, $c]] = g(); \
            list('k' => $d) = g(); foreach (g() as [$e]) {} $y = [&$h]; }";
        with_root(code, |_, root| {
            let Node::Root(file) = &*root else { panic!("root") };
            let Some(Node::StmtFunction(function)) = file.stmts.iter().flatten().next() else {
                panic!("function")
            };
            let Some(body) = function.stmts.as_deref() else {
                panic!("body")
            };
            let (values, written) = assigned_values_in(body, "$a");
            assert_eq!(values.len(), 1);
            assert!(!written);
            for name in ["$b", "$c", "$d", "$e", "$h"] {
                assert!(assigned_values_in(body, name).1, "{name}");
            }
        });
    }
}
