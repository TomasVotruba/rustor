//! Adds a return type to a closure whose every return yields a value of one
//! type its syntax fixes: a literal, a cast, `+`, `-`, `*` or `%` over numbers
//! or untyped parameters, a bool expression, a native function call by the
//! return type PHPStan knows, a returned closure, a concatenation, `new` of a
//! named class, printed fully qualified, `new self`/`new parent` (and `new static` on PHP 8.0+)
//! inside a class-like, a scalar typed parameter the body never writes, a
//! local variable by its last `=` or `.=` statement in a block enclosing the
//! read, a ternary whose branches share a type, a
//! `$this->name` read of a natively typed property in a closure bound to the
//! class, an array variable, a call to a static method of a named class the
//! project declares with a scalar, class or `self` return type, or on PHP 8.0+
//! a method of a known native class called on a local assigned a `new` of it.
//! Inside a PHPUnit test case, a variable `assertInstanceOf(Foo::class,
//! $value)` checks before every return is typed `Foo`. Otherwise the returns
//! are typed as the arrow function rule types its expression - typed
//! parameters, a local assigned a `new` once, method calls by their declared
//! return types, `null`, a property of a variable a ternary narrows with
//! instanceof - joined in the order they appear, as Rector does;
//! never `mixed`. Every path must return. Requires PHP 7.0+; the `object` type
//! needs 7.2+.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use php_parser::ast::{ExprClosure, ExprMethodCall, ExprNew, ExprPropertyFetch, ExprStaticCall, Node, StmtReturn};
use php_parser::position::Position;
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classsignature::Collector;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::arraydoc::class_name;
use rustor_base::rule::internal::arrayvariable;
use rustor_base::rule::internal::boolexpr;
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::methodreturn;
use rustor_base::rule::internal::nativefunction;
use rustor_base::rule::internal::nodeutil::{has_modifier, has_return_annotation, identifier_name, text};
use rustor_base::rule::internal::nodewalk::{comment_text, inspect, inspect_mut};
use rustor_base::rule::internal::nullargument;
use rustor_base::rule::internal::variablescope::has_hidden_access;

use crate::add_arrow_function_return_type::{
    Captured, Members, Php, Scope, TypeResolver, arrow_function_scopes, captured_variables, cast_to_std_class,
    flow_captured, flow_returns, function_call_type, merge_captured, object_parameter_types, parameter_types, render,
    untyped_parameters,
};

/// Types closures returning one syntax-fixed type.
#[derive(Default)]
pub struct AddClosureReturnType {
    php_version: Option<Version>,
    collector: Option<Arc<Collector>>,
}

impl AddClosureReturnType {
    /// Also reads the return types of static methods declared in other files.
    pub fn with_collector(php_version: Option<Version>, collector: Option<Arc<Collector>>) -> Self {
        AddClosureReturnType { php_version, collector }
    }

    fn allows(&self, major: u64, minor: u64) -> bool {
        self.php_version
            .is_none_or(|version| !version.less(&Version::new(major, minor)))
    }
}

/// The declared type of each property a closure bound to the class may read
/// through `$this`, qualified; None for a type no closure may declare.
type PropertyTypes = HashMap<String, Option<String>>;

/// What the closures of a file know of their surroundings, by address.
#[derive(Default)]
struct ClosureScopes {
    in_class_like: HashSet<usize>,
    this_properties: HashMap<usize, Rc<PropertyTypes>>,
    in_test_case: HashSet<usize>,
}

fn closure_address(closure: &ExprClosure<'_>) -> usize {
    std::ptr::from_ref(closure) as usize
}

impl Rule for AddClosureReturnType {
    fn name(&self) -> &'static str {
        "add-closure-return-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if !self.allows(7, 0) {
            return false;
        }
        let object_allowed = self.allows(7, 2);
        let static_allowed = self.allows(8, 0);
        let scopes = closure_scopes(root);
        let class_scopes = arrow_function_scopes(root);
        let no_scope = Scope::default();
        let php = Php {
            php80: static_allowed,
            php81: self.allows(8, 1),
            php82: self.allows(8, 2),
        };
        let captured = merge_captured(
            captured_variables(root),
            flow_captured(root, php, self.collector.as_deref()),
        );
        let no_properties = PropertyTypes::new();
        let mut changed = false;

        inspect_mut(root, &mut |node| {
            let Node::ExprClosure(closure) = node else {
                return true;
            };
            if closure.return_type.is_some() || closure.ampersand_tkn.is_some() {
                return true;
            }
            if has_return_annotation(closure.static_tkn) || has_return_annotation(closure.function_tkn) {
                return true;
            }
            let address = closure_address(closure);
            let statements = closure.stmts.as_deref().unwrap_or_default();
            if statements.iter().any(methodreturn::contains_yield) {
                return true;
            }
            let returns: Vec<_> = statements.iter().flat_map(methodreturn::collect_returns).collect();
            if returns.is_empty() || !statements.last().is_some_and(methodreturn::always_returns) {
                return true;
            }
            let relative_allowed = scopes.in_class_like.contains(&address);
            let mut parameter_types = methodreturn::scalar_parameter_types(closure.params.as_deref());
            narrow_null_guarded(&mut parameter_types, statements, false);
            let classifier = ReturnClassifier {
                parameter_types,
                untyped_parameters: untyped_parameters(closure.params.as_deref().unwrap_or_default(), &|name| {
                    statements
                        .iter()
                        .any(|statement| methodreturn::is_written(statement, name))
                }),
                hidden_access: statements.iter().any(has_hidden_access) || statements.iter().any(contains_goto),
                references: reference_names(closure),
                statements,
                relative_allowed,
                this_properties: scopes
                    .this_properties
                    .get(&address)
                    .map_or(&no_properties, |properties| &**properties),
                static_allowed,
                collector: self.collector.as_deref(),
                native_methods: static_allowed,
            };
            let type_name = classifier
                .resolve_returns(&returns)
                .or_else(|| arrayvariable::resolve_return_type_in(&returns, statements))
                .or_else(|| {
                    scopes
                        .in_test_case
                        .contains(&address)
                        .then(|| asserted_instance_type(closure, &returns))
                        .flatten()
                })
                .or_else(|| {
                    let scope = class_scopes.get(&address).unwrap_or(&no_scope);
                    resolved_type(
                        closure,
                        &returns,
                        scope,
                        captured.get(&address),
                        relative_allowed,
                        php,
                        self.collector.as_deref(),
                    )
                })
                .or_else(|| {
                    // a jump breaks the order the statements run in
                    if statements.iter().any(contains_goto) {
                        return None;
                    }
                    let scope = class_scopes.get(&address).unwrap_or(&no_scope);
                    let resolver = closure_resolver(
                        closure,
                        &|_| false,
                        scope,
                        captured.get(&address),
                        relative_allowed,
                        php,
                        self.collector.as_deref(),
                    );
                    let members = flow_returns(
                        &resolver,
                        statements,
                        &by_reference_uses(closure),
                        scopes.in_test_case.contains(&address),
                    )?;
                    declaration(&members, &returns, php)
                });
            let Some(type_name) = type_name else {
                return true;
            };
            if type_name == "object" && !object_allowed {
                return true;
            }
            closure.return_type = Some(methodreturn::type_identifier(context.arena, &type_name));
            changed = true;
            true
        });
        changed
    }
}

/// Types a closure's returned expressions, knowing its scalar parameters and
/// whether it sits in a class-like, where `self`, `parent` and `static` name a
/// class.
struct ReturnClassifier<'t, 'a> {
    parameter_types: HashMap<String, String>,
    /// Untyped parameters the body never writes, of PHPStan's native type mixed.
    untyped_parameters: HashSet<String>,
    /// Whether the body may reach variables unseen, like `$$name` or
    /// extract(), or jump with goto.
    hidden_access: bool,
    /// Parameters and uses bound by reference, named with their `$`.
    references: HashSet<String>,
    statements: &'t [Node<'a>],
    relative_allowed: bool,
    this_properties: &'t PropertyTypes,
    static_allowed: bool,
    collector: Option<&'t Collector>,
    /// Allows native class methods, whose PHP 8.0+ signatures are known.
    native_methods: bool,
}

impl ReturnClassifier<'_, '_> {
    /// The one type every return yields.
    fn resolve_returns(&self, returns: &[&StmtReturn<'_>]) -> Option<String> {
        let mut type_name: Option<String> = None;
        for return_node in returns {
            let return_type = self.classify(return_node.expr.as_ref()?)?;
            if type_name.as_ref().is_some_and(|type_name| *type_name != return_type) {
                return None;
            }
            type_name = Some(return_type);
        }
        type_name
    }

    fn classify(&self, expr: &Node<'_>) -> Option<String> {
        if let Node::ExprNew(node) = expr {
            return self.new_class(node);
        }
        // PHPStan casts what is not an object to stdClass; anything else the resolver types
        if let Node::ExprCastObject(cast) = expr {
            return cast_to_std_class(cast.expr.as_ref()?).then(|| "\\stdClass".to_string());
        }
        if let Some(type_name) = methodreturn::expression_type(expr) {
            return Some(type_name.to_string());
        }
        match expr {
            Node::ExprVariable(variable) => {
                let name = identifier_name(variable.name.as_ref())?;
                if let Some(type_name) = self.parameter_types.get(name)
                    && !self.is_written(name)
                {
                    return Some(type_name.clone());
                }
                return self.local_type(name, expr.position()?);
            }
            // the short `?:` yields its condition, whose type is not known
            Node::ExprTernary(node) => {
                let if_true = self.classify(node.if_true.as_ref()?)?;
                return (self.classify(node.if_false.as_ref()?)? == if_true).then_some(if_true);
            }
            _ => {}
        }
        if boolexpr::is_bool(expr) {
            return Some("bool".to_string());
        }
        match expr {
            Node::ExprPropertyFetch(fetch) => self.this_property_type(fetch),
            Node::ExprStaticCall(call) => self.static_call_type(call),
            Node::ExprMethodCall(call) if self.native_methods => self.native_method_call_type(call),
            Node::ExprMethodCall(_) => None,
            Node::ExprFunctionCall(_) => self.function_call_type(expr),
            Node::ExprClosure(_) | Node::ExprArrowFunction(_) => Some("\\Closure".to_string()),
            Node::ExprUnaryMinus(node) => self.number_type(node.expr.as_ref()?),
            Node::ExprUnaryPlus(node) => self.number_type(node.expr.as_ref()?),
            Node::ExprBrackets(node) => self.classify(node.expr.as_ref()?),
            Node::ExprBinaryPlus(node) => {
                let (left, right) = (node.left.as_ref()?, node.right.as_ref()?);
                if self.is_mixed(left) && self.is_mixed(right) {
                    // two arrays add up to an array
                    return self.static_allowed.then(|| "float|int|array".to_string());
                }
                self.arithmetic_type(left, right)
            }
            Node::ExprBinaryMinus(node) => self.arithmetic_type(node.left.as_ref()?, node.right.as_ref()?),
            Node::ExprBinaryMul(node) => self.arithmetic_type(node.left.as_ref()?, node.right.as_ref()?),
            Node::ExprBinaryMod(node) => {
                let is_operand = |operand: &Node<'_>| {
                    self.is_mixed(operand) || matches!(self.classify(operand).as_deref(), Some("int" | "float"))
                };
                (is_operand(node.left.as_ref()?) && is_operand(node.right.as_ref()?)).then(|| "int".to_string())
            }
            _ => None,
        }
    }

    /// An untyped parameter, or a key fetch on one, typed mixed.
    fn is_mixed(&self, expr: &Node<'_>) -> bool {
        match expr {
            Node::ExprVariable(variable) => {
                identifier_name(variable.name.as_ref()).is_some_and(|name| self.untyped_parameters.contains(name))
            }
            Node::ExprArrayDimFetch(fetch) => {
                fetch.dim.is_some() && fetch.var.as_ref().is_some_and(|var| self.is_mixed(var))
            }
            Node::ExprBrackets(node) => node.expr.as_ref().is_some_and(|inner| self.is_mixed(inner)),
            _ => false,
        }
    }

