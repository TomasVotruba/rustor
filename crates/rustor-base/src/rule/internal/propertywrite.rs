//! Counts the writes a class makes to its properties, so a property typing
//! rule can tell a property written once from one written anywhere.

use std::collections::HashMap;

use php_parser::ast::Node;
use php_parser::visitor::walk::walk;

use super::nodeutil::identifier_name;

/// Per property name, every write to a property of that name on any object:
/// an assignment, a compound assignment, an increment, an unset, a reference
/// bind, a foreach target or a write through a dimension. computed is set
/// when a write targets a computed name, which could be any property.
#[derive(Debug, Default)]
pub struct Writes {
    pub counts: HashMap<String, usize>,
    pub computed: bool,
    /// Per variable name, `$` included, its writes of the same kinds
    pub variables: HashMap<String, usize>,
}

/// Counts every property write made inside the node, typically a class.
pub fn collect(class: &Node<'_>) -> Writes {
    let mut writes = Writes::default();
    walk(class, &mut |node| match node {
        Node::ExprAssign(n) => writes.record(n.var.as_ref()),
        // binds both sides, so a later write through either one is invisible
        Node::ExprAssignReference(n) => {
            writes.record(n.var.as_ref());
            writes.record(n.expr.as_ref());
        }
        // a `[&$this->name]` reference bind
        Node::ExprArrayItem(n) if n.ampersand_tkn.is_some() => writes.record(n.val.as_ref()),
        Node::StmtForeach(n) => {
            writes.record(n.key.as_ref());
            writes.record(n.var.as_ref());
        }
        Node::StmtUnset(n) => {
            for variable in n.vars.iter().flatten() {
                writes.record(Some(variable));
            }
        }
        Node::ExprPreInc(n) => writes.record(n.var.as_ref()),
        Node::ExprPreDec(n) => writes.record(n.var.as_ref()),
        Node::ExprPostInc(n) => writes.record(n.var.as_ref()),
        Node::ExprPostDec(n) => writes.record(n.var.as_ref()),
        Node::ExprAssignBitwiseAnd(n) => writes.record(n.var.as_ref()),
        Node::ExprAssignBitwiseOr(n) => writes.record(n.var.as_ref()),
        Node::ExprAssignBitwiseXor(n) => writes.record(n.var.as_ref()),
        Node::ExprAssignCoalesce(n) => writes.record(n.var.as_ref()),
        Node::ExprAssignConcat(n) => writes.record(n.var.as_ref()),
        Node::ExprAssignDiv(n) => writes.record(n.var.as_ref()),
        Node::ExprAssignMinus(n) => writes.record(n.var.as_ref()),
        Node::ExprAssignMod(n) => writes.record(n.var.as_ref()),
        Node::ExprAssignMul(n) => writes.record(n.var.as_ref()),
        Node::ExprAssignPlus(n) => writes.record(n.var.as_ref()),
        Node::ExprAssignPow(n) => writes.record(n.var.as_ref()),
        Node::ExprAssignShiftLeft(n) => writes.record(n.var.as_ref()),
        Node::ExprAssignShiftRight(n) => writes.record(n.var.as_ref()),
        _ => {}
    });
    writes
}

impl Writes {
    /// Walks a write target down to the property it changes: a dimension
    /// write changes the array it indexes, a destructuring writes each item.
    fn record(&mut self, target: Option<&Node<'_>>) {
        match target {
            Some(Node::ExprPropertyFetch(fetch)) => self.record_name(fetch.prop.as_ref()),
            Some(Node::ExprNullsafePropertyFetch(fetch)) => self.record_name(fetch.prop.as_ref()),
            Some(Node::ExprArrayDimFetch(fetch)) => self.record(fetch.var.as_ref()),
            Some(Node::ExprVariable(variable)) => {
                if let Some(name) = identifier_name(variable.name.as_ref()) {
                    *self.variables.entry(name.to_string()).or_default() += 1;
                }
            }
            Some(Node::ExprList(list)) => self.record_items(list.items.as_deref()),
            Some(Node::ExprArray(array)) => self.record_items(array.items.as_deref()),
            _ => {}
        }
    }

    fn record_items(&mut self, items: Option<&[Node<'_>]>) {
        for item in items.unwrap_or_default() {
            if let Node::ExprArrayItem(item) = item {
                self.record(item.val.as_ref());
            }
        }
    }

    fn record_name(&mut self, name: Option<&Node<'_>>) {
        match identifier_name(name) {
            Some(name) => *self.counts.entry(name.to_string()).or_default() += 1,
            None => self.computed = true,
        }
    }
}
