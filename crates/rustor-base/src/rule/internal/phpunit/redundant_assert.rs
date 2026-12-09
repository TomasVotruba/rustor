use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;

use super::assign_count::variable_name;
use crate::rule::internal::nodeutil::{identifier_name, name_text};
use crate::rule::internal::nodewalk::inspect;

/// Tracks the `assertInstanceOf()` calls a rule added, to drop the same assert
/// written later in the statement list, until the variable is assigned again.
/// Names go without `$`, classes without a leading `\`.
#[derive(Default)]
pub struct AddedAsserts {
    asserts: Vec<(String, String)>,
}

impl AddedAsserts {
    pub fn add(&mut self, name: &str, class_name: &str) {
        let name = name.strip_prefix('$').unwrap_or(name);
        self.asserts.push((name.to_string(), class_name.to_string()));
    }

    /// Whether the statement repeats an added assert.
    pub fn is_redundant(&self, statement: &Node<'_>) -> bool {
        self.asserts
            .iter()
            .any(|(name, class_name)| is_assert_instance_of(statement, name, class_name))
    }

    /// Forgets the asserts of variables the statement assigns.
    pub fn forget_assigned(&mut self, statement: &Node<'_>) {
        self.asserts.retain(|(name, _)| !assigns(statement, name));
    }
}

/// Whether the statement is `assertInstanceOf(Foo::class, $name)`.
fn is_assert_instance_of(statement: &Node<'_>, name: &str, class_name: &str) -> bool {
    let Node::StmtExpression(expression) = statement else {
        return false;
    };
    let (method, arguments) = match &expression.expr {
        Some(Node::ExprMethodCall(call)) => (call.method.as_ref(), call.args.as_deref()),
        Some(Node::ExprStaticCall(call)) => (call.call.as_ref(), call.args.as_deref()),
        _ => return false,
    };
    if !identifier_name(method).is_some_and(|method| method.eq_ignore_ascii_case("assertInstanceOf")) {
        return false;
    }
    let [Node::Argument(class), Node::Argument(variable), ..] = arguments.unwrap_or_default() else {
        return false;
    };
    if class.name.is_some() || variable.name.is_some() || variable.expr.as_ref().and_then(variable_name) != Some(name) {
        return false;
    }
    let Some(Node::ExprClassConstFetch(fetch)) = &class.expr else {
        return false;
    };
    let Some(class_node) = &fetch.class else {
        return false;
    };
    let asserted = resolved_name(class_node).map_or_else(|| name_text(class_node), str::to_string);
    asserted.trim_start_matches('\\').eq_ignore_ascii_case(class_name)
}

/// Whether the statement assigns the variable anywhere.
fn assigns(statement: &Node<'_>, name: &str) -> bool {
    let mut found = false;
    inspect(statement, &mut |node| {
        if let Node::ExprAssign(assign) = node
            && assign.var.as_ref().and_then(variable_name) == Some(name)
        {
            found = true;
        }
        !found
    });
    found
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Node;

    use super::AddedAsserts;
    use crate::testing::with_root;

    #[test]
    fn redundant_until_the_variable_is_assigned_again() {
        let source = r"<?php
            $this->assertInstanceOf(\App\Foo::class, $foo);
            self::assertInstanceOf(\app\foo::class, $foo);
            $this->assertInstanceOf(\App\Bar::class, $foo);
            $this->assertInstanceOf(\App\Foo::class, $bar);
            $foo = $this->find();
            $this->assertInstanceOf(\App\Foo::class, $foo);";
        with_root(source, |_, root| {
            let Node::Root(file) = root else { panic!("root") };
            let statements = file.stmts.as_deref().unwrap_or_default();
            let mut added = AddedAsserts::default();
            added.add("$foo", "App\\Foo");
            let redundant: Vec<bool> = statements
                .iter()
                .map(|statement| {
                    let redundant = added.is_redundant(statement);
                    added.forget_assigned(statement);
                    redundant
                })
                .collect();
            assert_eq!(redundant, [true, true, false, false, false, false]);
        });
    }
}