    /// Types a local variable read at target from the last statement that
    /// assigns it, `$name = value;` or `$name .= value;`, in a statement list
    /// enclosing the read, so it runs on every path there. Every write after it
    /// must give the same type, and nothing may bind the variable by reference,
    /// pass it to a call that might take it so, or give it a `@var` tag.
    fn local_type(&self, name: &str, target: Position) -> Option<String> {
        if name == "$this" || self.hidden_access || self.references.contains(name) || self.passed_as_argument(name) {
            return None;
        }
        // PHPStan reads a `@var` tag over the assignment instead
        if self.statements.iter().any(|statement| {
            let comments = comment_text(statement);
            comments.contains("@var") && comments.contains(name)
        }) {
            return None;
        }
        let mut writes: Vec<(i32, Option<&Node<'_>>)> = Vec::new();
        for statement in self.statements {
            inspect(statement, &mut |node| {
                match node {
                    Node::ExprAssign(assign) if is_variable_named(assign.var.as_ref(), name) => {
                        if let (Some(position), Some(value)) = (assign.position, assign.expr.as_ref()) {
                            writes.push((position.start_pos, Some(value)));
                        }
                    }
                    Node::ExprAssignConcat(assign) if is_variable_named(assign.var.as_ref(), name) => {
                        if let Some(position) = assign.position {
                            writes.push((position.start_pos, None));
                        }
                    }
                    _ => {}
                }
                true
            });
        }
        let write_count: usize = self
            .statements
            .iter()
            .map(|statement| methodreturn::body_write_count(statement, name))
            .sum();
        if writes.len() != write_count {
            return None;
        }

        // `.=` always yields a string
        let type_of = |value: Option<&Node<'_>>| match value {
            Some(value) => self.classify(value),
            None => Some("string".to_string()),
        };
        let (start, value) = last_assignment(self.statements, name, target)?;
        let type_name = type_of(value)?;
        for (position, value) in writes {
            if position > start && type_of(value)? != type_name {
                return None;
            }
        }
        Some(type_name)
    }

    fn passed_as_argument(&self, name: &str) -> bool {
        let mut passed = false;
        for statement in self.statements {
            inspect(statement, &mut |node| {
                if let Node::Argument(argument) = node {
                    passed |= is_variable_named(argument.expr.as_ref(), name);
                }
                !passed
            });
        }
        passed
    }

    fn is_written(&self, name: &str) -> bool {
        self.statements
            .iter()
            .any(|statement| methodreturn::is_written(statement, name))
    }

    /// Types a `$this->name` read of a property the class declares with a
    /// native type.
    fn this_property_type(&self, fetch: &ExprPropertyFetch<'_>) -> Option<String> {
        if variable_name(fetch.var.as_ref()) != Some("this") {
            return None;
        }
        let name = identifier_name(fetch.prop.as_ref())?;
        self.this_properties.get(name)?.clone()
    }

    /// Types a call to a native function by the return type PHPStan knows for
    /// it; a union needs PHP 8.0+.
    fn function_call_type(&self, expr: &Node<'_>) -> Option<String> {
        // PHPStan narrows these by their arguments
        if funccall::named(expr, "version_compare", 3).is_some() {
            return Some("bool".to_string());
        }
        if let Some(call) = funccall::named(expr, "var_export", 2)
            && let Some(Node::Argument(argument)) = call.args.as_deref().unwrap_or_default().get(1)
            && argument.expr.as_ref().is_some_and(boolexpr::is_true)
        {
            return Some("string".to_string());
        }
        let members = function_call_type(expr)?;
        if members.len() != 1 {
            return None;
        }
        let member = members.iter().next()?.clone();
        // PHPStan types json_decode() of a constant string by its value
        if member == "mixed" || (member.contains('|') && !self.static_allowed) {
            return None;
        }
        Some(member)
    }

    /// Types `-1` or `+1.5` as the number it negates or keeps.
    fn number_type(&self, expr: &Node<'_>) -> Option<String> {
        self.classify(expr)
            .filter(|type_name| type_name == "int" || type_name == "float")
    }

    /// Types `+`, `-` or `*` over two numbers: float when either side is one.
    /// With a mixed side PHPStan types it `int|float`.
    fn arithmetic_type(&self, left: &Node<'_>, right: &Node<'_>) -> Option<String> {
        let left_type = self.classify(left);
        let right_type = self.classify(right);
        let is_number = |type_name: &Option<String>| matches!(type_name.as_deref(), Some("int" | "float"));
        let (left_mixed, right_mixed) = (self.is_mixed(left), self.is_mixed(right));
        if (left_mixed || right_mixed)
            && (left_mixed || is_number(&left_type))
            && (right_mixed || is_number(&right_type))
        {
            return self.static_allowed.then(|| "int|float".to_string());
        }
        if !is_number(&left_type) || !is_number(&right_type) {
            return None;
        }
        if left_type.as_deref() == Some("float") || right_type.as_deref() == Some("float") {
            return Some("float".to_string());
        }
        Some("int".to_string())
    }

    /// Types a call to a method of a known native class on a local the body
    /// assigns a `new` of that class once, at its top level, and otherwise only
    /// calls methods on.
    fn native_method_call_type(&self, call: &ExprMethodCall<'_>) -> Option<String> {
        let Some(Node::ExprVariable(variable)) = &call.var else {
            return None;
        };
        let name = identifier_name(variable.name.as_ref())?;
        let method_name = identifier_name(call.method.as_ref())?;
        if self.parameter_types.contains_key(name) {
            return None;
        }
        let created = single_new_local(self.statements, name, call.position?)?;
        let class = created.class.as_ref()?;
        if !matches!(class, Node::Name(_) | Node::NameFullyQualified(_)) {
            return None;
        }
        nativefunction::method_return_type(resolved_name(class)?, method_name).map(str::to_string)
    }

    /// Reads the return type a project static method declares, for a call
    /// naming its class outright: a scalar or array, a single class, or `self`
    /// and `static`, which name the called class when it declares the method.
    fn static_call_type(&self, call: &ExprStaticCall<'_>) -> Option<String> {
        let collector = self.collector?;
        let class = call.class.as_ref()?;
        if !matches!(class, Node::Name(_) | Node::NameFullyQualified(_)) {
            return None;
        }
        let class_name = format!("\\{}", resolved_name(class)?.trim_start_matches('\\'));
        let method_name = identifier_name(call.call.as_ref())?;
        if ["\\self", "\\static", "\\parent"].contains(&class_name.to_lowercase().as_str()) {
            return None;
        }
        let method = collector.declared_method(&class_name, method_name)?;
        if !method.is_static {
            return None;
        }
        let return_type = &method.return_type;
        if method.returns_self || return_type.text.eq_ignore_ascii_case("static") {
            if collector
                .parent_method(&class_name, method_name)
                .is_some_and(|inherited| std::ptr::eq(inherited, method))
            {
                return None;
            }
            return Some(class_name);
        }
        let lowered = return_type.source.to_lowercase();
        if ["int", "float", "string", "bool", "array"].contains(&lowered.as_str()) {
            return Some(lowered);
        }
        if return_type.source.starts_with('\\') && !return_type.source.contains(['|', '&', '?', '(', ')']) {
            return Some(return_type.source.clone());
        }
        None
    }

    /// Resolves `new Foo()` to the class fully qualified, as Rector prints it,
    /// and `new self`, `new parent` or `new static` to that keyword.
    fn new_class(&self, node: &ExprNew<'_>) -> Option<String> {
        let class = node.class.as_ref()?;
        if !matches!(class, Node::Name(_) | Node::NameFullyQualified(_)) {
            return self.class_relative_new(node);
        }
        class_name(class).or_else(|| self.class_relative_new(node))
    }

    /// Resolves `new self`/`new parent`, and `new static` where the version
    /// allows the type, to that keyword. Outside a class-like the keywords
    /// name no class.
    fn class_relative_new(&self, node: &ExprNew<'_>) -> Option<String> {
        if !self.relative_allowed {
            return None;
        }
        match node.class.as_ref()? {
            // `new static` parses as an identifier
            Node::Identifier(class) => {
                (self.static_allowed && text(class.value).eq_ignore_ascii_case("static")).then(|| "static".to_string())
            }
            class @ Node::Name(_) => {
                let lowered = methodreturn::type_text(class)?.to_lowercase();
                ["self", "parent"].contains(&lowered.as_str()).then_some(lowered)
            }
            _ => None,
        }
    }
}

/// The start and assigned value, none for `.=`, of the last assignment
/// statement before target in a statement list enclosing it.
fn last_assignment<'t, 'a>(body: &'t [Node<'a>], name: &str, target: Position) -> Option<(i32, Option<&'t Node<'a>>)> {
    let mut found: Option<(i32, Option<&'t Node<'a>>)> = None;
    let mut scan = |statements: &'t [Node<'a>]| {
        let encloses = statements.iter().any(|statement| {
            statement
                .position()
                .is_some_and(|position| position.start_pos <= target.start_pos && target.end_pos <= position.end_pos)
        });
        if !encloses {
            return;
        }
        for statement in statements {
            let Some(position) = statement.position() else {
                continue;
            };
            if position.end_pos > target.start_pos {
                break;
            }
            let Node::StmtExpression(expression) = statement else {
                continue;
            };
            let assigned = match &expression.expr {
                Some(Node::ExprAssign(assign)) if is_variable_named(assign.var.as_ref(), name) => {
                    assign.expr.as_ref().map(Some)
                }
                Some(Node::ExprAssignConcat(assign)) if is_variable_named(assign.var.as_ref(), name) => Some(None),
                _ => None,
            };
            if let Some(value) = assigned
                && found.is_none_or(|(start, _)| start < position.start_pos)
            {
                found = Some((position.start_pos, value));
            }
        }
    };
    scan(body);
    for statement in body {
        inspect(statement, &mut |node| {
            let statements = match node {
                Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => {
                    return false;
                }
                Node::StmtStmtList(node) => node.stmts.as_deref(),
                Node::StmtCase(node) => node.stmts.as_deref(),
                Node::StmtDefault(node) => node.stmts.as_deref(),
                Node::StmtCatch(node) => node.stmts.as_deref(),
                Node::StmtFinally(node) => node.stmts.as_deref(),
                Node::StmtTry(node) => node.stmts.as_deref(),
                _ => return true,
            };
            scan(statements.unwrap_or_default());
            true
        });
    }
    found
}

/// The parameters and uses a closure binds by reference, named with their `$`.
fn reference_names(closure: &ExprClosure<'_>) -> HashSet<String> {
    let mut names = HashSet::new();
    for parameter in closure.params.iter().flatten() {
        if let Node::Parameter(parameter) = parameter
            && parameter.ampersand_tkn.is_some()
            && let Some(name) = variable_name(parameter.var.as_ref())
        {
            names.insert(format!("${name}"));
        }
    }
    for closure_use in closure.uses.iter().flatten() {
        if let Node::ExprClosureUse(closure_use) = closure_use
            && closure_use.ampersand_tkn.is_some()
            && let Some(name) = variable_name(closure_use.var.as_ref())
        {
            names.insert(format!("${name}"));
        }
    }
    names
}

fn contains_goto(statement: &Node<'_>) -> bool {
    let mut found = false;
    inspect(statement, &mut |node| {
        found |= matches!(node, Node::StmtGoto(_));
        !found
    });
    found
}

/// The `new` a local is assigned once, at the top level of the body and
/// before the position; elsewhere the body only calls methods on the local or
/// returns it, as anything else could rebind it by reference.
fn single_new_local<'t, 'a>(statements: &'t [Node<'a>], name: &str, before: Position) -> Option<&'t ExprNew<'a>> {
    let writes: usize = statements
        .iter()
        .map(|statement| methodreturn::body_write_count(statement, name))
        .sum();
    if writes != 1 {
        return None;
    }

    let mut created: Option<&ExprNew<'_>> = None;
    let mut assignment: Option<usize> = None;
    for statement in statements {
        let Node::StmtExpression(expression) = statement else {
            continue;
        };
        let Some(Node::ExprAssign(assign)) = &expression.expr else {
            continue;
        };
        if !is_variable_named(assign.var.as_ref(), name) {
            continue;
        }
        created = match &assign.expr {
            Some(Node::ExprNew(new_expr)) => Some(new_expr),
            _ => None,
        };
        assignment = Some(std::ptr::from_ref(&**assign) as usize);
    }
    let created = created?;
    if created.position?.end_pos > before.start_pos {
        return None;
    }

    let mut only_called = true;
    let mentions = |node: &Node<'_>, only_called: &mut bool| {
        inspect(node, &mut |inner| {
            *only_called = *only_called && !is_variable_named(Some(inner), name);
            *only_called
        });
    };
    for statement in statements {
        inspect(statement, &mut |node| {
            match node {
                Node::ExprAssign(assign) if Some(std::ptr::from_ref(&**assign) as usize) == assignment => {
                    if let Some(expr) = &assign.expr {
                        mentions(expr, &mut only_called);
                    }
                    return false;
                }
                Node::ExprMethodCall(method_call) if is_variable_named(method_call.var.as_ref(), name) => {
                    for argument in method_call.args.iter().flatten() {
                        mentions(argument, &mut only_called);
                    }
                    return false;
                }
                Node::StmtReturn(return_node) if is_variable_named(return_node.expr.as_ref(), name) => return false,
                Node::ExprVariable(_) => only_called = only_called && !is_variable_named(Some(node), name),
                _ => {}
            }
            only_called
        });
    }
    only_called.then_some(created)
}

