//! Tells whether an expression in execute() is an int, the cases PHPStan reads as one knowing only the file.

use std::collections::HashSet;

use php_parser::ast::{ExprClassConstFetch, Node, StmtClass};
use php_parser::visitor::nsresolver::resolved_name;

use super::COMMAND;
use rustor_base::classsignature::Collector;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::flow::{Type, TypeMap};
use rustor_base::rule::internal::funccall::single_name_part;
use rustor_base::rule::internal::localcallee::is_this;
use rustor_base::rule::internal::methodreturn::type_text;
use rustor_base::rule::internal::nodeutil::{identifier_name, name_text, text};
use rustor_base::rule::internal::symfony::{is_name, local_assigned_values};

/// The functions that always return an int.
const INTEGER_FUNCTIONS: &[&str] = &[
    "count",
    "intval",
    "random_int",
    "rand",
    "mt_rand",
    "strlen",
    "mb_strlen",
    "crc32",
    "ord",
    "time",
];

/// The exit codes Command declares.
const COMMAND_CONSTANTS: &[&str] = &["success", "failure", "invalid"];

pub(super) struct IntegerProver<'t, 'a> {
    pub class: &'t StmtClass<'a>,
    pub class_name: &'t str,
    pub method: &'t Node<'a>,
    pub collector: Option<&'t Collector>,
    /// The property fetches, by address, of a property declared `int`
    pub int_properties: &'t HashSet<usize>,
    /// The types of the flow pass.
    pub types: &'t TypeMap,
}

impl IntegerProver<'_, '_> {
    pub fn is_integer(&self, expr: &Node<'_>) -> bool {
        self.is_integer_seen(expr, &mut HashSet::new())
    }

    fn is_integer_seen(&self, expr: &Node<'_>, seen: &mut HashSet<String>) -> bool {
        if self.types.get(expr).is_some_and(Type::is_int) {
            return true;
        }
        match expr {
            Node::ScalarLnumber(_) | Node::ExprCastInt(_) => true,
            Node::ExprBrackets(typed) => typed
                .expr
                .as_ref()
                .is_some_and(|inner| self.is_integer_seen(inner, seen)),
            Node::ExprUnaryMinus(typed) => typed
                .expr
                .as_ref()
                .is_some_and(|inner| self.is_integer_seen(inner, seen)),
            Node::ExprTernary(typed) => {
                let if_true = typed.if_true.as_ref().or(typed.cond.as_ref());
                if_true.is_some_and(|branch| self.is_integer_seen(branch, seen))
                    && typed
                        .if_false
                        .as_ref()
                        .is_some_and(|branch| self.is_integer_seen(branch, seen))
            }
            Node::ExprMatch(typed) => {
                let arms = typed.arms.as_deref().unwrap_or_default();
                for arm in arms {
                    let Node::MatchArm(arm) = arm else {
                        return false;
                    };
                    if !arm
                        .return_expr
                        .as_ref()
                        .is_some_and(|value| self.is_integer_seen(value, seen))
                    {
                        return false;
                    }
                }
                !arms.is_empty()
            }
            Node::ExprPropertyFetch(_) => self.int_properties.contains(&node_address(expr)),
            Node::ExprClassConstFetch(typed) => self.is_command_constant(typed) || self.is_int_constant(typed),
            Node::ExprFunctionCall(typed) => single_name_part(typed.function.as_ref())
                .is_some_and(|part| INTEGER_FUNCTIONS.contains(&text(part.value).to_lowercase().as_str())),
            Node::ExprMethodCall(typed) => {
                is_this(typed.var.as_ref()) && self.declares_int_return(typed.method.as_ref())
            }
            Node::ExprStaticCall(typed) => {
                self.is_own_class(typed.class.as_ref()) && self.declares_int_return(typed.call.as_ref())
            }
            Node::ExprVariable(typed) => self.is_integer_variable(identifier_name(typed.name.as_ref()), seen),
            _ => false,
        }
    }

    /// Reads `Command::SUCCESS`, or `self::SUCCESS` and the like when the class does not redeclare the constant.
    fn is_command_constant(&self, fetch: &ExprClassConstFetch<'_>) -> bool {
        let Some(name) = identifier_name(fetch.r#const.as_ref()) else {
            return false;
        };
        if !COMMAND_CONSTANTS.contains(&name.to_lowercase().as_str()) {
            return false;
        }
        if fetch
            .class
            .as_ref()
            .and_then(resolved_name)
            .is_some_and(|resolved| is_name(resolved, COMMAND))
        {
            return true;
        }
        self.is_own_class(fetch.class.as_ref()) && !self.declares_constant(name)
    }

    /// Reads a constant the collector knows is an int, of a named class or of self.
    fn is_int_constant(&self, fetch: &ExprClassConstFetch<'_>) -> bool {
        let (Some(collector), Some(name)) = (self.collector, identifier_name(fetch.r#const.as_ref())) else {
            return false;
        };
        let class_name = match fetch.class.as_ref() {
            Some(node @ Node::Name(_)) if name_text(node).eq_ignore_ascii_case("self") => self.class_name.to_string(),
            Some(node @ (Node::Name(_) | Node::NameFullyQualified(_))) => match resolved_name(node) {
                Some(resolved) => resolved.to_string(),
                None => return false,
            },
            _ => return false,
        };
        if ["static", "parent"]
            .iter()
            .any(|keyword| class_name.eq_ignore_ascii_case(keyword))
            || class_name.is_empty()
        {
            return false;
        }
        collector
            .class_constant(&class_name, name)
            .is_some_and(|constant| constant.is_int)
    }

    fn is_own_class(&self, class: Option<&Node<'_>>) -> bool {
        match class {
            Some(Node::Identifier(typed)) => text(typed.value).eq_ignore_ascii_case("static"),
            Some(node @ Node::Name(_)) => {
                let resolved = resolved_name(node).map_or_else(|| name_text(node), str::to_string);
                resolved.eq_ignore_ascii_case("self") || resolved.eq_ignore_ascii_case("static")
            }
            _ => false,
        }
    }

    fn declares_constant(&self, name: &str) -> bool {
        self.class.stmts.iter().flatten().any(|statement| {
            let Node::StmtClassConstList(constants) = statement else {
                return false;
            };
            constants.consts.iter().flatten().any(|constant| {
                matches!(constant, Node::StmtConstant(constant)
                    if identifier_name(constant.name.as_ref()).is_some_and(|declared| declared.eq_ignore_ascii_case(name)))
            })
        })
    }

    /// Whether the class declares the method `: int`.
    fn declares_int_return(&self, method_name: Option<&Node<'_>>) -> bool {
        let Some(name) = identifier_name(method_name) else {
            return false;
        };
        for statement in self.class.stmts.iter().flatten() {
            let Node::StmtClassMethod(method) = statement else {
                continue;
            };
            if identifier_name(method.name.as_ref()).is_some_and(|declared| declared.eq_ignore_ascii_case(name)) {
                return method
                    .return_type
                    .as_ref()
                    .and_then(type_text)
                    .is_some_and(|return_type| return_type.eq_ignore_ascii_case("int"));
            }
        }
        false
    }

    /// Whether every assignment of a local variable is an int.
    fn is_integer_variable(&self, name: Option<&str>, seen: &mut HashSet<String>) -> bool {
        let Some(name) = name else {
            return false;
        };
        if name == "$this" || !seen.insert(name.to_string()) {
            return false;
        }
        let Some(values) = local_assigned_values(None, Some(self.method), name) else {
            return false;
        };
        !values.is_empty() && values.iter().all(|value| self.is_integer_seen(value, seen))
    }
}
