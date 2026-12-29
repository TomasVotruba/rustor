//! Adds a `bool` return type to a method whose body holds a try with a catch, when the first return of the try
//! itself is a boolean expression and the first return of each catch and of a finally a boolean, as Rector's
//! `AddReturnTypeFromTryCatchTypeRector` reads their native types. It reads no return outside them. A try returning
//! a `true` or `false` literal is left to the rules typing literals. Requires PHP 7.0+.
//!
//! A public or protected method is held back when its hierarchy cannot be proven; as in Rector, an override in a
//! subclass holds nothing back.

use std::sync::Arc;

use php_parser::ast::{Node, StmtReturn};
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::flow::{Kind, TypeMap};
use rustor_base::rule::internal::methodreturn::{contains_yield, file_registry, type_overridable_methods};
use rustor_base::rule::internal::nodeutil::is_boolean_constant;

/// Types methods a try and its catches return booleans from.
#[derive(Default)]
pub struct AddTryCatchBoolReturnType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl AddTryCatchBoolReturnType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddTryCatchBoolReturnType {
            php_version,
            class_registry: None,
        }
    }

    /// Resolves the hierarchy against project-wide data, so a parent declared in another file is read.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        AddTryCatchBoolReturnType {
            php_version,
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for AddTryCatchBoolReturnType {
    fn name(&self) -> &'static str {
        "add-try-catch-bool-return-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["catch"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let flow = context.types(root, None);
        let file_wide;
        let class_registry = match self.class_registry.as_deref() {
            Some(class_registry) => class_registry,
            None => {
                file_wide = file_registry(root);
                &file_wide
            }
        };
        let mut changed = false;
        type_overridable_methods(context.arena, root, class_registry, &mut |returns, body| {
            let typed = returns_try_catch_bool(returns, body, &flow);
            changed |= typed;
            typed.then(|| "bool".to_string())
        });
        changed
    }
}

/// Whether every return has a value, and the last try with a catch among the body's own statements returns a
/// boolean expression first, and every catch and finally of those try statements a boolean.
fn returns_try_catch_bool(returns: &[&StmtReturn<'_>], body: &Node<'_>, flow: &TypeMap) -> bool {
    let Node::StmtStmtList(list) = body else {
        return false;
    };
    if returns.iter().any(|statement| statement.expr.is_none()) || contains_yield(body) {
        return false;
    }
    let mut try_returns = None;
    for statement in list.stmts.as_deref().unwrap_or_default() {
        let Node::StmtTry(node) = statement else {
            continue;
        };
        let catches = node.catches.as_deref().unwrap_or_default();
        if catches.is_empty() {
            continue;
        }
        try_returns = first_return(node.stmts.as_deref()).filter(|expr| !is_literal(expr));
        for catch in catches {
            let Node::StmtCatch(catch) = catch else {
                return false;
            };
            if !first_return(catch.stmts.as_deref()).is_some_and(|expr| is_bool(expr, flow)) {
                return false;
            }
        }
        if let Some(Node::StmtFinally(finally)) = &node.finally
            && first_return(finally.stmts.as_deref()).is_some_and(|expr| !is_bool(expr, flow))
        {
            return false;
        }
    }
    try_returns.is_some_and(|expr| is_bool(expr, flow))
}

/// The value of the first return among the statements themselves.
fn first_return<'t, 'a>(statements: Option<&'t [Node<'a>]>) -> Option<&'t Node<'a>> {
    statements
        .unwrap_or_default()
        .iter()
        .find_map(|statement| match statement {
            Node::StmtReturn(statement) => statement.expr.as_ref(),
            _ => None,
        })
}

fn is_literal(expr: &Node<'_>) -> bool {
    matches!(expr, Node::ExprConstFetch(node) if is_boolean_constant(node))
}

/// Whether the native type of the expression is a boolean.
fn is_bool(expr: &Node<'_>, flow: &TypeMap) -> bool {
    is_literal(expr) || flow.kind(expr) == Kind::Bool
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn method(return_type: &str, body: &str) -> String {
        format!(
            "<?php\nclass Rule\n{{\n    public function passes($value){return_type}\n    {{\n        {body}\n    }}\n}}"
        )
    }

    fn check(body: &str, return_type: &str) {
        assert_rule(
            &AddTryCatchBoolReturnType::new(None),
            &method("", body),
            &method(return_type, body),
        );
    }

    #[test]
    fn types_a_try_returning_a_boolean_expression_by_its_catches() {
        // the return before the try is not read
        check(
            "if ($value instanceof \\Countable) {\n            return $this->other($value);\n        }\n        try {\n            return ! is_null($value) && $this->other($value);\n        } catch (\\TypeError) {\n            return false;\n        }",
            ": bool",
        );
        check(
            "try {\n            return $value > 1;\n        } catch (\\TypeError) {\n            return false;\n        } catch (\\Exception) {\n            return $value instanceof \\Countable;\n        } finally {\n            $value = null;\n        }",
            ": bool",
        );
    }

    #[test]
    fn leaves_other_try_statements_untouched() {
        let bodies = [
            // a literal is left to the rules typing literals
            "try {\n            return true;\n        } catch (\\Exception) {\n            return false;\n        }",
            "try {\n            return $value > 1;\n        } catch (\\Exception) {\n            return null;\n        }",
            "try {\n            return $value > 1;\n        } catch (\\Exception) {\n            $value = 1;\n        }\n        return true;",
            "try {\n            return $value > 1;\n        } catch (\\Exception) {\n            return false;\n        } finally {\n            return 'a';\n        }",
            "try {\n            return $value > 1;\n        } finally {\n            $value = 1;\n        }",
            "try {\n            return $this->other($value);\n        } catch (\\Exception) {\n            return false;\n        }",
            "if ($value) {\n            return;\n        }\n        try {\n            return $value > 1;\n        } catch (\\Exception) {\n            return false;\n        }",
        ];
        for body in bodies {
            check(body, "");
        }
    }
}