/// Types the returns the way the arrow function rule types its expression:
/// typed parameters, calls by the return types their methods declare, a
/// ternary over typed branches or `null`, joined into one declaration.
fn resolved_type(
    closure: &ExprClosure<'_>,
    returns: &[&StmtReturn<'_>],
    scope: &Scope,
    captured: Option<&Captured>,
    relative_allowed: bool,
    php: Php,
    collector: Option<&Collector>,
) -> Option<String> {
    let statements = closure.stmts.as_deref().unwrap_or_default();
    let written = |name: &str| {
        statements
            .iter()
            .any(|statement| methodreturn::is_written(statement, name))
    };
    let mut resolver = closure_resolver(closure, &written, scope, captured, relative_allowed, php, collector);
    for (name, class) in new_locals(closure, returns) {
        resolver.object_parameters.entry(name).or_insert(class);
    }
    // PHPStan joins the returned types in the order they appear, as Rector prints them
    let branched = branch_locals(closure, returns, &resolver);
    let mut members = Members::default();
    for return_node in returns {
        let expr = return_node.expr.as_ref()?;
        if let Some(merged) = variable_name(Some(expr)).and_then(|name| branched.get(&format!("${name}"))) {
            members.extend(merged.clone());
            continue;
        }
        members.extend(returned_members(expr, &resolver)?);
    }
    declaration(&members, returns, php)
}

/// A resolver knowing the closure's parameters the predicate does not mark
/// written, and the variables it binds by value with `use`, which keep the type
/// they had where the closure is declared.
fn closure_resolver<'c>(
    closure: &ExprClosure<'_>,
    written: &dyn Fn(&str) -> bool,
    scope: &Scope,
    captured: Option<&Captured>,
    relative_allowed: bool,
    php: Php,
    collector: Option<&'c Collector>,
) -> TypeResolver<'c> {
    let params = closure.params.as_deref().unwrap_or_default();
    let mut scalar_parameters = parameter_types(params, written);
    let mut object_parameters = object_parameter_types(params, written);
    let statements = closure.stmts.as_deref().unwrap_or_default();
    narrow_null_guarded(&mut scalar_parameters, statements, false);
    narrow_null_guarded(&mut object_parameters, statements, true);
    if let Some(captured) = captured {
        for (name, type_name) in &captured.scalars {
            if !written(name) {
                scalar_parameters
                    .entry(name.clone())
                    .or_insert_with(|| type_name.clone());
            }
        }
        for (name, type_name) in &captured.objects {
            if !written(name) {
                object_parameters
                    .entry(name.clone())
                    .or_insert_with(|| type_name.clone());
            }
        }
    }
    TypeResolver {
        parameter_types: scalar_parameters,
        untyped_parameters: untyped_parameters(params, written),
        object_parameters,
        relative_allowed,
        static_allowed: php.php80,
        php81: php.php81,
        shape_parameter: String::new(),
        shape: HashMap::new(),
        class: scope.class.clone(),
        this_class: (scope.this_bound && closure.static_tkn.is_none())
            .then(|| scope.class.clone())
            .flatten(),
        collector,
    }
}

/// The declaration of the returned types: never `mixed`, nor the object of a
/// cast, which PHPStan reads as stdClass; a union needs PHP 8.0+.
fn declaration(members: &Members, returns: &[&StmtReturn<'_>], php: Php) -> Option<String> {
    // `true` beside other types and `false` beside `bool` fold into `bool`, as
    // does a `false` only null joins before PHP 8.2
    let false_alone = members.iter().all(|member| member == "false" || member == "null");
    let has_bool = members.iter().any(|member| member == "bool" || member == "true") || (false_alone && !php.php82);
    let mut folded = Members::default();
    for member in members.iter() {
        folded.insert(match member.as_str() {
            "true" => "bool".to_string(),
            "false" if has_bool => "bool".to_string(),
            _ => member.clone(),
        });
    }
    let members = &folded;
    if members.contains("mixed") || (members.contains("object") && returns.iter().any(|node| casts_object(node))) {
        return None;
    }
    if !php.php80 && members.iter().any(|member| member.contains('|')) {
        return None;
    }
    render(members, php)
}

/// The variables, named with their `$`, a closure binds by reference with `use`.
fn by_reference_uses(closure: &ExprClosure<'_>) -> HashSet<String> {
    let mut names = HashSet::new();
    for node in closure.uses.iter().flatten() {
        if let Node::ExprClosureUse(used) = node
            && used.ampersand_tkn.is_some()
            && let Some(name) = variable_name(used.var.as_ref())
        {
            names.insert(format!("${name}"));
        }
    }
    names
}

/// Types a returned expression; an anonymous class returned directly is typed
/// by its one parent, as Rector reads it.
fn returned_members(expr: &Node<'_>, resolver: &TypeResolver<'_>) -> Option<Members> {
    if let Node::ExprNew(node) = expr
        && matches!(node.class, Some(Node::StmtClass(_)))
    {
        return resolver.resolve_returned(expr);
    }
    return_members(expr, resolver)
}

/// The types a returned expression may evaluate to: a ternary yields its
/// branches in order, its `$name instanceof Foo` condition narrowing the
/// variable, a `false` literal stays `false`, and `new` of a named class is
/// printed fully qualified, as Rector does.
fn return_members(expr: &Node<'_>, resolver: &TypeResolver<'_>) -> Option<Members> {
    match expr {
        Node::ExprBrackets(node) => return return_members(node.expr.as_ref()?, resolver),
        // Rector keeps a returned `false` beside other types
        Node::ExprConstFetch(_) if boolexpr::is_false(expr) || boolexpr::is_true(expr) => {
            return Some(Members::from([
                if boolexpr::is_false(expr) { "false" } else { "true" }.to_string()
            ]));
        }
        // the branches in their order; the short `?:` yields its unknown condition
        Node::ExprTernary(node) => {
            let if_true = node.if_true.as_ref()?;
            let mut members = match node.cond.as_ref().and_then(|cond| instanceof_narrowing(cond, if_true)) {
                Some((name, class)) => return_members(if_true, &narrowed(resolver, name, class))?,
                None => return_members(if_true, resolver)?,
            };
            members.extend(return_members(node.if_false.as_ref()?, resolver)?);
            return Some(members);
        }
        _ => {}
    }
    if let Node::ExprNew(node) = expr
        && let Some(class) = node.class.as_ref().and_then(class_name)
    {
        return Some(Members::from([class]));
    }
    resolver.resolve(expr)
}

/// The variable and class of a `$name instanceof Foo` condition, when the
/// branch it guards never writes the variable.
fn instanceof_narrowing(condition: &Node<'_>, branch: &Node<'_>) -> Option<(String, String)> {
    let Node::ExprInstanceOf(instance_of) = condition else {
        return None;
    };
    let Some(Node::ExprVariable(variable)) = &instance_of.expr else {
        return None;
    };
    let name = identifier_name(variable.name.as_ref())?;
    if name == "$this" || methodreturn::is_written(branch, name) {
        return None;
    }
    Some((name.to_string(), class_name(instance_of.class.as_ref()?)?))
}

/// A copy of the resolver that knows the variable is an instance of the class.
fn narrowed<'c>(resolver: &TypeResolver<'c>, name: String, class: String) -> TypeResolver<'c> {
    let mut object_parameters = resolver.object_parameters.clone();
    object_parameters.insert(name.clone(), class);
    let mut parameter_types = resolver.parameter_types.clone();
    parameter_types.remove(&name);
    let mut untyped_parameters = resolver.untyped_parameters.clone();
    untyped_parameters.remove(&name);
    TypeResolver {
        parameter_types,
        untyped_parameters,
        object_parameters,
        relative_allowed: resolver.relative_allowed,
        static_allowed: resolver.static_allowed,
        shape_parameter: resolver.shape_parameter.clone(),
        shape: resolver.shape.clone(),
        class: resolver.class.clone(),
        this_class: resolver.this_class.clone(),
        collector: resolver.collector,
        php81: resolver.php81,
    }
}

/// Whether a return yields an `(object)` cast, directly or in a ternary branch.
fn casts_object(return_node: &StmtReturn<'_>) -> bool {
    let mut found = false;
    if let Some(expr) = &return_node.expr {
        inspect(expr, &mut |node| {
            found = found || matches!(node, Node::ExprCastObject(_));
            !found && !matches!(node, Node::ExprClosure(_) | Node::ExprArrowFunction(_))
        });
    }
    found
}

/// Each local a return yields that the body assigns once a `new` of a named
/// class, to that class fully qualified. Parameters and `use` variables are
/// left out.
fn new_locals(closure: &ExprClosure<'_>, returns: &[&StmtReturn<'_>]) -> HashMap<String, String> {
    let statements = closure.stmts.as_deref().unwrap_or_default();
    let mut bound = HashSet::new();
    for node in closure.params.iter().flatten().chain(closure.uses.iter().flatten()) {
        inspect(node, &mut |inner| {
            if let Node::ExprVariable(variable) = inner
                && let Some(name) = identifier_name(variable.name.as_ref())
            {
                bound.insert(name.to_string());
            }
            true
        });
    }
    let mut locals = HashMap::new();
    for return_node in returns {
        let Some(Node::ExprVariable(variable)) = &return_node.expr else {
            continue;
        };
        let Some(name) = identifier_name(variable.name.as_ref()) else {
            continue;
        };
        if bound.contains(name) || name == "$this" {
            continue;
        }
        let Some(position) = return_node.position else {
            continue;
        };
        let Some(class) = single_new_local(statements, name, position)
            .and_then(|created| created.class.as_ref())
            .and_then(class_name)
        else {
            continue;
        };
        locals.insert(name.to_string(), class);
    }
    locals
}

