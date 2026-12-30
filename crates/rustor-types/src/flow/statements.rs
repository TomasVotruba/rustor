//! Walks the statements: where paths split, meet and end.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use php_parser::ast::{Node, StmtClassConstList, StmtForeach, StmtSwitch, StmtTry};
use php_parser::visitor::nsresolver::resolved_name;

use super::expressions::variable_name;
use super::facts::Facts;
use super::{Atom, ClassScope, Env, Flow, Items, Jump, Place, Type, join};
use crate::boolexpr;
use crate::classsignature::{is_non_numeric_string, type_of};
use crate::nodeutil::{has_modifier_in, identifier_name, name_text, node_id, text};

/// Rounds after which a loop variable still changing its type is given up.
const MAX_LOOP_ROUNDS: usize = 6;

impl<'a> Flow<'a, '_> {
    pub(super) fn statements<'t>(&mut self, statements: impl IntoIterator<Item = &'t Node<'a>>)
    where
        'a: 't,
    {
        let mut dead = Vec::new();
        let mut below_switch = None;
        for statement in statements {
            let below = below_switch.take();
            if let Node::StmtSwitch(switch) = statement
                && self.env.is_some()
                && dead.is_empty()
            {
                below_switch = self.switch(switch);
                continue;
            }
            if self.env.is_none()
                && dead.is_empty()
                && matches!(
                    statement,
                    Node::StmtReturn(_) | Node::StmtThrow(_) | Node::StmtExpression(_)
                )
                && let Some(below) = below
            {
                self.env = Some(below);
                self.statement(statement);
                continue;
            }
            if self.env.is_none() && !is_hoisted(statement) {
                dead.push(statement);
            } else {
                self.statement(statement);
            }
        }
        if !dead.is_empty() {
            self.unreachable(|flow| flow.statements(dead));
        }
    }

    pub(super) fn statement(&mut self, node: &Node<'a>) {
        match node {
            // declarations are hoisted, so they count on a dead path too
            Node::StmtFunction(function) => {
                let outer_class = std::mem::take(&mut self.class);
                let body = function.stmts.as_deref().unwrap_or_default();
                self.callable(
                    function.params.as_deref().unwrap_or_default(),
                    &[],
                    body,
                    Env::default(),
                    Vec::new(),
                );
                self.class = outer_class;
            }
            Node::StmtClass(_) | Node::StmtTrait(_) | Node::StmtEnum(_) | Node::StmtInterface(_) => {
                self.class_like(node)
            }
            _ if self.env.is_none() => {}
            Node::Root(root) => self.statements(root.stmts.iter().flatten()),
            Node::StmtNamespace(namespace) => {
                self.namespace = namespace.name.as_ref().map(name_text).unwrap_or_default();
                self.statements(namespace.stmts.iter().flatten());
            }
            Node::StmtStmtList(list) => self.statements(list.stmts.iter().flatten()),
            Node::StmtDeclare(declare) => self.optional_statement(declare.stmt.as_ref()),
            Node::StmtExpression(statement) => {
                self.optional(statement.expr.as_ref());
                if let Some(expr) = &statement.expr {
                    self.assertion(expr);
                }
            }
            Node::StmtEcho(echo) => {
                for expr in echo.exprs.iter().flatten() {
                    self.expression(expr);
                }
            }
            Node::StmtReturn(statement) => {
                let reachable = self.env.is_some() && !self.aside;
                let returned = self.optional(statement.expr.as_ref());
                if reachable {
                    self.returns.push(returned);
                    if let (Some(exits), Some(env)) = (&mut self.exits, &self.env) {
                        exits.push(env.clone());
                    }
                }
                self.die();
            }
            Node::StmtThrow(statement) => {
                self.optional(statement.expr.as_ref());
                self.die();
            }
            Node::StmtIf(statement) => {
                let mut after = None;
                let mut otherwise = self.branch(statement.cond.as_ref(), statement.stmt.as_ref(), &mut after);
                for else_if in statement.else_if.iter().flatten() {
                    if let Node::StmtElseIf(else_if) = else_if {
                        self.env = otherwise;
                        otherwise = self.branch(else_if.cond.as_ref(), else_if.stmt.as_ref(), &mut after);
                    }
                }
                self.env = otherwise;
                if let Some(Node::StmtElse(r#else)) = &statement.r#else {
                    self.optional_statement(r#else.stmt.as_ref());
                }
                self.env = join(self.env.take(), after);
            }
            Node::StmtWhile(statement) => self.repeat(
                |flow| flow.optional_condition(statement.cond.as_ref()),
                |flow| flow.optional_statement(statement.stmt.as_ref()),
                |_| {},
                BreakOrder::Last,
            ),
            Node::StmtFor(statement) => {
                for expr in statement.init.iter().flatten() {
                    self.expression(expr);
                }
                self.repeat(
                    |flow| {
                        let Some((last, others)) = statement.cond.as_deref().unwrap_or_default().split_last() else {
                            return (flow.env.take(), None);
                        };
                        for expr in others {
                            flow.expression(expr);
                        }
                        flow.condition(last)
                    },
                    |flow| flow.optional_statement(statement.stmt.as_ref()),
                    |flow| {
                        for expr in statement.r#loop.iter().flatten() {
                            flow.expression(expr);
                        }
                    },
                    BreakOrder::Last,
                );
            }
            Node::StmtDo(statement) => self.do_while(statement.stmt.as_ref(), statement.cond.as_ref()),
            Node::StmtForeach(foreach) => self.foreach(foreach),
            Node::StmtSwitch(switch) => {
                self.switch(switch);
            }
            Node::StmtBreak(statement) => self.jump(statement.expr.as_ref(), |jump| &mut jump.breaks),
            Node::StmtContinue(statement) => self.jump(statement.expr.as_ref(), |jump| &mut jump.continues),
            Node::StmtTry(statement) => self.r#try(statement),
            Node::StmtUnset(unset) => {
                for var in unset.vars.iter().flatten() {
                    if let Node::ExprVariable(variable) = var {
                        if let Some(name) = identifier_name(variable.name.as_ref()) {
                            self.write(name, Some(Type::never()));
                        }
                    } else {
                        self.expression(var);
                        if let Some(env) = &mut self.env {
                            env.items.clear();
                        }
                        if let Some(Place::Property(object, property)) = Place::of(var) {
                            self.write_property(object, property, None);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn optional_statement(&mut self, statement: Option<&Node<'a>>) {
        if let Some(statement) = statement {
            self.statement(statement);
        }
    }

    /// Walks the body under its condition, adds its end to after and returns the path the condition rules out.
    fn branch(
        &mut self,
        condition: Option<&Node<'a>>,
        body: Option<&Node<'a>>,
        after: &mut Option<Env<'a>>,
    ) -> Option<Env<'a>> {
        let before = self.env.clone();
        let (taken, otherwise) = self.optional_condition(condition);
        self.env = taken;
        if self.env.is_none() && before.is_some() {
            self.last = before;
            self.unreachable(|flow| flow.optional_statement(body));
        }
        self.optional_statement(body);
        *after = join(self.env.take(), after.take());
        otherwise
    }

    /// Walks a loop until the types at its start settle: the condition, splitting who enters from who leaves, the
    /// body and the step.
    fn repeat(
        &mut self,
        mut condition: impl FnMut(&mut Self) -> (Option<Env<'a>>, Option<Env<'a>>),
        mut body: impl FnMut(&mut Self),
        mut step: impl FnMut(&mut Self),
        break_order: BreakOrder,
    ) {
        let mut start = self.env.take();
        let before = start.clone();
        let mut round = 0;
        loop {
            self.env = start.clone();
            let (enter, leave) = condition(self);
            self.env = enter;
            self.jumps.push(Jump::default());
            body(self);
            let jump = self.jumps.pop().unwrap_or_default();
            self.env = newest_first(self.env.take(), jump.continues);
            if self.env.is_some() {
                step(self);
            }
            let end = self.env.take();
            let next = join(end.clone(), start.clone());
            if next == start {
                let mut breaks = jump.breaks;
                let mut after = breaks.iter().cloned().map(Some).fold(leave, join);
                if break_order == BreakOrder::First {
                    breaks.reverse();
                    breaks.extend(end);
                } else {
                    breaks.splice(0..0, end);
                }
                breaks.extend(before);
                if let Some(after) = &mut after {
                    for (name, value) in &mut after.variables {
                        value.order_by(breaks.iter().filter_map(|env| env.variables.get(name)));
                    }
                    for (place, value) in &mut after.properties {
                        if let Some(value) = value {
                            value.order_by(breaks.iter().filter_map(|env| env.properties.get(place)?.as_ref()));
                        }
                    }
                }
                self.env = after;
                return;
            }
            round += 1;
            start = settle(start, next, round);
        }
    }

    fn do_while(&mut self, body: Option<&Node<'a>>, condition: Option<&Node<'a>>) {
        let mut start = self.env.take();
        let mut round = 0;
        loop {
            self.env = start.clone();
            self.jumps.push(Jump::default());
            self.optional_statement(body);
            let jump = self.jumps.pop().unwrap_or_default();
            self.env = newest_first(self.env.take(), jump.continues);
            let (again, leave) = self.optional_condition(condition);
            let next = join(again, start.clone());
            if next == start {
                self.env = jump.breaks.into_iter().map(Some).fold(leave, join);
                return;
            }
            round += 1;
            start = settle(start, next, round);
        }
    }

    fn foreach(&mut self, foreach: &StmtForeach<'a>) {
        let iterated = self.optional(foreach.expr.as_ref());
        // the keys of an XML element are the names of its children
        let is_element = foreach.expr.as_ref().is_some_and(|expr| self.is_xml_element(expr));
        let items = foreach
            .expr
            .as_ref()
            .and_then(|expr| self.iterated_items(expr))
            .or_else(|| {
                // the array a built-in method returns, by the items of its type
                match iterated.as_ref()?.atoms() {
                    [Atom::Array(Some(items))] => Some(Items::clone(items)),
                    _ => None,
                }
            });
        let (key, value) = items.map_or((None, None), |items| (items.key, items.value));
        let key_type = is_element.then(|| Type::from(Atom::String)).or(key);
        let item = iterated.filter(|known| known.is(&Atom::class("DirectoryIterator")));
        // a reference may be written through
        let item = item.or_else(|| value.filter(|_| foreach.ampersand_tkn.is_none()));
        let documented = foreach
            .expr
            .as_ref()
            .filter(|_| item.is_none() && foreach.ampersand_tkn.is_none())
            .and_then(|expr| self.documented_item(expr))
            .zip(variable_name(foreach.var.as_ref()).filter(|name| self.facts.tracks(name)));
        self.repeat(
            |flow| {
                let leave = flow.env.clone();
                if let Some(key) = &foreach.key {
                    flow.assign(key, key_type.clone(), None);
                }
                if let Some(target) = &foreach.var {
                    // a directory iterator hands out itself
                    flow.assign(target, item.clone(), None);
                }
                if let (Some((documented, name)), Some(env)) = (&documented, &mut flow.env) {
                    env.documented.insert(name, documented.clone());
                }
                (flow.env.take(), leave)
            },
            |flow| flow.optional_statement(foreach.stmt.as_ref()),
            |_| {},
            BreakOrder::First,
        );
    }

    /// Whether a walked expression is an XML element, or an empty array where there is none.
    fn is_xml_element(&self, expr: &Node<'a>) -> bool {
        let is_empty_array =
            |expr: &Node<'a>| matches!(expr, Node::ExprArray(array) if array.items.iter().flatten().next().is_none());
        let either = |left: &Node<'a>, right: &Node<'a>| {
            (self.is_xml_element(left) && (is_empty_array(right) || self.is_xml_element(right)))
                || (is_empty_array(left) && self.is_xml_element(right))
        };
        match expr {
            Node::ExprBrackets(brackets) => brackets.expr.as_ref().is_some_and(|expr| self.is_xml_element(expr)),
            Node::ExprTernary(ternary) => {
                let branches = ternary.if_true.as_ref().zip(ternary.if_false.as_ref());
                branches.is_some_and(|(left, right)| either(left, right))
            }
            Node::ExprBinaryCoalesce(coalesce) => {
                let operands = coalesce.left.as_ref().zip(coalesce.right.as_ref());
                operands.is_some_and(|(left, right)| either(left, right))
            }
            _ => {
                let known = self
                    .types
                    .get(&node_id(expr))
                    .or_else(|| self.declared_calls.get(&node_id(expr)));
                let element = Atom::class("SimpleXMLElement");
                known.map(Type::without_null).is_some_and(|known| {
                    known.is_object() && known.atoms().iter().all(|atom| self.is_instance(atom, &element))
                })
            }
        }
    }

    /// Walks a switch. Returns the path as the first case condition starts, when no case is the default: PHPStan
    /// reads a return or throw just below the switch from there once the cases cover every value.
    fn switch(&mut self, switch: &StmtSwitch<'a>) -> Option<Env<'a>> {
        let subject_type = self.optional(switch.cond.as_ref());
        let start = self.env.clone();
        // the bool values a case compares a bool subject with
        let mut matched_bools = (false, false);
        if let Some(subject) = &switch.cond {
            self.forget_union(subject);
        }
        // `switch (true)` checks each case condition like an `if`
        let on_bool = switch.cond.as_ref().and_then(bool_literal);
        let cases = switch.cases.as_deref().unwrap_or_default();
        let mut unmatched = self.env.take();
        let mut has_default = false;
        self.jumps.push(Jump::default());
        let mut fallthrough = None;
        for case in cases {
            let statements = match case {
                Node::StmtCase(case) => {
                    self.env = unmatched.take();
                    match (&case.cond, on_bool) {
                        (Some(condition), Some(on_bool)) => {
                            let (holds, fails) = self.condition(condition);
                            let (matched, rest) = if on_bool { (holds, fails) } else { (fails, holds) };
                            unmatched = rest;
                            self.env = join(matched, fallthrough.take());
                            self.statements(case.stmts.iter().flatten());
                            fallthrough = self.env.take();
                            continue;
                        }
                        (Some(condition), None) => {
                            match bool_literal(condition) {
                                Some(true) => matched_bools.0 = true,
                                Some(false) => matched_bools.1 = true,
                                None => {}
                            }
                            self.expression(condition);
                            self.forget_unions_in(condition);
                        }
                        (None, _) => {}
                    }
                    unmatched = self.env.take();
                    &case.stmts
                }
                Node::StmtDefault(case) => {
                    has_default = true;
                    &case.stmts
                }
                _ => continue,
            };
            self.env = join(unmatched.clone(), fallthrough);
            self.statements(statements.iter().flatten());
            fallthrough = self.env.take();
        }
        let jump = self.jumps.pop().unwrap_or_default();
        let mut ends = jump.breaks;
        ends.extend(jump.continues);
        ends.extend(fallthrough);
        self.env = newest_first(None, ends);
        if has_default {
            return None;
        }
        let covered = subject_type.is_some_and(|subject| {
            subject.is_bool()
                && subject.atoms().iter().all(|atom| match atom {
                    Atom::True => matched_bools.0,
                    _ => matched_bools.1,
                })
        });
        if !covered {
            self.env = join(unmatched, self.env.take());
        }
        start.filter(|_| !cases.is_empty())
    }

    fn jump(&mut self, levels: Option<&Node<'a>>, side: for<'j> fn(&'j mut Jump<'a>) -> &'j mut Vec<Env<'a>>) {
        let levels = match levels {
            Some(Node::ScalarLnumber(number)) => text(number.value).parse().unwrap_or(1),
            _ => 1_usize,
        };
        let env = self.env.take();
        self.last = env.clone().or(self.last.take());
        if let Some(index) = self.jumps.len().checked_sub(levels.max(1))
            && let Some(jump) = self.jumps.get_mut(index)
        {
            side(jump).extend(env);
        }
    }

    fn r#try(&mut self, statement: &StmtTry<'a>) {
        self.tries.push(self.env.clone().unwrap_or_default());
        self.statements(statement.stmts.iter().flatten());
        let mut after = self.env.take();
        let thrown = self.tries.last().cloned();
        for catch in statement.catches.iter().flatten() {
            let Node::StmtCatch(catch) = catch else {
                continue;
            };
            self.env = thrown.clone();
            if let Some(Node::ExprVariable(variable)) = &catch.var
                && let Some(name) = identifier_name(variable.name.as_ref())
            {
                let types = catch.types.iter().flatten();
                let caught: Option<Type> = types.map(|name| Some(Atom::class(resolved_name(name)?))).collect();
                if let Some(target) = &catch.var {
                    self.record_bound(target, caught.clone());
                }
                self.write(name, caught);
            }
            self.statements(catch.stmts.iter().flatten());
            after = join(self.env.take(), after);
        }
        let thrown = self.tries.pop();
        self.env = after;
        // the variables a finally touches are untracked, so it changes no type after it
        if let Some(Node::StmtFinally(finally)) = &statement.finally {
            let after = self.env.take();
            self.env = thrown;
            self.statements(finally.stmts.iter().flatten());
            let completes = self.env.take().is_some();
            self.env = after.filter(|_| completes);
        }
    }

    pub(super) fn class_like(&mut self, node: &Node<'a>) {
        let (statements, parent, is_trait) = match node {
            Node::StmtClass(class) => (&class.stmts, class.extends.as_ref(), false),
            Node::StmtEnum(declaration) => (&declaration.stmts, None, false),
            Node::StmtInterface(declaration) => (&declaration.stmts, None, false),
            Node::StmtTrait(declaration) => (&declaration.stmts, None, true),
            _ => return,
        };
        let name = if is_trait { None } else { resolved_name(node) };
        let mut class = ClassScope {
            name: name.unwrap_or_default().trim_start_matches('\\').to_string(),
            parent: parent.and_then(resolved_name).unwrap_or_default().to_string(),
            ..ClassScope::default()
        };
        let mut properties = HashMap::new();
        let mut plain = HashSet::new();
        let mut readonly = HashSet::new();
        for statement in statements.iter().flatten() {
            match statement {
                Node::StmtPropertyList(list) => {
                    for property in list.props.iter().flatten() {
                        if let Node::StmtProperty(property) = property {
                            declare_property(&mut properties, &class, property.var.as_ref(), list.r#type.as_ref());
                            let name = property_name(property.var.as_ref());
                            let modifiers = list.modifiers.as_deref();
                            if list.hooks.is_none() && !has_modifier_in(modifiers, "static") {
                                plain.extend(name.clone());
                            }
                            if has_modifier_in(modifiers, "readonly") {
                                readonly.extend(name);
                            }
                        }
                    }
                }
                Node::StmtClassMethod(method) => {
                    for parameter in method.params.iter().flatten() {
                        if let Node::Parameter(parameter) = parameter
                            && parameter.modifiers.is_some()
                        {
                            let declared = parameter.r#type.as_ref();
                            declare_property(&mut properties, &class, parameter.var.as_ref(), declared);
                            let name = property_name(parameter.var.as_ref());
                            if parameter.hooks.is_none() {
                                plain.extend(name.clone());
                            }
                            if has_modifier_in(parameter.modifiers.as_deref(), "readonly") {
                                readonly.extend(name);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        class.properties = Rc::new(properties);
        class.plain_properties = Rc::new(plain);
        class.readonly_properties = Rc::new(readonly);
        let outer_class = std::mem::replace(&mut self.class, class);
        for statement in statements.iter().flatten() {
            if let Node::StmtClassConstList(list) = statement {
                self.declare_constants(list);
            }
        }
        for statement in statements.iter().flatten() {
            if let Node::StmtPropertyList(list) = statement {
                self.class.has_this = true;
                self.hooks(list.hooks.as_deref(), list.r#type.as_ref());
            }
            if let Node::StmtClassMethod(method) = statement {
                let modifiers = method.modifiers.iter().flatten();
                self.class.has_this = !modifiers
                    .filter_map(|modifier| identifier_name(Some(modifier)))
                    .any(|modifier| modifier.eq_ignore_ascii_case("static"));
                let parameters = method.params.as_deref().unwrap_or_default();
                let body = match &method.stmt {
                    Some(Node::StmtStmtList(body)) => body.stmts.as_deref().unwrap_or_default(),
                    _ => &[],
                };
                let documented = self.documented_parameters(method.name.as_ref(), parameters);
                self.callable(parameters, &[], body, Env::default(), documented);
                for parameter in parameters {
                    if let Node::Parameter(parameter) = parameter {
                        self.class.has_this = true;
                        self.hooks(parameter.hooks.as_deref(), parameter.r#type.as_ref());
                    }
                }
            }
        }
        self.class = outer_class;
    }

    /// Walks the hooks of a property. An assignment in one may go through the hook, so they only get bounds.
    fn hooks(&mut self, hooks: Option<&[Node<'a>]>, property_type: Option<&Node<'a>>) {
        for hook in hooks.unwrap_or_default() {
            let Node::PropertyHook(hook) = hook else {
                continue;
            };
            let outer_aside = std::mem::replace(&mut self.aside, true);
            let parameters = hook.params.as_deref().unwrap_or_default();
            let mut env = Env::default();
            if parameters.is_empty() {
                env.set("$value", declared_type(property_type, &self.class));
            }
            self.declare_parameters(parameters, &mut env);
            let nodes = || parameters.iter().chain(&hook.expr).chain(&hook.stmt);
            let facts = Facts::collect(nodes());
            self.function(facts, env, |flow| {
                flow.optional(hook.expr.as_ref());
                flow.optional_statement(hook.stmt.as_ref());
            });
            self.aside = outer_aside;
        }
    }

    /// Types the constants by their value, as PHPStan reads `self::NAME` even when a type is declared.
    fn declare_constants(&mut self, list: &StmtClassConstList<'a>) {
        for constant in list.consts.iter().flatten() {
            let Node::StmtConstant(constant) = constant else {
                continue;
            };
            if let Some(value) = self.optional(constant.expr.as_ref())
                && let Some(name) = identifier_name(constant.name.as_ref())
            {
                self.class.constants.insert(name.to_string(), value);
                let holds_text = |expr| is_non_numeric_string(expr) || self.non_numeric.contains(&node_id(expr));
                if constant.expr.as_ref().is_some_and(holds_text) {
                    self.class.non_numeric_constants.insert(name.to_string());
                }
                if let Some(built) = constant.expr.as_ref().and_then(|expr| self.built_array(expr)) {
                    self.class.constant_arrays.insert(name.to_string(), built);
                }
            }
        }
    }

    /// Walks the body of a function, method or closure with its parameters typed as declared. Any other local but
    /// the used ones starts undefined, so a path that never writes it adds nothing where paths meet.
    pub(super) fn callable(
        &mut self,
        parameters: &[Node<'a>],
        uses: &[Node<'a>],
        body: &[Node<'a>],
        mut env: Env<'a>,
        documented: Vec<(&'a str, Type)>,
    ) -> Option<Type> {
        self.declare_parameters(parameters, &mut env);
        env.documented.extend(documented);
        let facts = Facts::collect(parameters.iter().chain(body));
        let bound = Facts::collect(parameters.iter().chain(uses));
        env.variables
            .extend(facts.undefined(&bound).map(|name| (name, Type::never())));
        self.function(facts, env, |flow| flow.statements(body))
    }

    /// The types PHPStan reads the parameters of a method of the class as by its `@param`, where they fit the
    /// declared ones. A parameter without one takes that of the parameter at its position in the nearest ancestor
    /// method documenting it, as PHPStan's phpdoc inheritance does.
    fn documented_parameters(&self, method: Option<&Node<'a>>, parameters: &[Node<'a>]) -> Vec<(&'a str, Type)> {
        let Some((signatures, method_name)) = self
            .signatures
            .zip(identifier_name(method))
            .filter(|_| !self.class.name.is_empty())
        else {
            return Vec::new();
        };
        let Some(declared) = signatures.declared_method(&self.class.name, method_name) else {
            return Vec::new();
        };
        let mut ancestors = None;
        let mut documented = Vec::new();
        for (position, parameter) in parameters.iter().enumerate() {
            let Node::Parameter(parameter) = parameter else {
                continue;
            };
            let Some(Node::ExprVariable(variable)) = &parameter.var else {
                continue;
            };
            let Some(name) = identifier_name(variable.name.as_ref()) else {
                continue;
            };
            let own = declared
                .params
                .iter()
                .find(|known| known.name == name.trim_start_matches('$'))
                .filter(|known| !known.flow_doc_type.is_empty());
            let doc_type = match own {
                Some(known) => Some(known.flow_doc_type.as_str()),
                None => ancestors
                    .get_or_insert_with(|| signatures.ancestor_methods(&self.class.name, method_name).0)
                    .iter()
                    .find_map(|ancestor| {
                        let known = ancestor.method.params.get(position)?;
                        (!known.flow_doc_type.is_empty()).then_some(known.flow_doc_type.as_str())
                    }),
            };
            let Some(doc) = doc_type.and_then(Type::parse) else {
                continue;
            };
            if parameter.variadic_tkn.is_some() || parameter.ampersand_tkn.is_some() {
                continue;
            }
            let fits = match declared_type(parameter.r#type.as_ref(), &self.class) {
                Some(native) => doc.is_subtype_of(&native),
                None => parameter.r#type.is_none(),
            };
            if fits {
                documented.push((name, doc));
            }
        }
        documented
    }

    pub(super) fn declare_parameters(&mut self, parameters: &[Node<'a>], env: &mut Env<'a>) {
        for node in parameters {
            let Node::Parameter(parameter) = node else {
                continue;
            };
            let Some(Node::ExprVariable(variable)) = &parameter.var else {
                continue;
            };
            let Some(name) = identifier_name(variable.name.as_ref()) else {
                continue;
            };
            let mut declared = declared_type(parameter.r#type.as_ref(), &self.class);
            let is_matches = self.matches_parameter.take_if(|id| *id == node_id(node)).is_some();
            if is_matches
                && parameter.ampersand_tkn.is_none()
                && parameter.default_value.is_none()
                && declared.as_ref().is_none_or(|declared| *declared == Atom::ARRAY.into())
            {
                declared = Type::parse("array<string>");
            }
            if parameter.default_value.as_ref().is_some_and(is_null) {
                declared = declared.map(|declared| declared.union(&Atom::Null.into()));
            }
            if parameter.variadic_tkn.is_some() {
                // PHPStan reads the items as declared, keyed by the names of named arguments too
                if let Some(item) = declared.take() {
                    let items = Items {
                        key: Type::parse("int|string"),
                        value: Some(item),
                        non_empty: false,
                    };
                    env.documented.insert(name, Atom::Array(Some(Rc::new(items))).into());
                }
                declared = Some(Atom::ARRAY.into());
            }
            if declared.is_none()
                && parameter.r#type.is_none()
                && parameter.ampersand_tkn.is_none()
                && let Some(documented) = self.callback_parameters.get(&node_id(node))
            {
                env.documented.insert(name, documented.clone());
            }
            env.maybe_undefined.remove(name);
            if let Some(target) = &parameter.var {
                self.record_bound(target, declared.clone());
            }
            env.set(name, declared);
        }
    }
}

/// Whether a declaration counts wherever it stands.
fn is_hoisted(statement: &Node<'_>) -> bool {
    matches!(
        statement,
        Node::StmtFunction(_) | Node::StmtClass(_) | Node::StmtTrait(_) | Node::StmtEnum(_) | Node::StmtInterface(_)
    )
}

/// Where PHPStan puts the types a `break` leaves a loop with, around those at the end of the body.
#[derive(Clone, Copy, PartialEq)]
enum BreakOrder {
    First,
    Last,
}

/// Merges paths into one, each before those that came earlier.
fn newest_first<'a>(first: Option<Env<'a>>, paths: Vec<Env<'a>>) -> Option<Env<'a>> {
    paths.into_iter().fold(first, |merged, path| join(Some(path), merged))
}

/// The start of the next round. A variable that keeps changing is given up, so the loop surely settles.
fn settle<'a>(start: Option<Env<'a>>, next: Option<Env<'a>>, round: usize) -> Option<Env<'a>> {
    if round < MAX_LOOP_ROUNDS {
        return next;
    }
    let start = start?;
    let mut next = next?;
    next.variables
        .retain(|name, value| start.variables.get(name) == Some(value));
    next.bounds.retain(|name, value| start.bounds.get(name) == Some(value));
    next.documented
        .retain(|name, value| start.documented.get(name) == Some(value));
    for (place, value) in &mut next.properties {
        if start.properties.get(place) != Some(value) {
            *value = None;
        }
    }
    Some(next)
}

fn declare_property(
    properties: &mut HashMap<String, Type>,
    class: &ClassScope,
    variable: Option<&Node<'_>>,
    declared: Option<&Node<'_>>,
) {
    if let Some(name) = property_name(variable)
        && let Some(declared) = declared_type(declared, class)
    {
        properties.insert(name, declared);
    }
}

fn property_name(variable: Option<&Node<'_>>) -> Option<String> {
    let Some(Node::ExprVariable(variable)) = variable else {
        return None;
    };
    Some(
        identifier_name(variable.name.as_ref())?
            .trim_start_matches('$')
            .to_string(),
    )
}

pub(super) fn declared_type(node: Option<&Node<'_>>, class: &ClassScope) -> Option<Type> {
    let (node, nullable) = match node? {
        Node::Nullable(nullable) => (nullable.expr.as_ref()?, true),
        node => (node, false),
    };
    let own_class = match resolved_name(node) {
        Some(name) if name.eq_ignore_ascii_case("self") => Some(&class.name),
        Some(name) if name.eq_ignore_ascii_case("parent") => Some(&class.parent),
        _ => None,
    };
    if let Some(name) = own_class {
        let own: Type = (!name.is_empty()).then(|| Atom::class(name))?.into();
        return Some(if nullable { own.union(&Atom::Null.into()) } else { own });
    }
    let declared = Type::parse(&type_of(Some(node)).source)?;
    Some(if nullable {
        declared.union(&Atom::Null.into())
    } else {
        declared
    })
}

pub(super) fn is_null(expr: &Node<'_>) -> bool {
    crate::funccall::is_constant(expr, "null")
}

pub(super) fn bool_literal(expr: &Node<'_>) -> Option<bool> {
    if boolexpr::is_true(expr) {
        Some(true)
    } else if boolexpr::is_false(expr) {
        Some(false)
    } else {
        None
    }
}