/// Each local a return yields that a top-level `if` with an `else`, before
/// the return, assigns once at the end of every branch, to the union of the
/// branch values in the order PHPStan merges the branch scopes: the `else`
/// first, then the earlier branches from the last one up. Nothing else may
/// write the local, pass it to a call or give it a `@var` tag.
fn branch_locals(
    closure: &ExprClosure<'_>,
    returns: &[&StmtReturn<'_>],
    resolver: &TypeResolver<'_>,
) -> HashMap<String, Members> {
    let statements = closure.stmts.as_deref().unwrap_or_default();
    let mut locals = HashMap::new();
    if statements.iter().any(contains_goto) {
        return locals;
    }
    for return_node in returns {
        let Some(Node::ExprVariable(variable)) = &return_node.expr else {
            continue;
        };
        let Some(name) = identifier_name(variable.name.as_ref()) else {
            continue;
        };
        if name == "$this" || locals.contains_key(name) || is_bound(closure, name) {
            continue;
        }
        let Some(return_position) = return_node.position else {
            continue;
        };
        if let Some(members) = branch_merged(statements, name, return_position, resolver) {
            locals.insert(name.to_string(), members);
        }
    }
    locals
}

/// Drops the null of each nullable parameter type a top-level `if` without an
/// `else` rules out before the parameter is read: its condition checks the
/// parameter is null, `$x === null`, `null === $x` or `is_null($x)`, or for a
/// class also `!$x` or `!$x instanceof` that class, alone or as a side of `||`, and its body always leaves
/// with a return or a throw. PHPStan narrows the parameter after it, so every
/// other read must come after the `if`, and nothing may write the parameter.
fn narrow_null_guarded(types: &mut HashMap<String, String>, statements: &[Node<'_>], objects: bool) {
    for (name, type_name) in types.iter_mut() {
        let Some(non_null) = type_name.strip_prefix('?') else {
            continue;
        };
        if statements
            .iter()
            .any(|statement| methodreturn::is_written(statement, name))
        {
            continue;
        }
        if null_guarded(statements, name, non_null, objects) {
            *type_name = non_null.to_string();
        }
    }
}

fn null_guarded(statements: &[Node<'_>], name: &str, non_null: &str, objects: bool) -> bool {
    for statement in statements {
        let reads = |node: &Node<'_>| {
            let mut read = false;
            inspect(node, &mut |inner| {
                read |= is_variable_named(Some(inner), name);
                !read
            });
            read
        };
        let Node::StmtIf(guard) = statement else {
            if reads(statement) {
                return false;
            }
            continue;
        };
        let checks_null = guard
            .cond
            .as_ref()
            .is_some_and(|cond| null_check(cond, name, non_null, objects));
        let leaves = match &guard.stmt {
            Some(Node::StmtStmtList(list)) => list.stmts.as_deref().unwrap_or_default().last(),
            other => other.as_ref(),
        }
        .is_some_and(|last| {
            matches!(last, Node::StmtReturn(_) | Node::StmtThrow(_))
                || matches!(last, Node::StmtExpression(expression) if matches!(expression.expr, Some(Node::ExprThrow(_))))
        });
        let plain = guard.else_if.as_ref().is_none_or(|list| list.is_empty()) && guard.r#else.is_none();
        if checks_null && leaves && plain && !guard.stmt.as_ref().is_some_and(reads) {
            return true;
        }
        if reads(statement) {
            return false;
        }
    }
    false
}

/// Whether the condition holds exactly when the parameter is null, or for a class also when it is not an instance
/// of it.
fn null_check(cond: &Node<'_>, name: &str, non_null: &str, objects: bool) -> bool {
    match cond {
        Node::ExprBrackets(node) => node
            .expr
            .as_ref()
            .is_some_and(|inner| null_check(inner, name, non_null, objects)),
        // past a guard of `a || b` both sides are false
        Node::ExprBinaryBooleanOr(node) => [node.left.as_ref(), node.right.as_ref()]
            .into_iter()
            .flatten()
            .any(|side| null_check(side, name, non_null, objects)),
        Node::ExprBinaryIdentical(node) => match (node.left.as_ref(), node.right.as_ref()) {
            (Some(left), Some(right)) => {
                (is_variable_named(Some(left), name) && nullargument::is_null(right))
                    || (nullargument::is_null(left) && is_variable_named(Some(right), name))
            }
            _ => false,
        },
        Node::ExprFunctionCall(_) => nullargument::called(cond, "is_null").is_some_and(|call| {
            matches!(call.args.as_deref(), Some([Node::Argument(argument)])
                if argument.name.is_none() && is_variable_named(argument.expr.as_ref(), name))
        }),
        Node::ExprBooleanNot(node) if objects => match node.expr.as_ref() {
            Some(Node::ExprBrackets(inner)) => match inner.expr.as_ref() {
                Some(Node::ExprInstanceOf(instance_of)) => instance_of_parameter(instance_of, name, non_null),
                _ => false,
            },
            Some(Node::ExprInstanceOf(instance_of)) => instance_of_parameter(instance_of, name, non_null),
            other => is_variable_named(other, name),
        },
        _ => false,
    }
}

fn instance_of_parameter(instance_of: &php_parser::ast::ExprInstanceOf<'_>, name: &str, class: &str) -> bool {
    is_variable_named(instance_of.expr.as_ref(), name)
        && instance_of.class.as_ref().and_then(class_name).is_some_and(|checked| {
            checked
                .trim_start_matches('\\')
                .eq_ignore_ascii_case(class.trim_start_matches('\\'))
        })
}

/// Whether a parameter or `use` binds the name.
fn is_bound(closure: &ExprClosure<'_>, name: &str) -> bool {
    let mut bound = false;
    for node in closure.params.iter().flatten().chain(closure.uses.iter().flatten()) {
        inspect(node, &mut |inner| {
            bound |= is_variable_named(Some(inner), name);
            !bound
        });
    }
    bound
}

fn branch_merged(
    statements: &[Node<'_>],
    name: &str,
    before: Position,
    resolver: &TypeResolver<'_>,
) -> Option<Members> {
    let index = statements.iter().position(|statement| {
        statement
            .position()
            .is_some_and(|position| position.start_pos <= before.start_pos && before.end_pos <= position.end_pos)
    })?;
    // the return itself is at the top level of the body
    if !matches!(&statements[index], Node::StmtReturn(_)) {
        return None;
    }
    let mut branch_if = None;
    for statement in &statements[..index] {
        if methodreturn::body_write_count(statement, name) == 0 {
            continue;
        }
        let Node::StmtIf(node) = statement else {
            return None;
        };
        branch_if = Some(node);
    }
    let branch_if = branch_if?;
    let writes: usize = statements
        .iter()
        .map(|statement| methodreturn::body_write_count(statement, name))
        .sum();
    // the local is not passed on, nor tagged, where PHPStan could read it otherwise
    let mut mentioned_elsewhere = false;
    for statement in statements {
        inspect(statement, &mut |node| {
            if let Node::Argument(argument) = node {
                mentioned_elsewhere |= is_variable_named(argument.expr.as_ref(), name);
            }
            !mentioned_elsewhere
        });
        let comments = comment_text(statement);
        mentioned_elsewhere |= comments.contains("@var") && comments.contains(name);
    }
    if mentioned_elsewhere {
        return None;
    }

    let mut branches: Vec<&Node<'_>> = vec![branch_if.stmt.as_ref()?];
    for else_if in branch_if.else_if.iter().flatten() {
        let Node::StmtElseIf(else_if) = else_if else {
            return None;
        };
        branches.push(else_if.stmt.as_ref()?);
    }
    let Some(Node::StmtElse(else_node)) = &branch_if.r#else else {
        return None;
    };
    branches.push(else_node.stmt.as_ref()?);
    if writes != branches.len() {
        return None;
    }

    let mut values = Vec::new();
    for branch in &branches {
        let body = match branch {
            Node::StmtStmtList(list) => list.stmts.as_deref().unwrap_or_default(),
            single => std::slice::from_ref(*single),
        };
        // a top-level statement assigns the local, its only write in the branch, and nothing in the branch
        // leaves early
        let assign = body.iter().find_map(|statement| match statement {
            Node::StmtExpression(expression) => match &expression.expr {
                Some(Node::ExprAssign(assign)) if is_variable_named(assign.var.as_ref(), name) => Some(assign),
                _ => None,
            },
            _ => None,
        })?;
        if body
            .iter()
            .map(|statement| methodreturn::body_write_count(statement, name))
            .sum::<usize>()
            != 1
        {
            return None;
        }
        let mut leaves = false;
        for statement in body {
            inspect(statement, &mut |node| {
                leaves |= matches!(
                    node,
                    Node::StmtReturn(_)
                        | Node::StmtThrow(_)
                        | Node::ExprThrow(_)
                        | Node::StmtBreak(_)
                        | Node::StmtContinue(_)
                        | Node::ExprExit(_)
                );
                !leaves && !matches!(node, Node::ExprClosure(_) | Node::ExprArrowFunction(_))
            });
        }
        if leaves {
            return None;
        }
        values.push(assign.expr.as_ref()?);
    }

    // the else scope merges with the scopes before it, each later branch with the earlier ones
    let mut members = Members::default();
    for value in values.iter().rev() {
        members.extend(return_members(value, resolver)?);
    }
    Some(members)
}

/// A variable's name without its `$`.
fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = node else {
        return None;
    };
    identifier_name(variable.name.as_ref())?.strip_prefix('$')
}

fn is_variable_named(node: Option<&Node<'_>>, name: &str) -> bool {
    matches!(node, Some(Node::ExprVariable(variable)) if identifier_name(variable.name.as_ref()) == Some(name))
}

/// Collects the closures declared in a class-like, the property types those
/// bound to a class instance read, and the closures of PHPUnit test cases.
fn closure_scopes(root: &Node<'_>) -> ClosureScopes {
    let mut scopes = ClosureScopes::default();
    inspect(root, &mut |node| {
        let statements = match node {
            Node::StmtClass(class) => class.stmts.as_deref(),
            Node::StmtTrait(declaration) => declaration.stmts.as_deref(),
            Node::StmtEnum(declaration) => declaration.stmts.as_deref(),
            _ => return true,
        };
        for statement in statements.unwrap_or_default() {
            inspect(statement, &mut |inner| {
                if let Node::ExprClosure(closure) = inner {
                    scopes.in_class_like.insert(closure_address(closure));
                }
                true
            });
        }
        if let Node::StmtClass(class) = node {
            collect_this_properties(class, &mut scopes.this_properties);
            if extends_test_case(class) {
                inspect(node, &mut |inner| {
                    if let Node::ExprClosure(closure) = inner {
                        scopes.in_test_case.insert(closure_address(closure));
                    }
                    true
                });
            }
        }
        true
    });
    scopes
}

/// Maps each closure bound to an instance of the class, one declared
/// non-static in a non-static method, to the class's property types.
fn collect_this_properties(
    class: &php_parser::ast::StmtClass<'_>,
    this_properties: &mut HashMap<usize, Rc<PropertyTypes>>,
) {
    let property_types = declared_property_types(class);
    if property_types.is_empty() {
        return;
    }
    let property_types = Rc::new(property_types);
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        let Some(body) = &method.stmt else {
            continue;
        };
        if has_modifier(method, "static") {
            continue;
        }
        inspect(body, &mut |inner| match inner {
            Node::StmtClass(_) | Node::StmtFunction(_) => false,
            Node::ExprClosure(closure) => {
                if closure.static_tkn.is_some() {
                    return false;
                }
                this_properties.insert(closure_address(closure), Rc::clone(&property_types));
                true
            }
            _ => true,
        });
    }
}

/// Each property of the class declared with a native type, promoted ones
/// included, to that type rendered qualified.
fn declared_property_types(class: &php_parser::ast::StmtClass<'_>) -> PropertyTypes {
    let mut types = PropertyTypes::new();
    for statement in class.stmts.iter().flatten() {
        match statement {
            Node::StmtPropertyList(declaration) => {
                let Some(type_node) = &declaration.r#type else {
                    continue;
                };
                for property in declaration.props.iter().flatten() {
                    if let Node::StmtProperty(property) = property
                        && let Some(name) = variable_name(property.var.as_ref())
                    {
                        types.insert(name.to_string(), qualified_type_text(type_node));
                    }
                }
            }
            Node::StmtClassMethod(declaration) => {
                if !identifier_name(declaration.name.as_ref())
                    .is_some_and(|name| name.eq_ignore_ascii_case("__construct"))
                {
                    continue;
                }
                for parameter in declaration.params.iter().flatten() {
                    let Node::Parameter(parameter) = parameter else {
                        continue;
                    };
                    let Some(type_node) = &parameter.r#type else {
                        continue;
                    };
                    if parameter
                        .modifiers
                        .as_ref()
                        .is_none_or(|modifiers| modifiers.is_empty())
                    {
                        continue;
                    }
                    if let Some(name) = variable_name(parameter.var.as_ref()) {
                        types.insert(name.to_string(), qualified_type_text(type_node));
                    }
                }
            }
            _ => {}
        }
    }
    types
}

/// Renders a declared type with every class name fully qualified, as Rector
/// prints it; `self`, `static` and `parent` give nothing.
fn qualified_type_text(type_node: &Node<'_>) -> Option<String> {
    match type_node {
        Node::Identifier(node) => {
            let lowered = text(node.value).to_lowercase();
            (!["self", "static", "parent"].contains(&lowered.as_str())).then_some(lowered)
        }
        Node::Name(_) | Node::NameFullyQualified(_) => {
            let lowered = methodreturn::type_text(type_node)?.to_lowercase();
            if ["self", "static", "parent"].contains(&lowered.as_str()) {
                return None;
            }
            if [
                "int", "float", "string", "bool", "false", "true", "array", "null", "callable", "iterable", "object",
                "mixed",
            ]
            .contains(&lowered.as_str())
            {
                return Some(lowered);
            }
            Some(format!("\\{}", resolved_name(type_node)?.trim_start_matches('\\')))
        }
        Node::Nullable(node) => Some(format!("?{}", qualified_type_text(node.expr.as_ref()?)?)),
        Node::Union(node) => join_qualified_types(node.types.as_deref(), "|", "", ""),
        Node::Intersection(node) if node.open_parenthesis_tkn.is_some() => {
            join_qualified_types(node.types.as_deref(), "&", "(", ")")
        }
        Node::Intersection(node) => join_qualified_types(node.types.as_deref(), "&", "", ""),
        _ => None,
    }
}

fn join_qualified_types(types: Option<&[Node<'_>]>, separator: &str, prefix: &str, suffix: &str) -> Option<String> {
    let parts = types
        .unwrap_or_default()
        .iter()
        .map(qualified_type_text)
        .collect::<Option<Vec<_>>>()?;
    (!parts.is_empty()).then(|| format!("{prefix}{}{suffix}", parts.join(separator)))
}

/// The class a closure returns when every return yields one variable that a
/// top-level `assertInstanceOf(Foo::class, $value)` checks first, and nothing
/// rebinds the variable afterwards.
fn asserted_instance_type(closure: &ExprClosure<'_>, returns: &[&StmtReturn<'_>]) -> Option<String> {
    let mut name: Option<&str> = None;
    for return_node in returns {
        let Some(Node::ExprVariable(variable)) = &return_node.expr else {
            return None;
        };
        let variable_name = identifier_name(variable.name.as_ref())?;
        if name.is_some_and(|name| name != variable_name) {
            return None;
        }
        name = Some(variable_name);
    }
    let name = name.filter(|name| *name != "$this")?;
    let statements = closure.stmts.as_deref().unwrap_or_default();
    if statements
        .iter()
        .any(|statement| methodreturn::is_written(statement, name) || has_hidden_access(statement))
        || uses_by_reference(closure, name)
    {
        return None;
    }
    for statement in statements {
        if let Some(class_name) = asserted_class(statement, name) {
            return Some(class_name);
        }
        // a return ahead of the assertion would skip it
        if !methodreturn::collect_returns(statement).is_empty() {
            return None;
        }
    }
    None
}

/// The class of a `$this->assertInstanceOf(Foo::class, $name)` statement, or
/// its `self::`/`static::` form.
fn asserted_class(statement: &Node<'_>, name: &str) -> Option<String> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let (method_name, arguments) = match expression.expr.as_ref()? {
        Node::ExprMethodCall(call) if is_variable_named(call.var.as_ref(), "$this") => {
            (call.method.as_ref(), call.args.as_deref())
        }
        Node::ExprStaticCall(call) if is_self_or_static(call.class.as_ref()) => {
            (call.call.as_ref(), call.args.as_deref())
        }
        _ => return None,
    };
    let arguments = arguments.unwrap_or_default();
    if !identifier_name(method_name).is_some_and(|method| method.eq_ignore_ascii_case("assertInstanceOf"))
        || arguments.len() < 2
    {
        return None;
    }
    let class_argument = positional_argument(&arguments[0])?;
    let value_argument = positional_argument(&arguments[1]).flatten();
    if !is_variable_named(value_argument, name) {
        return None;
    }
    let Some(Node::ExprClassConstFetch(class_fetch)) = class_argument else {
        return None;
    };
    if !identifier_name(class_fetch.r#const.as_ref()).is_some_and(|constant| constant.eq_ignore_ascii_case("class")) {
        return None;
    }
    match class_fetch.class.as_ref()? {
        class @ Node::Name(_) => {
            if is_self_or_static(Some(class)) || is_named(class, "parent") {
                return None;
            }
            methodreturn::type_text(class)
        }
        class @ Node::NameFullyQualified(_) => methodreturn::type_text(class),
        _ => None,
    }
}

fn positional_argument<'t, 'a>(argument: &'t Node<'a>) -> Option<Option<&'t Node<'a>>> {
    match argument {
        Node::Argument(argument) if argument.name.is_none() && argument.variadic_tkn.is_none() => {
            Some(argument.expr.as_ref())
        }
        _ => None,
    }
}

fn uses_by_reference(closure: &ExprClosure<'_>, name: &str) -> bool {
    closure.uses.iter().flatten().any(|closure_use| {
        matches!(closure_use, Node::ExprClosureUse(closure_use)
            if closure_use.ampersand_tkn.is_some() && is_variable_named(closure_use.var.as_ref(), name))
    })
}

fn is_self_or_static(node: Option<&Node<'_>>) -> bool {
    node.is_some_and(|node| is_named(node, "self") || is_named(node, "static"))
}

fn is_named(node: &Node<'_>, expected: &str) -> bool {
    let Node::Name(name) = node else {
        return false;
    };
    matches!(name.parts.as_deref(), Some([Node::NamePart(part)]) if text(part.value).eq_ignore_ascii_case(expected))
}

/// Whether the class extends a PHPUnit test case, judged by the parent's
/// short name ending in `TestCase`.
fn extends_test_case(class: &php_parser::ast::StmtClass<'_>) -> bool {
    let parts = match &class.extends {
        Some(Node::Name(name)) => name.parts.as_deref(),
        Some(Node::NameFullyQualified(name)) => name.parts.as_deref(),
        _ => return false,
    };
    matches!(parts.unwrap_or_default().last(), Some(Node::NamePart(part)) if text(part.value).ends_with("TestCase"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, with_root};

    const FACTORY: &str = r#"<?php
class Factory
{
    public static function create(): self { return new self(); }
    public static function count(): int { return 1; }
    public function instance(): self { return $this; }
}
class Child extends Factory {}
"#;

    fn closure(return_type: &str, body: &str) -> String {
        format!("<?php\n$callback = function ($item){return_type} {{\n    {body}\n}};")
    }

    fn test_closure(parent: &str, return_type: &str, body: &str) -> String {
        format!(
            "<?php\nfinal class SomeTest extends {parent}\n{{\n    public function test()\n    {{\n        $callback = function (object $object){return_type} {{\n            {body}\n        }};\n    }}\n}}"
        )
    }

    fn check_on(php_version: Option<Version>, source: &str, expected: &str) {
        let mut collector = Collector::new();
        with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &AddClosureReturnType::with_collector(php_version, Some(Arc::new(collector))),
            source,
            expected,
        );
    }

    fn check(source: &str, expected: &str) {
        check_on(None, source, expected);
    }

    #[test]
    fn types_a_static_call_by_the_declared_return_type() {
        check(
            &format!(
                "{FACTORY}{}",
                "$a = function () { return Factory::create(); };\n$b = function () { return Factory::count(); };"
            ),
            &format!(
                "{FACTORY}{}",
                "$a = function (): \\Factory { return Factory::create(); };\n$b = function (): int { return Factory::count(); };"
            ),
        );
    }

    #[test]
    fn keeps_an_inherited_self_return_and_an_instance_method() {
        check(
            &format!(
                "{FACTORY}{}",
                "$a = function () { return Child::create(); };\n$b = function () { return Factory::instance(); };"
            ),
            &format!(
                "{FACTORY}{}",
                "$a = function () { return Child::create(); };\n$b = function () { return Factory::instance(); };"
            ),
        );
    }

    #[test]
    fn types_a_native_function_call_by_its_return_type() {
        check(
            "<?php\n$row = array_map(function ($cell) {\n    return preg_quote($cell, '/');\n}, $cells);\n$keys = array_map(function ($key) {\n    return explode(';', (string) $key);\n}, $keys);",
            "<?php\n$row = array_map(function ($cell): string {\n    return preg_quote($cell, '/');\n}, $cells);\n$keys = array_map(function ($key): array {\n    return explode(';', (string) $key);\n}, $keys);",
        );
    }

    #[test]
    fn types_arithmetic_over_native_int_calls() {
        check(
            "<?php\nusort($paths, function (string $a, string $b) {\n    return strlen($a) - strlen($b);\n});\n$negate = function () {\n    return -1;\n};",
            "<?php\nusort($paths, function (string $a, string $b): int {\n    return strlen($a) - strlen($b);\n});\n$negate = function (): int {\n    return -1;\n};",
        );
    }

    #[test]
    fn types_json_decode_of_a_constant_object_and_keeps_a_union_before_php_80() {
        check(
            "<?php\n$mock = function () {\n    return json_decode('{\"mock\":true}');\n};",
            "<?php\n$mock = function (): \\stdClass {\n    return json_decode('{\"mock\":true}');\n};",
        );
        check(
            "<?php\n$decode = function ($json) {\n    return json_decode($json);\n};",
            "<?php\n$decode = function ($json) {\n    return json_decode($json);\n};",
        );
        check_on(
            Some(Version::new(7, 4)),
            "<?php\n$read = function ($file) {\n    return file_get_contents($file);\n};",
            "<?php\n$read = function ($file) {\n    return file_get_contents($file);\n};",
        );
    }

    const TREE: &str = r#"<?php
namespace App;

interface EntityInterface {}

class Tree
{
    protected function groupResult(array $row): EntityInterface|array { return $row; }
    protected function saveLinks(): bool { return true; }
    protected function event(): mixed { return null; }
    protected function replace(): string|array { return ''; }

"#;

    #[test]
    fn types_an_anonymous_class_of_one_parent_by_it() {
        check(
            &tree(
                "        $factory = function ($exception) {\n            return new class implements EntityInterface\n            {\n            };\n        };",
            ),
            &tree(
                "        $factory = function ($exception): \\App\\EntityInterface {\n            return new class implements EntityInterface\n            {\n            };\n        };",
            ),
        );
    }

    #[test]
    fn types_a_property_a_native_class_declares_on_php_81() {
        let source = "<?php\nuse ReflectionMethod;\n$classMethods = array_map(function (ReflectionMethod $method) {\n    return $method->name;\n}, $reflection->getMethods());";
        check(
            source,
            "<?php\nuse ReflectionMethod;\n$classMethods = array_map(function (ReflectionMethod $method): string {\n    return $method->name;\n}, $reflection->getMethods());",
        );
        check_on(Some(Version::new(8, 0)), source, source);
    }

    const FLOW: &str = r#"<?php
namespace App;

use DOMDocument;

class Package {}
class Loader { public function __invoke(): Package { return new Package(); } }
class TreeIterator { public function printer(): TreePrinter { return new TreePrinter(); } }
class TreePrinter {}
interface CollectionInterface
{
    public function insert(string $path, mixed $values): CollectionInterface;
    public function listNested(): CollectionInterface;
}
class Validator { public function validate(array $data): array { return []; } }

class Behavior
{
"#;

    fn flow(body: &str) -> String {
        format!(
            "{FLOW}    public function run(Validator $validator, ?string $message): void\n    {{\n{body}\n    }}\n}}\n"
        )
    }

    #[test]
    fn types_locals_as_the_statements_run() {
        check(
            &flow(
                "        $a = function ($name) {\n            $loader = new Loader();\n            $package = $loader();\n\n            return $package;\n        };\n        $b = function (CollectionInterface $results) {\n            $nested = $results->listNested();\n            assert($nested instanceof TreeIterator);\n\n            return $nested->printer();\n        };\n        $c = function (CollectionInterface $results, $extracted) {\n            $results = $results->insert('path', $extracted);\n            if ($extracted) {\n                return $results->listNested();\n            }\n\n            return $results;\n        };\n        $d = function ($input, $options, $flags) {\n            $xml = new DOMDocument();\n            $xml->loadHTML($input, $flags);\n            if ($options['return'] === 'simplexml') {\n                return simplexml_import_dom($xml);\n            }\n\n            return $xml;\n        };\n        $e = function ($value) use ($validator, $message) {\n            if (!is_array($value)) {\n                return false;\n            }\n            $errors = $validator->validate($value);\n            $message = $message ? ['nested' => $message] : [];\n\n            return $errors === [] ? true : $errors + $message;\n        };",
            ),
            &flow(
                "        $a = function ($name): \\App\\Package {\n            $loader = new Loader();\n            $package = $loader();\n\n            return $package;\n        };\n        $b = function (CollectionInterface $results): \\App\\TreePrinter {\n            $nested = $results->listNested();\n            assert($nested instanceof TreeIterator);\n\n            return $nested->printer();\n        };\n        $c = function (CollectionInterface $results, $extracted): \\App\\CollectionInterface {\n            $results = $results->insert('path', $extracted);\n            if ($extracted) {\n                return $results->listNested();\n            }\n\n            return $results;\n        };\n        $d = function ($input, $options, $flags): \\SimpleXMLElement|\\DOMDocument|null {\n            $xml = new DOMDocument();\n            $xml->loadHTML($input, $flags);\n            if ($options['return'] === 'simplexml') {\n                return simplexml_import_dom($xml);\n            }\n\n            return $xml;\n        };\n        $e = function ($value) use ($validator, $message): bool|array {\n            if (!is_array($value)) {\n                return false;\n            }\n            $errors = $validator->validate($value);\n            $message = $message ? ['nested' => $message] : [];\n\n            return $errors === [] ? true : $errors + $message;\n        };",
            ),
        );
    }

    #[test]
    fn keeps_an_array_local_an_array_through_writes_to_its_items() {
        check(
            &flow(
                "        $a = function ($value) use ($validator, $message) {\n            if (!is_array($value)) {\n                return false;\n            }\n            $errors = [];\n            foreach ($value as $i => $row) {\n                if (!is_array($row)) {\n                    return false;\n                }\n                $check = $validator->validate($row);\n                if ($check) {\n                    $errors[$i] = $check;\n                }\n            }\n\n            $message = $message ? ['nested' => $message] : [];\n\n            return $errors === [] ? true : $errors + $message;\n        };\n        $b = function () {\n            $items = [];\n            fill($items);\n            $items[] = 1;\n\n            return $items === [] ? true : $items + [];\n        };",
            ),
            &flow(
                "        $a = function ($value) use ($validator, $message): bool|array {\n            if (!is_array($value)) {\n                return false;\n            }\n            $errors = [];\n            foreach ($value as $i => $row) {\n                if (!is_array($row)) {\n                    return false;\n                }\n                $check = $validator->validate($row);\n                if ($check) {\n                    $errors[$i] = $check;\n                }\n            }\n\n            $message = $message ? ['nested' => $message] : [];\n\n            return $errors === [] ? true : $errors + $message;\n        };\n        $b = function () {\n            $items = [];\n            fill($items);\n            $items[] = 1;\n\n            return $items === [] ? true : $items + [];\n        };",
            ),
        );
    }

    #[test]
    fn keeps_locals_a_statement_may_change_or_narrow() {
        let source = flow(
            "        $a = function () {\n            $loader = new Loader();\n            reset($loader);\n\n            return $loader;\n        };\n        $b = function ($package) {\n            $package = $package ? new \\App\\Package() : null;\n            if ($package === null) {\n                throw new \\Exception();\n            }\n\n            return $package;\n        };\n        $c = function (CollectionInterface $results) {\n            if ($results instanceof TreeIterator) {\n                return $results->printer();\n            }\n\n            return $results;\n        };\n        $e = function () {\n            $loader = new Loader();\n            $alias = &$loader;\n            $alias = null;\n\n            return $loader;\n        };",
        );
        check(&source, &source);
    }

    #[test]
    fn types_an_object_cast_of_what_is_not_an_object_as_std_class() {
        check(
            "<?php\n$a = function () {\n    return (object) ['name' => 'value'];\n};\n$b = function (array $row) {\n    return (object) $row;\n};\n$c = function ($row) {\n    return (object) $row;\n};\n$d = function (\\DateTime $date) {\n    return (object) $date;\n};",
            "<?php\n$a = function (): \\stdClass {\n    return (object) ['name' => 'value'];\n};\n$b = function (array $row): \\stdClass {\n    return (object) $row;\n};\n$c = function ($row) {\n    return (object) $row;\n};\n$d = function (\\DateTime $date) {\n    return (object) $date;\n};",
        );
    }

    #[test]
    fn drops_the_null_of_a_parameter_a_guard_rules_out() {
        check(
            "<?php\nnamespace App;\nclass Foo {}\n$a = function (?Foo $x) {\n    if ($x === null) {\n        throw new \\Exception();\n    }\n    return $x;\n};\n$b = function (?string $s) {\n    if (is_null($s)) {\n        return 'none';\n    }\n    return $s;\n};\n$c = function (?Foo $x) {\n    if (!$x instanceof Foo) {\n        throw new \\Exception();\n    }\n    return $x;\n};\n$d = function (?int $i) {\n    if (null === $i) {\n        return 0;\n    }\n    return $i;\n};\n$e = function (?string $email) {\n    if ($email === null || !filter_var($email, FILTER_VALIDATE_EMAIL)) {\n        throw new \\Exception();\n    }\n    return $email;\n};",
            "<?php\nnamespace App;\nclass Foo {}\n$a = function (?Foo $x): \\App\\Foo {\n    if ($x === null) {\n        throw new \\Exception();\n    }\n    return $x;\n};\n$b = function (?string $s): string {\n    if (is_null($s)) {\n        return 'none';\n    }\n    return $s;\n};\n$c = function (?Foo $x): \\App\\Foo {\n    if (!$x instanceof Foo) {\n        throw new \\Exception();\n    }\n    return $x;\n};\n$d = function (?int $i): int {\n    if (null === $i) {\n        return 0;\n    }\n    return $i;\n};\n$e = function (?string $email): string {\n    if ($email === null || !filter_var($email, FILTER_VALIDATE_EMAIL)) {\n        throw new \\Exception();\n    }\n    return $email;\n};",
        );
    }

    #[test]
    fn keeps_the_null_of_a_parameter_a_guard_lets_through() {
        check(
            "<?php\n$a = function (?int $i) {\n    if ($i === null) {\n        log('none');\n    }\n    return $i;\n};",
            "<?php\n$a = function (?int $i): ?int {\n    if ($i === null) {\n        log('none');\n    }\n    return $i;\n};",
        );
    }

    #[test]
    fn types_a_method_a_trait_brings_in() {
        let classes = "<?php\nnamespace App;\n\ninterface CollectionInterface {}\ntrait CollectionTrait { public function indexBy(string $path): CollectionInterface {} public function fluent(): static {} public function same(): self {} }\nclass Collection { use CollectionTrait; }\nclass ResultSet extends Collection {}\n\nclass FormatterTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function testFormatter(): void\n    {\n";
        check(
            &format!(
                "{classes}        $a = function ($results) {{\n            $this->assertInstanceOf(ResultSet::class, $results);\n\n            return $results->indexBy('id');\n        }};\n        $b = function ($results) {{\n            $this->assertInstanceOf(ResultSet::class, $results);\n\n            return $results->same();\n        }};\n    }}\n}}\n"
            ),
            &format!(
                "{classes}        $a = function ($results): \\App\\CollectionInterface {{\n            $this->assertInstanceOf(ResultSet::class, $results);\n\n            return $results->indexBy('id');\n        }};\n        $b = function ($results) {{\n            $this->assertInstanceOf(ResultSet::class, $results);\n\n            return $results->same();\n        }};\n    }}\n}}\n"
            ),
        );
    }

    #[test]
    fn types_a_local_every_branch_assigns_in_the_order_php_stan_merges_them() {
        check(
            "<?php\n$load = function ($input, $options, $flags) {\n    if ($options['return'] === 'simplexml') {\n        $flags |= LIBXML_NOCDATA;\n        $xml = new SimpleXMLElement($input, $flags);\n    } else {\n        $xml = new DOMDocument();\n        $xml->loadXML($input, $flags);\n    }\n\n    return $xml;\n};\n$pick = function ($kind) {\n    if ($kind === 1) {\n        $value = new \\App\\One();\n    } elseif ($kind === 2) {\n        $value = new \\App\\Two();\n    } else {\n        $value = new \\App\\Three();\n    }\n\n    return $value;\n};",
            "<?php\n$load = function ($input, $options, $flags): \\DOMDocument|\\SimpleXMLElement {\n    if ($options['return'] === 'simplexml') {\n        $flags |= LIBXML_NOCDATA;\n        $xml = new SimpleXMLElement($input, $flags);\n    } else {\n        $xml = new DOMDocument();\n        $xml->loadXML($input, $flags);\n    }\n\n    return $xml;\n};\n$pick = function ($kind): \\App\\Three|\\App\\Two|\\App\\One {\n    if ($kind === 1) {\n        $value = new \\App\\One();\n    } elseif ($kind === 2) {\n        $value = new \\App\\Two();\n    } else {\n        $value = new \\App\\Three();\n    }\n\n    return $value;\n};",
        );
    }

    #[test]
    fn keeps_a_local_a_branch_leaves_unassigned_or_passes_on() {
        let source = "<?php\n$noElse = function ($c) {\n    if ($c) {\n        $xml = new SimpleXMLElement('');\n    }\n\n    return $xml;\n};\n$early = function ($c) {\n    if ($c) {\n        $xml = new SimpleXMLElement('');\n        return null;\n    } else {\n        $xml = new DOMDocument();\n    }\n\n    return $xml;\n};\n$passed = function ($c) {\n    if ($c) {\n        $xml = new SimpleXMLElement('');\n    } else {\n        $xml = new DOMDocument();\n    }\n    change($xml);\n\n    return $xml;\n};\n$twice = function ($c) {\n    if ($c) {\n        $xml = new SimpleXMLElement('');\n        $xml = new DOMDocument();\n    } else {\n        $xml = new DOMDocument();\n    }\n\n    return $xml;\n};";
        check(source, source);
    }

    #[test]
    fn types_native_calls_php_narrows_by_an_argument() {
        check(
            "<?php\n$clean = function ($val) {\n    return str_replace([\"\\r\", \"\\n\"], '', $val);\n};\n$sum = function (...$args) {\n    return array_sum($args);\n};\n$keys = array_map(function (int|string $field) {\n    return preg_replace('/(\\.\\d+)+$/', '', (string)$field);\n}, $fields);\n$import = function (\\DOMNode $node) {\n    return simplexml_import_dom($node);\n};",
            "<?php\n$clean = function ($val): array|string {\n    return str_replace([\"\\r\", \"\\n\"], '', $val);\n};\n$sum = function (...$args): int|float {\n    return array_sum($args);\n};\n$keys = array_map(function (int|string $field): ?string {\n    return preg_replace('/(\\.\\d+)+$/', '', (string)$field);\n}, $fields);\n$import = function (\\DOMNode $node): ?\\SimpleXMLElement {\n    return simplexml_import_dom($node);\n};",
        );
        check_on(
            Some(Version::new(7, 4)),
            "<?php\n$sum = function (...$args) {\n    return array_sum($args);\n};",
            "<?php\n$sum = function (...$args) {\n    return array_sum($args);\n};",
        );
    }

    #[test]
    fn types_the_union_of_two_arrays() {
        check(
            "<?php\n$select = function (array $columns) {\n    return array_combine($columns, $columns) + [\n        'row_num' => 1,\n    ];\n};",
            "<?php\n$select = function (array $columns): array {\n    return array_combine($columns, $columns) + [\n        'row_num' => 1,\n    ];\n};",
        );
    }

    fn tree(body: &str) -> String {
        format!("{TREE}    public function run($rows)\n    {{\n{body}\n    }}\n}}\n")
    }

    #[test]
    fn types_a_class_typed_parameter_and_a_method_call_on_this() {
        check(
            &tree(
                "        $a = function (EntityInterface $entity) {\n            return $entity;\n        };\n        $b = function () {\n            return $this->saveLinks();\n        };",
            ),
            &tree(
                "        $a = function (EntityInterface $entity): \\App\\EntityInterface {\n            return $entity;\n        };\n        $b = function (): bool {\n            return $this->saveLinks();\n        };",
            ),
        );
    }

    #[test]
    fn prints_a_declared_union_in_its_order() {
        check(
            &tree(
                "        return array_map(function ($row) {\n            return $this->groupResult($row);\n        }, $rows);",
            ),
            &tree(
                "        return array_map(function ($row): \\App\\EntityInterface|array {\n            return $this->groupResult($row);\n        }, $rows);",
            ),
        );
    }

    #[test]
    fn keeps_mixed_and_types_an_anonymous_class_object() {
        let source = tree("        $a = function () {\n            return $this->event();\n        };");
        check(&source, &source);
        check(
            &tree("        $b = function () {\n            return new class {};\n        };"),
            &tree("        $b = function (): object {\n            return new class {};\n        };"),
        );
    }

    #[test]
    fn types_a_variable_use_binds_by_the_value_it_was_assigned() {
        check(
            &tree(
                "        $customUuid = 'custom-uuid-12345678';\n        $write = function () use ($customUuid) {\n            return $customUuid;\n        };\n        $instance = new Tree();\n        $config = function ($alias) use ($instance) {\n            return $instance;\n        };\n        $loader = new class {\n            public function __invoke(): void {}\n        };\n        $custom = function ($domain, $locale) use ($loader) {\n            return new $loader($domain, $locale);\n        };",
            ),
            &tree(
                "        $customUuid = 'custom-uuid-12345678';\n        $write = function () use ($customUuid): string {\n            return $customUuid;\n        };\n        $instance = new Tree();\n        $config = function ($alias) use ($instance): \\App\\Tree {\n            return $instance;\n        };\n        $loader = new class {\n            public function __invoke(): void {}\n        };\n        $custom = function ($domain, $locale) use ($loader): object {\n            return new $loader($domain, $locale);\n        };",
            ),
        );
    }

    #[test]
    fn keeps_a_variable_use_binds_by_reference() {
        let source = tree(
            "        $count = 0;\n        $action = function () use (&$count) {\n            return $count;\n        };",
        );
        check(&source, &source);
        check(
            &tree(
                "        $instance = new Tree();\n        $config = function () use ($instance) {\n            return $instance;\n        };\n        $instance = null;",
            ),
            &tree(
                "        $instance = new Tree();\n        $config = function () use ($instance): \\App\\Tree {\n            return $instance;\n        };\n        $instance = null;",
            ),
        );
    }

    #[test]
    fn types_null_on_php_82() {
        check_on(
            Some(Version::new(8, 2)),
            "<?php\n$none = function () {\n    return null;\n};",
            "<?php\n$none = function (): null {\n    return null;\n};",
        );
        check_on(
            Some(Version::new(8, 1)),
            "<?php\n$none = function () {\n    return null;\n};",
            "<?php\n$none = function () {\n    return null;\n};",
        );
    }

    #[test]
    fn types_a_returned_local_assigned_a_new_once() {
        check(
            "<?php\nnamespace App;\n\nI18n::setTranslator('default', function () use ($messages) {\n    $package = new Package('default');\n    $package->setMessages($messages);\n\n    return $package;\n});",
            "<?php\nnamespace App;\n\nI18n::setTranslator('default', function () use ($messages): \\App\\Package {\n    $package = new Package('default');\n    $package->setMessages($messages);\n\n    return $package;\n});",
        );
    }

    #[test]
    fn keeps_a_returned_local_passed_on_or_assigned_again() {
        let source = "<?php\n$a = function () {\n    $package = new Package();\n    configure($package);\n\n    return $package;\n};\n$b = function ($other) {\n    $package = new Package();\n    if ($other) {\n        $package = $other;\n    }\n\n    return $package;\n};\n$c = function () use (&$package) {\n    $package = new Package();\n\n    return $package;\n};";
        check(source, source);
    }

    #[test]
    fn types_arithmetic_over_untyped_parameters() {
        check(
            "<?php\n$a = function ($e) {\n    return $e['a']['b'] * -1;\n};\n$b = function ($reduction, $value) {\n    return $value + $reduction;\n};\n$c = function ($e) {\n    return $e % 2;\n};",
            "<?php\n$a = function ($e): int|float {\n    return $e['a']['b'] * -1;\n};\n$b = function ($reduction, $value): float|int|array {\n    return $value + $reduction;\n};\n$c = function ($e): int {\n    return $e % 2;\n};",
        );
    }

    #[test]
    fn keeps_arithmetic_over_a_written_parameter_or_before_php_80() {
        let written = "<?php\n$a = function ($e) {\n    $e = trim($e);\n    return $e * 2;\n};\n$b = function ($e) {\n    return $e * '2';\n};";
        check(written, written);
        let source = "<?php\n$a = function ($e) {\n    return $e * 2;\n};";
        check_on(Some(Version::new(7, 4)), source, source);
    }

    #[test]
    fn types_version_compare_and_var_export_returning() {
        check(
            "<?php\n$a = function () use ($version) {\n    return version_compare($version, '8.0', '>=');\n};\n$b = function ($key) {\n    return var_export($key, true);\n};\n$c = function () use ($version) {\n    return version_compare($version, '8.0');\n};",
            "<?php\n$a = function () use ($version): bool {\n    return version_compare($version, '8.0', '>=');\n};\n$b = function ($key): string {\n    return var_export($key, true);\n};\n$c = function () use ($version): int {\n    return version_compare($version, '8.0');\n};",
        );
    }

    #[test]
    fn types_a_returned_closure() {
        check(
            "<?php\n$conditions = function (string $field) {\n    return function ($query) use ($field) {\n        $query->where($field);\n    };\n};\n$short = function () {\n    return fn() => 1;\n};",
            "<?php\n$conditions = function (string $field): \\Closure {\n    return function ($query) use ($field) {\n        $query->where($field);\n    };\n};\n$short = function (): \\Closure {\n    return fn() => 1;\n};",
        );
    }

    #[test]
    fn joins_returned_types_in_the_order_they_appear() {
        check(
            "<?php\n$callback = function () {\n    if (rand(0, 1)) {\n        return true;\n    }\n    return rand(0, 1) ? [] : 0;\n};\n$reversed = function ($item) {\n    if ($item) {\n        return 'one';\n    }\n    return 1;\n};",
            "<?php\n$callback = function (): bool|array|int {\n    if (rand(0, 1)) {\n        return true;\n    }\n    return rand(0, 1) ? [] : 0;\n};\n$reversed = function ($item): string|int {\n    if ($item) {\n        return 'one';\n    }\n    return 1;\n};",
        );
    }

    #[test]
    fn keeps_a_declared_union_in_its_order_with_null_last() {
        check(
            &tree(
                "        $a = function () {\n            return $this->replace();\n        };\n        $b = function ($input) {\n            if ($input) {\n                return null;\n            }\n            if ($input === 'xml') {\n                return new \\SimpleXMLElement($input);\n            }\n            return new \\DOMDocument();\n        };",
            ),
            &tree(
                "        $a = function (): string|array {\n            return $this->replace();\n        };\n        $b = function ($input): \\SimpleXMLElement|\\DOMDocument|null {\n            if ($input) {\n                return null;\n            }\n            if ($input === 'xml') {\n                return new \\SimpleXMLElement($input);\n            }\n            return new \\DOMDocument();\n        };",
            ),
        );
    }

    #[test]
    fn types_bool_from_a_native_bool_call() {
        check(
            &closure("", "return is_string($item);"),
            &closure(": bool", "return is_string($item);"),
        );
    }

    #[test]
    fn types_string_from_a_cast() {
        check(
            &closure("", "return (string) $item;"),
            &closure(": string", "return (string) $item;"),
        );
    }

    #[test]
    fn types_array_from_an_array_literal() {
        check(
            &closure("", "return [1, 2, 3];"),
            &closure(": array", "return [1, 2, 3];"),
        );
    }

    #[test]
    fn types_a_plainly_named_class_from_new() {
        check(
            &closure("", "return new DateTime();"),
            &closure(": \\DateTime", "return new DateTime();"),
        );
    }

    #[test]
    fn types_an_imported_class_from_new_fully_qualified() {
        // craftcms/cms src/services/OAuth.php
        check(
            "<?php\nnamespace App;\nuse craft\\oauth\\Scope;\n$callback = function () {\n    return new Scope();\n};",
            "<?php\nnamespace App;\nuse craft\\oauth\\Scope;\n$callback = function (): \\craft\\oauth\\Scope {\n    return new Scope();\n};",
        );
    }

    #[test]
    fn types_a_nullable_new_fully_qualified() {
        // craftcms/cms src/services/PersonalAccessTokens.php
        let body = "if (!$item) {\n        return null;\n    }\n    return new ScopeGroup(handle: 'mcp');";
        check(
            &format!(
                "<?php\nnamespace App;\nuse craft\\oauth\\ScopeGroup;\n$callback = function ($item) {{\n    {body}\n}};"
            ),
            &format!(
                "<?php\nnamespace App;\nuse craft\\oauth\\ScopeGroup;\n$callback = function ($item): ?\\craft\\oauth\\ScopeGroup {{\n    {body}\n}};"
            ),
        );
    }

    #[test]
    fn joins_false_and_a_string_in_order_of_appearance() {
        // craftcms/cms src/base/Element.php
        let body = "if (!$item) {\n        return false;\n    }\n    return $item . 'label';";
        check(&closure("", body), &closure(": false|string", body));
        // craftcms/cms src/elements/Asset.php
        let body = "return $item ? 'chip' . $item : false;";
        check(&closure("", body), &closure(": string|false", body));
    }

    #[test]
    fn folds_false_beside_null_into_bool_before_php_82() {
        let body = "return $item ? false : null;";
        check_on(Some(Version::new(8, 1)), &closure("", body), &closure(": ?bool", body));
        check_on(
            Some(Version::new(8, 2)),
            &closure("", body),
            &closure(": false|null", body),
        );
    }

    #[test]
    fn folds_true_and_false_beside_bool_into_bool() {
        let body = "if ($item) {\n        return true;\n    }\n    return 'one';";
        check(&closure("", body), &closure(": bool|string", body));
        let body = "if ($item) {\n        return is_string($item);\n    }\n    return $item ? false : 'one';";
        check(&closure("", body), &closure(": bool|string", body));
    }

    #[test]
    fn types_a_local_variable_by_its_last_assignment() {
        // craftcms/cms src/web/View.php
        let body =
            "$token = 'tok_' . StringHelper::randomString(10);\n    $tokens[$token] = $matches[0];\n    return $token;";
        check(
            &format!("<?php\n$callback = function (array $matches) use (&$tokens) {{\n    {body}\n}};"),
            &format!("<?php\n$callback = function (array $matches) use (&$tokens): string {{\n    {body}\n}};"),
        );
        // craftcms/cms src/services/Entries.php
        let body = "$section = new Section($result);\n    $remove($settings, $section->id);\n    return $section;";
        check(
            &format!("<?php\nuse craft\\models\\Section;\n$callback = function (array $result) {{\n    {body}\n}};"),
            &format!(
                "<?php\nuse craft\\models\\Section;\n$callback = function (array $result): \\craft\\models\\Section {{\n    {body}\n}};"
            ),
        );
    }

    #[test]
    fn types_a_local_variable_appended_to_before_the_return() {
        // craftcms/cms src/base/conditions/BaseCondition.php
        let body = "$html = Html::beginTag('li');\n    if ($item) {\n        $html .= Html::tag('span', $item);\n    }\n    $html .= Html::endTag('li');\n    return $html;";
        check(&closure("", body), &closure(": string", body));
        let body = "$html = 'x' . Html::beginTag('div');\n    if ($item) {\n        $html .= Html::tag('span', $item);\n    }\n    return $html;";
        check(&closure("", body), &closure(": string", body));
    }

    #[test]
    fn types_a_local_variable_assigned_in_the_enclosing_block() {
        // craftcms/cms src/services/ProjectConfig.php
        let body = "foreach ($item as $i => $segment) {\n        $result = $segment <=> $i;\n        if ($result !== 0) {\n            return $result;\n        }\n    }\n    return 0;";
        check(&closure("", body), &closure(": int", body));
        // craftcms/cms src/controllers/ElementSelectorModalsController.php
        let body = "$inValues = in_array($item, [1, 2]);\n    return $item ? $inValues : !$inValues;";
        check(&closure("", body), &closure(": bool", body));
    }

    #[test]
    fn leaves_a_local_variable_that_may_be_unassigned_or_changed_untouched() {
        for body in [
            // assigned on one path only
            "if ($item) {\n        $html = 'a';\n    }\n    return $html;",
            // assigned after the read
            "foreach ($item as $value) {\n        if ($value) {\n            return $html;\n        }\n        $html = 'a';\n    }\n    return 'b';",
            // a later write of another type
            "$html = 'a';\n    while ($item) {\n        if ($item > 1) {\n            return $html;\n        }\n        $html = 1;\n    }\n    return 'b';",
            // unknown value
            "$html = Html::beginTag('li');\n    return $html;",
            // passed to a call that may take it by reference
            "$html = 'a';\n    change($html);\n    return $html;",
            // bound by reference
            "$html = 'a';\n    $other = &$html;\n    $other = 1;\n    return $html;",
            "$html = 'a';\n    foreach ($item as $html) {\n    }\n    return $html;",
            // rebound unseen
            "$html = 'a';\n    extract($item);\n    return $html;",
            "$html = 'a';\n    goto end;\n    end:\n    return $html;",
            // craftcms/cms tests/unit/helpers/ComponentHelperTest.php: PHPStan reads the tag
            "/** @var Item $html */\n    $html = 'a';\n    return $html;",
        ] {
            check(&closure("", body), &closure("", body));
        }
        let source =
            "<?php\n$callback = function () use (&$html) {\n    $html = 'a';\n    run();\n    return $html;\n};";
        check(source, source);
    }

    #[test]
    fn types_a_property_of_a_variable_narrowed_by_instanceof() {
        // craftcms/cms src/elements/db/AssetQuery.php
        let volume = "<?php\nnamespace craft\\models;\n\nclass Volume\n{\n    public ?int $id = null;\n}\n";
        let body = "if (is_string($item)) {\n        $item = find($item);\n    }\n    return $item instanceof Volume ? $item->id : null;";
        check(
            &format!("{volume}$callback = function ($item) {{\n    {body}\n}};"),
            &format!("{volume}$callback = function ($item): ?int {{\n    {body}\n}};"),
        );
        // not narrowed outside the ternary, nor when the branch rebinds the variable
        for body in [
            "return $item->id;",
            "return $item instanceof Volume ? ($item = $item->id) : null;",
            "return !$item instanceof Volume ? $item->id : null;",
        ] {
            let source = format!("{volume}$callback = function ($item) {{\n    {body}\n}};");
            check(&source, &source);
        }
    }

    #[test]
    fn types_int_when_every_branch_returns_an_int() {
        check(
            &closure("", "if ($item) {\n        return 1;\n    }\n    return $item <=> 2;"),
            &closure(
                ": int",
                "if ($item) {\n        return 1;\n    }\n    return $item <=> 2;",
            ),
        );
    }

    #[test]
    fn types_a_fully_qualified_class_from_new() {
        check(
            &closure("", "return new \\DateTime();"),
            &closure(": \\DateTime", "return new \\DateTime();"),
        );
    }

    #[test]
    fn types_array_from_a_variable_holding_an_array_literal() {
        check(
            &closure("", "$items = [4, 5, 6];\n    return $items;"),
            &closure(": array", "$items = [4, 5, 6];\n    return $items;"),
        );
    }

    #[test]
    fn leaves_a_closure_that_can_fall_through_untouched() {
        check(
            &closure("", "if ($item) {\n        return 1;\n    }"),
            &closure("", "if ($item) {\n        return 1;\n    }"),
        );
    }

    #[test]
    fn types_a_union_of_returned_literals_in_their_order() {
        check(
            &closure("", "if ($item) {\n        return 1;\n    }\n    return 'one';"),
            &closure(
                ": int|string",
                "if ($item) {\n        return 1;\n    }\n    return 'one';",
            ),
        );
        check_on(
            Some(Version::new(7, 4)),
            &closure("", "if ($item) {\n        return 1;\n    }\n    return 'one';"),
            &closure("", "if ($item) {\n        return 1;\n    }\n    return 'one';"),
        );
    }

    #[test]
    fn leaves_an_unknown_value_untouched() {
        check(&closure("", "return $item;"), &closure("", "return $item;"));
    }

    #[test]
    fn leaves_a_closure_without_return_to_the_void_rule() {
        check(&closure("", "echo $item;"), &closure("", "echo $item;"));
    }

    #[test]
    fn leaves_a_generator_untouched() {
        check(
            &closure("", "yield 1;\n    return 1;"),
            &closure("", "yield 1;\n    return 1;"),
        );
    }

    #[test]
    fn only_reads_the_closure_s_own_returns() {
        check(
            &closure("", "$inner = function () {\n        return 'x';\n    };\n    return 1;"),
            &closure(
                ": int",
                "$inner = function (): string {\n        return 'x';\n    };\n    return 1;",
            ),
        );
    }

    #[test]
    fn types_a_returned_scalar_parameter() {
        check(
            r#"<?php
$callback = function (int $number) {
    return $number;
};"#,
            r#"<?php
$callback = function (int $number): int {
    return $number;
};"#,
        );
    }

    #[test]
    fn types_arithmetic_over_int_parameters() {
        check(
            r#"<?php
$callback = function (int $first, int $second) {
    return $first - $second;
};"#,
            r#"<?php
$callback = function (int $first, int $second): int {
    return $first - $second;
};"#,
        );
    }

    #[test]
    fn types_arithmetic_with_a_float_operand_as_float() {
        check(
            r#"<?php
$callback = function (int $first) {
    return $first * 1.5;
};"#,
            r#"<?php
$callback = function (int $first): float {
    return $first * 1.5;
};"#,
        );
    }

    #[test]
    fn types_a_native_method_of_a_local_new_object() {
        check(
            r#"<?php
$callback = function () {
    $date = new \DateTime('now');
    return $date->format('Y');
};"#,
            r#"<?php
$callback = function (): string {
    $date = new \DateTime('now');
    return $date->format('Y');
};"#,
        );
    }

    #[test]
    fn leaves_a_native_method_of_an_object_passed_on_untouched() {
        check(
            r#"<?php
$callback = function () {
    $date = new \DateTime('now');
    change($date);
    return $date->format('Y');
};"#,
            r#"<?php
$callback = function () {
    $date = new \DateTime('now');
    change($date);
    return $date->format('Y');
};"#,
        );
    }

    #[test]
    fn types_a_written_parameter_by_the_value_last_assigned() {
        check(
            r#"<?php
$callback = function (int $number) {
    $number = 'one';
    return $number;
};"#,
            r#"<?php
$callback = function (int $number): string {
    $number = 'one';
    return $number;
};"#,
        );
    }

    #[test]
    fn leaves_a_written_parameter_untouched() {
        check(
            r#"<?php
$callback = function (int $number) {
    if ($number > 1) {
        $number = 'one';
    }
    return $number;
};"#,
            r#"<?php
$callback = function (int $number) {
    if ($number > 1) {
        $number = 'one';
    }
    return $number;
};"#,
        );
    }

    #[test]
    fn types_a_nullable_parameter() {
        check(
            r#"<?php
$callback = function (?int $number) {
    return $number;
};"#,
            r#"<?php
$callback = function (?int $number): ?int {
    return $number;
};"#,
        );
    }

    #[test]
    fn leaves_an_implicitly_nullable_parameter_untouched() {
        check(
            r#"<?php
$callback = function (int $number = null) {
    return $number;
};"#,
            r#"<?php
$callback = function (int $number = null) {
    return $number;
};"#,
        );
    }

    #[test]
    fn leaves_a_by_reference_parameter_untouched() {
        check(
            r#"<?php
$callback = function (int &$number) {
    return $number;
};"#,
            r#"<?php
$callback = function (int &$number) {
    return $number;
};"#,
        );
    }

    #[test]
    fn types_new_parent_in_a_trait() {
        check(
            r#"<?php
trait Lazy { function make() { return static function () { return new parent(); }; } }"#,
            r#"<?php
trait Lazy { function make() { return static function (): parent { return new parent(); }; } }"#,
        );
    }

    #[test]
    fn types_new_self_in_a_class() {
        check(
            r#"<?php
class Item { function make() { return function () { return new self(); }; } }"#,
            r#"<?php
class Item { function make() { return function (): self { return new self(); }; } }"#,
        );
    }

    #[test]
    fn types_new_static_in_a_class() {
        check(
            r#"<?php
class Item { function make() { return function () { return new static(); }; } }"#,
            r#"<?php
class Item { function make() { return function (): static { return new static(); }; } }"#,
        );
    }

    #[test]
    fn leaves_new_self_outside_a_class_untouched() {
        check(
            r#"<?php
$callback = function () { return new self(); };"#,
            r#"<?php
$callback = function () { return new self(); };"#,
        );
    }

    #[test]
    fn leaves_new_static_outside_a_class_untouched() {
        check(
            r#"<?php
$callback = function () { return new static(); };"#,
            r#"<?php
$callback = function () { return new static(); };"#,
        );
    }

    #[test]
    fn types_the_class_a_test_asserts_before_returning() {
        check(
            &test_closure(
                "TestCase",
                "",
                "$this->assertInstanceOf(\\DateTime::class, $object);\n            return $object;",
            ),
            &test_closure(
                "TestCase",
                ": \\DateTime",
                "$this->assertInstanceOf(\\DateTime::class, $object);\n            return $object;",
            ),
        );
    }

    #[test]
    fn types_the_class_a_static_assertion_checks() {
        check(
            &test_closure(
                "TestCase",
                "",
                "self::assertInstanceOf(DateTime::class, $object, 'message');\n            return $object;",
            ),
            &test_closure(
                "TestCase",
                ": DateTime",
                "self::assertInstanceOf(DateTime::class, $object, 'message');\n            return $object;",
            ),
        );
    }

    #[test]
    fn leaves_a_closure_outside_a_test_case_untouched() {
        check(
            &test_closure(
                "Base",
                "",
                "$this->assertInstanceOf(DateTime::class, $object);\n            return $object;",
            ),
            &test_closure(
                "Base",
                "",
                "$this->assertInstanceOf(DateTime::class, $object);\n            return $object;",
            ),
        );
    }

    #[test]
    fn leaves_a_variable_rebound_after_the_assertion_untouched() {
        check(
            &test_closure(
                "TestCase",
                "",
                "$this->assertInstanceOf(DateTime::class, $object);\n            $object = null;\n            return $object;",
            ),
            &test_closure(
                "TestCase",
                "",
                "$this->assertInstanceOf(DateTime::class, $object);\n            $object = null;\n            return $object;",
            ),
        );
    }

    #[test]
    fn leaves_a_return_ahead_of_the_assertion_untouched() {
        check(
            &test_closure(
                "TestCase",
                "",
                "if ($object === null) {\n                return $object;\n            }\n            $this->assertInstanceOf(DateTime::class, $object);\n            return $object;",
            ),
            &test_closure(
                "TestCase",
                "",
                "if ($object === null) {\n                return $object;\n            }\n            $this->assertInstanceOf(DateTime::class, $object);\n            return $object;",
            ),
        );
    }

    #[test]
    fn leaves_an_assertion_on_another_variable_untouched() {
        check(
            &test_closure(
                "TestCase",
                "",
                "$this->assertInstanceOf(DateTime::class, $other);\n            return $object;",
            ),
            &test_closure(
                "TestCase",
                "",
                "$this->assertInstanceOf(DateTime::class, $other);\n            return $object;",
            ),
        );
    }

    #[test]
    fn leaves_a_string_class_name_untouched() {
        check(
            &test_closure(
                "TestCase",
                "",
                "$this->assertInstanceOf('DateTime', $object);\n            return $object;",
            ),
            &test_closure(
                "TestCase",
                "",
                "$this->assertInstanceOf('DateTime', $object);\n            return $object;",
            ),
        );
    }

    #[test]
    fn skips_static_below_php80() {
        let source = "<?php\nclass Item { function make() { return function () { return new static(); }; } }";
        check_on(Some(Version::new(7, 4)), source, source);
    }

    #[test]
    fn skips_object_below_php72() {
        let source = closure("", "return (object) $item;");
        check_on(Some(Version::new(7, 1)), &source, &source);
    }

    #[test]
    fn types_this_property() {
        let source = r#"<?php
namespace App;

class Holder
{
    private ?Item $item = null;

    public function callback(): \Closure
    {
        return function () {
            return $this->item;
        };
    }

    public static function staticCallback(): \Closure
    {
        return function () {
            return $this->item;
        };
    }
}"#;
        let expected = r#"<?php
namespace App;

class Holder
{
    private ?Item $item = null;

    public function callback(): \Closure
    {
        return function (): ?\App\Item {
            return $this->item;
        };
    }

    public static function staticCallback(): \Closure
    {
        return function () {
            return $this->item;
        };
    }
}"#;
        check(source, expected);
    }
}
