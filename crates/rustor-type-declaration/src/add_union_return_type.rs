//! Adds a union return type to a method or function whose returns yield two
//! or more different types: literals, `new` of a named or anonymous class - or
//! a local assigned one and mentioned nowhere else but in later returns - a
//! known native function call, a natively typed parameter never written nor
//! passed on, or a local first assigned by a top-level statement whose every
//! write holds one of these, a cast or a call of a `$this` method declaring its
//! return type. Members keep their order of appearance, with null last; one
//! type next to null is left to the nullable rules. `true` joins a union from
//! PHP 8.2 and folds into `bool` before it, and an intersection joins from PHP
//! 8.2 too. Requires PHP 8.0+.
//!
//! A public or protected method is held back when its hierarchy cannot be
//! proven; as in Rector, an override in a subclass holds nothing back.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use php_parser::ast::{ExprAssign, ExprNew, ExprVariable, Node, Parameter, StmtReturn};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::flow::TypeMap;
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::infer;
use rustor_base::rule::internal::methodreturn;
use rustor_base::rule::internal::nativefunction;
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name, is_return_type_forbidden, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::variablescope::{count_variable, has_hidden_access};

/// Types methods and functions returning several types.
#[derive(Default)]
pub struct AddUnionReturnType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
    signatures: Option<Arc<Collector>>,
}

impl AddUnionReturnType {
    /// Resolves the hierarchy against class_registry so a parent declared in
    /// another file is read. Without one only same-file classes are visible.
    pub fn with_registry(php_version: Option<Version>, class_registry: Option<Arc<Registry>>) -> Self {
        AddUnionReturnType {
            php_version,
            class_registry,
            signatures: None,
        }
    }

    /// Also types what the project's signatures prove a method call returns.
    pub fn with_signatures(mut self, signatures: Arc<Collector>) -> Self {
        self.signatures = Some(signatures);
        self
    }

    fn below(&self, major: u64, minor: u64) -> bool {
        self.php_version
            .is_some_and(|version| version.less(&Version::new(major, minor)))
    }
}

impl Rule for AddUnionReturnType {
    fn name(&self) -> &'static str {
        "add-union-return-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self.below(8, 0) {
            return false;
        }
        let built;
        let class_registry = match &self.class_registry {
            Some(class_registry) => class_registry.as_ref(),
            None => {
                built = methodreturn::file_registry(root);
                &built
            }
        };
        let public_protected_gate = methodreturn::public_protected_gate(root, class_registry);
        let class_methods = class_methods(root);
        let no_methods = ThisMethods::new();
        // only a composite, a call, a local or a property needs what infer proves
        let mut needs_inference = false;
        inspect(root, &mut |node| {
            if let Node::StmtReturn(statement) = node
                && let Some(expr) = &statement.expr
                && (matches!(
                    expr,
                    Node::ExprTernary(_)
                        | Node::ExprMatch(_)
                        | Node::ExprBinaryCoalesce(_)
                        | Node::ExprMethodCall(_)
                        | Node::ExprStaticCall(_)
                        | Node::ExprFunctionCall(_)
                        | Node::ExprVariable(_)
                        | Node::ExprPropertyFetch(_)
                        | Node::ExprBinaryPlus(_)
                        | Node::ExprBinaryMinus(_)
                        | Node::ExprBinaryMul(_)
                        | Node::ExprBinaryDiv(_)
                        | Node::ExprUnaryMinus(_)
                ) || nativefunction::replacing_return_type(expr).is_some())
            {
                needs_inference = true;
            }
            !needs_inference
        });
        let inferred = Rc::new(if needs_inference {
            infer::returned_members(root, context, Some(class_registry), self.signatures.as_deref())
        } else {
            HashMap::new()
        });
        let inferred = || Rc::clone(&inferred);
        let flow = context.types(root, self.signatures.as_deref());

        let mut changed = false;
        inspect_mut(root, &mut |node| {
            match node {
                Node::StmtClassMethod(method) => {
                    if method.return_type.is_some()
                        || is_return_type_forbidden(method)
                        || !(has_modifier(method, "private") || public_protected_gate(method))
                    {
                        return true;
                    }
                    let Some(Node::StmtStmtList(list)) = &method.stmt else {
                        return true;
                    };
                    let this_methods = class_methods
                        .get(&std::ptr::from_ref(&**method).cast())
                        .map_or(&no_methods, |methods| &**methods);
                    let body = Body {
                        statements: list.stmts.as_deref().unwrap_or_default(),
                        params: method.params.as_deref().unwrap_or_default(),
                        this_methods,
                        inferred: &inferred,
                        flow: &flow,
                    };
                    if let Some(type_name) = self.resolve(&body) {
                        changed = true;
                        methodreturn::add_type(context.arena, method, &type_name);
                    }
                }
                Node::StmtFunction(function) => {
                    if function.return_type.is_some() {
                        return true;
                    }
                    let body = Body {
                        statements: function.stmts.as_deref().unwrap_or_default(),
                        params: function.params.as_deref().unwrap_or_default(),
                        this_methods: &no_methods,
                        inferred: &inferred,
                        flow: &flow,
                    };
                    if let Some(type_name) = self.resolve(&body) {
                        changed = true;
                        function.return_type = Some(methodreturn::type_identifier(context.arena, &type_name));
                    }
                }
                _ => {}
            }
            true
        });
        changed
    }
}

/// The members each method of a class declares as its return type, by
/// lowercased name; None for a type no union may take.
type ThisMethods = HashMap<String, Option<Vec<Member>>>;

/// Maps each class method, by address, to the return types its class's
/// methods declare.
fn class_methods(root: &Node<'_>) -> HashMap<*const (), Rc<ThisMethods>> {
    let mut methods = HashMap::new();
    inspect(root, &mut |node| {
        let Node::StmtClass(class) = node else {
            return true;
        };
        let mut return_types = ThisMethods::new();
        let class_methods: Vec<_> = class
            .stmts
            .iter()
            .flatten()
            .filter_map(|statement| match statement {
                Node::StmtClassMethod(method) => Some(&**method),
                _ => None,
            })
            .collect();
        for method in &class_methods {
            if let (Some(name), Some(return_type)) = (
                identifier_name(method.name.as_ref()),
                methodreturn::declared_return_type(method.return_type.as_ref()),
            ) {
                return_types.insert(name.to_lowercase(), this_call_members(return_type));
            }
        }
        let return_types = Rc::new(return_types);
        for method in class_methods {
            methods.insert(std::ptr::from_ref(method).cast(), Rc::clone(&return_types));
        }
        true
    });
    methods
}

/// The members a `$this->name()` call returns: the declared type, which an
/// override may only narrow.
fn this_call_members(return_type: &Node<'_>) -> Option<Vec<Member>> {
    let members = type_members(return_type)?;
    let unsupported = members
        .iter()
        .any(|member| ["mixed", "void", "never", "static"].contains(&member.key.as_str()));
    (!unsupported).then_some(members)
}

/// One type of the union: its text as declared, and the key two spellings of
/// the same type share.
#[derive(Clone)]
struct Member {
    text: String,
    key: String,
    class_like: bool,
    intersection: bool,
}

fn builtin(type_name: &str) -> Member {
    Member {
        text: type_name.to_string(),
        key: type_name.to_string(),
        class_like: false,
        intersection: false,
    }
}

/// A function body as its statement list, with the parameters and the class
/// methods it may call through `$this`.
struct Body<'t, 'a> {
    statements: &'t [Node<'a>],
    params: &'t [Node<'a>],
    this_methods: &'t ThisMethods,
    /// What [`infer`] proves each returned expression holds, by address.
    inferred: &'t dyn Fn() -> Rc<HashMap<usize, infer::Members>>,
    flow: &'t TypeMap,
}

impl<'t, 'a> Body<'t, 'a> {
    fn returns(statements: &'t [Node<'a>]) -> Vec<&'t StmtReturn<'a>> {
        statements.iter().flat_map(methodreturn::collect_returns).collect()
    }

    fn is_written(&self, name: &str) -> bool {
        self.statements
            .iter()
            .any(|statement| methodreturn::is_written(statement, name))
    }

    fn body_write_count(&self, name: &str) -> usize {
        self.statements
            .iter()
            .map(|statement| methodreturn::body_write_count(statement, name))
            .sum()
    }

    fn has_hidden_access(&self) -> bool {
        self.statements.iter().any(has_hidden_access)
    }

    fn count_variable(&self, name: &str) -> usize {
        self.statements
            .iter()
            .map(|statement| count_variable(statement, name))
            .sum()
    }

    /// Whether the variable is handed to any call, which might take it by
    /// reference and rebind it.
    fn passed_as_argument(&self, name: &str) -> bool {
        let mut passed = false;
        for statement in self.statements {
            inspect(statement, &mut |node| {
                if let Node::Argument(argument) = node
                    && let Some(Node::ExprVariable(variable)) = &argument.expr
                    && identifier_name(variable.name.as_ref()) == Some(name)
                {
                    passed = true;
                }
                !passed
            });
        }
        passed
    }

    fn parameter(&self, name: &str) -> Option<&'t Parameter<'a>> {
        self.params.iter().find_map(|parameter| match parameter {
            Node::Parameter(parameter) if is_variable_named(parameter.var.as_ref(), name) => Some(&**parameter),
            _ => None,
        })
    }
}

impl AddUnionReturnType {
    /// The union every return of the body yields, when the body always
    /// returns, never yields, and its returns join two or more types besides
    /// null.
    fn resolve(&self, body: &Body<'_, '_>) -> Option<String> {
        let returns = Body::returns(body.statements);
        if returns.is_empty()
            || body.statements.iter().any(methodreturn::contains_yield)
            || !body.statements.last().is_some_and(methodreturn::always_returns)
        {
            return None;
        }
        if returns_distinct_arrays(&returns, body.flow) {
            return Some("array".to_string());
        }
        let mut members = Vec::new();
        for return_node in returns {
            members.extend(self.classify(return_node.expr.as_ref()?, body)?);
        }
        self.join(members)
    }

    /// The types one returned expression may hold.
    fn classify(&self, expr: &Node<'_>, body: &Body<'_, '_>) -> Option<Vec<Member>> {
        let inferred = || {
            let inferred = (body.inferred)();
            let members = inferred.get(&std::ptr::from_ref(expr).addr())?;
            Some(members.iter().map(|member| inferred_member(member)).collect())
        };
        // the flow pass orders the types of a local as PHPStan does
        if matches!(expr, Node::ExprVariable(_)) {
            return inferred().or_else(|| self.classify_syntax(expr, body));
        }
        self.classify_syntax(expr, body).or_else(inferred)
    }

    fn classify_syntax(&self, expr: &Node<'_>, body: &Body<'_, '_>) -> Option<Vec<Member>> {
        match expr {
            Node::ExprConstFetch(node) => {
                let Some(Node::Name(name)) = &node.r#const else {
                    return None;
                };
                let Some([Node::NamePart(part)]) = name.parts.as_deref() else {
                    return None;
                };
                let lowered = text(part.value).to_lowercase();
                ["true", "false", "null"]
                    .contains(&lowered.as_str())
                    .then(|| vec![builtin(&lowered)])
            }
            Node::ExprNew(node) => classify_new(node),
            Node::ExprVariable(variable) => {
                if let Some(assigned) = assigned_new(variable, body) {
                    return classify_new(assigned);
                }
                if let Some(members) = classify_parameter(variable, body) {
                    return Some(members);
                }
                self.classify_assigned(variable, body)
            }
            Node::ExprMethodCall(call) => {
                let Some(Node::ExprVariable(variable)) = &call.var else {
                    return None;
                };
                if identifier_name(variable.name.as_ref()) != Some("$this") {
                    return None;
                }
                let name = identifier_name(call.method.as_ref())?;
                body.this_methods.get(&name.to_lowercase())?.clone()
            }
            Node::ExprFunctionCall(_) => nativefunction::return_type(expr).map(|type_name| vec![builtin(type_name)]),
            _ => methodreturn::expression_type(expr).map(|type_name| vec![builtin(type_name)]),
        }
    }

    /// Types a returned local by the values its writes hold: first mentioned
    /// by a top-level `$name = value;` statement, only plain assignments write
    /// it, every return of it comes after its last write, and it is never
    /// handed to a call. A later top-level write replaces the values before it.
    fn classify_assigned(&self, variable: &ExprVariable<'_>, body: &Body<'_, '_>) -> Option<Vec<Member>> {
        let name = identifier_name(variable.name.as_ref())?;
        let position = variable.position?;
        if body.has_hidden_access() || body.passed_as_argument(name) || body.parameter(name).is_some() {
            return None;
        }

        let mut assigns: Vec<&ExprAssign<'_>> = Vec::new();
        let mut top_level: HashSet<*const ()> = HashSet::new();
        let mut first_mention = true;
        for statement in body.statements {
            let top_assign = match statement {
                Node::StmtExpression(expression) => match &expression.expr {
                    Some(Node::ExprAssign(assign)) => Some(&**assign),
                    _ => None,
                },
                _ => None,
            };
            if let Some(assign) = top_assign {
                top_level.insert(std::ptr::from_ref(assign).cast());
            }
            if first_mention && count_variable(statement, name) > 0 {
                if !top_assign.is_some_and(|assign| is_variable_named(assign.var.as_ref(), name)) {
                    return None;
                }
                first_mention = false;
            }
            inspect(statement, &mut |node| {
                if let Node::ExprAssign(assign) = node
                    && is_variable_named(assign.var.as_ref(), name)
                {
                    assigns.push(assign);
                }
                true
            });
        }
        if assigns.is_empty() || body.body_write_count(name) != assigns.len() {
            return None;
        }
        let last_write = assigns.last()?.position?;
        if position.start_pos < last_write.end_pos {
            return None;
        }

        let mut members = Vec::new();
        for assign in assigns {
            let expr = assign.expr.as_ref()?;
            if matches!(expr, Node::ExprVariable(_)) {
                return None;
            }
            let assigned = self.classify(expr, body)?;
            if top_level.contains(&std::ptr::from_ref(assign).cast()) {
                members.clear();
            }
            members.extend(assigned);
        }
        Some(members)
    }

    /// Renders the members as one union, in order of appearance with null
    /// last, when they hold two or more types besides null and PHP accepts
    /// them side by side.
    fn join(&self, members: Vec<Member>) -> Option<String> {
        let mut unique = Vec::new();
        let mut seen = HashSet::new();
        let mut has_null = false;
        for current in members {
            match current.key.as_str() {
                "mixed" | "void" | "never" | "iterable" | "self" | "parent" => return None,
                "null" => {
                    has_null = true;
                    continue;
                }
                _ => {}
            }
            if seen.insert(current.key.clone()) {
                unique.push(current);
            }
        }

        let mut unique = self.fold_booleans(unique, &seen);

        // every class is an object, and PHP rejects a class next to `object`
        if seen.contains("object") {
            let folded: Vec<Member> = unique.iter().filter(|current| !current.class_like).cloned().collect();
            // objects of several classes join into plain `object`
            if folded.len() == 1 && unique.len() > 1 && !has_null {
                return Some("object".to_string());
            }
            unique = folded;
        }

        let intersections = unique.iter().filter(|current| current.intersection).count();
        let classes = unique
            .iter()
            .filter(|current| !current.intersection && current.class_like)
            .count();
        // an intersection next to another class may repeat one of its members
        if intersections > 1 || (intersections == 1 && classes > 0) {
            return None;
        }
        if intersections == 1 && self.below(8, 2) {
            return None;
        }

        // one type, or one type and null, is left to the single-type rules
        if unique.len() < 2 {
            return None;
        }
        let mut texts: Vec<&str> = unique.iter().map(|current| current.text.as_str()).collect();
        if has_null {
            texts.push("null");
        }
        Some(texts.join("|"))
    }

    /// Joins true and false into bool, as does bool next to either. Before
    /// PHP 8.2 `true` cannot stand in a union, so it widens to bool too.
    fn fold_booleans(&self, members: Vec<Member>, seen: &HashSet<String>) -> Vec<Member> {
        let true_allowed = !self.below(8, 2);
        let to_bool = seen.contains("bool")
            || (seen.contains("true") && seen.contains("false"))
            || (seen.contains("true") && !true_allowed);
        if !to_bool {
            return members;
        }
        // bool stands where the last of them stood, as PHPStan joins them
        let is_boolean = |member: &Member| ["true", "false", "bool"].contains(&member.key.as_str());
        let last = members.iter().rposition(is_boolean);
        let mut folded = Vec::new();
        for (position, current) in members.into_iter().enumerate() {
            if Some(position) == last {
                folded.push(builtin("bool"));
            } else if !is_boolean(&current) {
                folded.push(current);
            }
        }
        folded
    }
}

/// What PHPStan tells apart among the arrays a body returns.
#[derive(Default)]
struct ArrayKinds {
    empty_literal: bool,
    filled_literal: bool,
    /// A call, or a value of any type an `is_array()` check narrows: an array PHPStan knows no items of.
    open: bool,
    /// An array PHPStan may read as any of the others.
    unknown: bool,
}

/// Whether every return yields an array and PHPStan reads at least two different array types among them, which
/// Rector's union of the returned types prints as `array`.
fn returns_distinct_arrays(returns: &[&StmtReturn<'_>], flow: &TypeMap) -> bool {
    let mut kinds = ArrayKinds::default();
    for statement in returns {
        let Some(expr) = &statement.expr else {
            return false;
        };
        if !methodreturn::is_proven_array(expr, flow) {
            return false;
        }
        array_kinds(expr, flow, &mut kinds);
    }
    let literal = kinds.empty_literal || kinds.filled_literal;
    !kinds.unknown && ((kinds.empty_literal && kinds.filled_literal) || (kinds.open && literal))
}

fn array_kinds(expr: &Node<'_>, flow: &TypeMap, kinds: &mut ArrayKinds) {
    match expr {
        Node::ExprBrackets(node) => match &node.expr {
            Some(inner) => array_kinds(inner, flow, kinds),
            None => kinds.unknown = true,
        },
        Node::ExprTernary(node) => {
            let (Some(if_true), Some(if_false)) = (&node.if_true, &node.if_false) else {
                kinds.unknown = true;
                return;
            };
            if is_narrowed_by_is_array(node.cond.as_ref(), if_true, flow) {
                kinds.open = true;
            } else {
                array_kinds(if_true, flow, kinds);
            }
            array_kinds(if_false, flow, kinds);
        }
        Node::ExprArray(array) => match array.items.as_deref() {
            None | Some([]) => kinds.empty_literal = true,
            Some(items)
                if items
                    .iter()
                    .enumerate()
                    .all(|(index, item)| is_plain_item(item, index + 1 == items.len())) =>
            {
                kinds.filled_literal = true;
            }
            Some(_) => kinds.unknown = true,
        },
        Node::ExprFunctionCall(_) | Node::ExprMethodCall(_) | Node::ExprStaticCall(_) => kinds.open = true,
        _ => kinds.unknown = true,
    }
}

/// Whether the condition is `is_array($value)` of a value of any type, and the branch reads that variable.
fn is_narrowed_by_is_array(cond: Option<&Node<'_>>, branch: &Node<'_>, flow: &TypeMap) -> bool {
    let Some(Node::ExprFunctionCall(call)) = cond else {
        return false;
    };
    let Some([Node::Argument(argument)]) = call.args.as_deref() else {
        return false;
    };
    let (Some(checked @ Node::ExprVariable(variable)), Node::ExprVariable(read)) = (&argument.expr, branch) else {
        return false;
    };
    funccall::single_name_part(call.function.as_ref())
        .is_some_and(|part| text(part.value).eq_ignore_ascii_case("is_array"))
        && identifier_name(variable.name.as_ref()).is_some()
        && identifier_name(variable.name.as_ref()) == identifier_name(read.name.as_ref())
        && flow.bound(checked).is_none()
}

/// Whether the array item has a value of its own and no key, or a literal one.
fn is_plain_item(item: &Node<'_>, is_last: bool) -> bool {
    let Node::ExprArrayItem(item) = item else {
        return false;
    };
    // a trailing comma parses as a last item without a value
    item.ampersand_tkn.is_none()
        && item.ellipsis_tkn.is_none()
        && (item.val.is_some() || (is_last && item.key.is_none()))
        && matches!(item.key, None | Some(Node::ScalarString(_) | Node::ScalarLnumber(_)))
}

/// A member [`infer`] spells, a class with a leading backslash.
fn inferred_member(member: &str) -> Member {
    if member.contains('&') {
        let type_text = format!("({member})");
        return Member {
            key: type_text.to_lowercase(),
            text: type_text,
            class_like: true,
            intersection: true,
        };
    }
    match member.strip_prefix('\\') {
        Some(class_name) => Member {
            text: member.to_string(),
            key: class_name.to_lowercase(),
            class_like: true,
            intersection: false,
        },
        None => builtin(member),
    }
}

/// Reads the members of a type written as text; None for an intersection or a class not fully qualified.
fn added_type_members(type_text: &str) -> Option<Vec<Member>> {
    let (nullable, type_text) = match type_text.strip_prefix('?') {
        Some(rest) => (true, rest),
        None => (false, type_text),
    };
    let names = type_text.split('|').chain(nullable.then_some("null"));
    names
        .map(|name| {
            let is_builtin = [
                "int", "float", "string", "bool", "false", "true", "array", "null", "callable", "iterable", "object",
            ]
            .contains(&name);
            (is_builtin || (name.starts_with('\\') && !name.contains('&'))).then(|| inferred_member(name))
        })
        .collect()
}

fn is_variable_named(node: Option<&Node<'_>>, name: &str) -> bool {
    matches!(node, Some(Node::ExprVariable(variable)) if identifier_name(variable.name.as_ref()) == Some(name))
}

/// Types `new Foo()` by its fully qualified name, an anonymous class by the
/// one interface it implements, or `object`.
fn classify_new(node: &ExprNew<'_>) -> Option<Vec<Member>> {
    match node.class.as_ref()? {
        Node::StmtClass(class) => {
            let implements = class.implements.as_deref().unwrap_or_default();
            match (class.extends.is_some(), implements) {
                (false, [interface]) => class_member(interface),
                (false, []) => Some(vec![builtin("object")]),
                _ => None,
            }
        }
        class => class_member(class),
    }
}

fn class_member(name_node: &Node<'_>) -> Option<Vec<Member>> {
    if !matches!(name_node, Node::Name(_) | Node::NameFullyQualified(_)) {
        return None;
    }
    let full_name = resolved_name(name_node)?.trim_start_matches('\\');
    let key = full_name.to_lowercase();
    if ["self", "static", "parent", ""].contains(&key.as_str()) {
        return None;
    }
    Some(vec![Member {
        text: format!("\\{full_name}"),
        key,
        class_like: true,
        intersection: false,
    }])
}

/// Types a returned parameter by its native type, when the body never writes
/// it nor hands it to a call that might take it by reference.
fn classify_parameter(variable: &ExprVariable<'_>, body: &Body<'_, '_>) -> Option<Vec<Member>> {
    let name = identifier_name(variable.name.as_ref())?;
    let parameter = body.parameter(name)?;
    let parameter_type = parameter.r#type.as_ref()?;
    if parameter.ampersand_tkn.is_some() || parameter.variadic_tkn.is_some() {
        return None;
    }
    if body.is_written(name) || body.has_hidden_access() || body.passed_as_argument(name) {
        return None;
    }
    let mut members = type_members(parameter_type)?;
    if is_null_constant(parameter.default_value.as_ref()) {
        members.push(builtin("null"));
    }
    Some(members)
}

/// The `new` a local holds when a `$name = new ...;` statement straight in
/// the body is its only mention but returns in the statements after it.
fn assigned_new<'t, 'a>(variable: &ExprVariable<'_>, body: &Body<'t, 'a>) -> Option<&'t ExprNew<'a>> {
    let name = identifier_name(variable.name.as_ref())?;
    if body.parameter(name).is_some() || body.has_hidden_access() {
        return None;
    }
    for (index, statement) in body.statements.iter().enumerate() {
        let Node::StmtExpression(expression) = statement else {
            continue;
        };
        let Some(Node::ExprAssign(assign)) = &expression.expr else {
            continue;
        };
        let Some(Node::ExprNew(new_expr)) = &assign.expr else {
            continue;
        };
        if !is_variable_named(assign.var.as_ref(), name) {
            continue;
        }
        let returns_after = Body::returns(&body.statements[index + 1..])
            .iter()
            .filter(|return_node| is_variable_named(return_node.expr.as_ref(), name))
            .count();
        if returns_after == 0 || body.count_variable(name) != 1 + returns_after {
            return None;
        }
        return Some(new_expr);
    }
    None
}

/// Splits a declared type into union members.
fn type_members(type_node: &Node<'_>) -> Option<Vec<Member>> {
    match type_node {
        Node::Nullable(node) => {
            let mut members = type_members(node.expr.as_ref()?)?;
            members.push(builtin("null"));
            Some(members)
        }
        Node::Union(node) => {
            let mut members = Vec::new();
            for part in node.types.iter().flatten() {
                members.extend(type_members(part)?);
            }
            Some(members)
        }
        Node::Intersection(_) => {
            let mut type_text = methodreturn::type_text(type_node)?;
            if !type_text.starts_with('(') {
                type_text = format!("({type_text})");
            }
            Some(vec![Member {
                key: type_text.to_lowercase(),
                text: type_text,
                class_like: true,
                intersection: true,
            }])
        }
        // a type an earlier rule of this run added is one identifier, `string|false` or `\Foo` whole
        Node::Identifier(node) if text(node.value).contains(['|', '?', '&', '\\']) => {
            added_type_members(text(node.value))
        }
        Node::Identifier(node) => Some(vec![builtin(&text(node.value).to_lowercase())]),
        Node::Name(_) | Node::NameFullyQualified(_) => {
            let type_text = methodreturn::type_text(type_node)?;
            let lowered = type_text.to_lowercase();
            if [
                "int", "float", "string", "bool", "false", "true", "array", "null", "callable", "iterable", "object",
                "mixed", "void", "never",
            ]
            .contains(&lowered.as_str())
            {
                return Some(vec![builtin(&lowered)]);
            }
            let full_name = resolved_name(type_node)?.trim_start_matches('\\');
            let key = full_name.to_lowercase();
            if ["self", "static", "parent"].contains(&key.as_str()) {
                return None;
            }
            Some(vec![Member {
                text: type_text,
                key,
                class_like: true,
                intersection: false,
            }])
        }
        _ => None,
    }
}

fn is_null_constant(node: Option<&Node<'_>>) -> bool {
    let Some(Node::ExprConstFetch(constant)) = node else {
        return false;
    };
    let Some(Node::Name(name)) = &constant.r#const else {
        return false;
    };
    matches!(name.parts.as_deref(), Some([Node::NamePart(part)]) if text(part.value).eq_ignore_ascii_case("null"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn method(signature: &str, body: &str) -> String {
        format!("<?php\nfinal class SomeClass\n{{\n    {signature}\n    {{\n        {body}\n    }}\n}}")
    }

    fn check_on(php_version: Option<Version>, source: &str, expected: &str) {
        assert_rule(&AddUnionReturnType::with_registry(php_version, None), source, expected);
    }

    fn check(source: &str, expected: &str) {
        check_on(Some(Version::new(8, 0)), source, expected);
    }

    #[test]
    fn types_a_new_of_the_class_string_a_subclass_check_proves() {
        let body = "if (is_string($scope) && is_subclass_of($scope, \\Countable::class)) {\n            return new $scope;\n        }\n        if ($scope instanceof \\Closure) {\n            return $scope;\n        }\n        throw new \\InvalidArgumentException('x');";
        check(
            &method("public function make($scope)", body),
            &method("public function make($scope): \\Countable|\\Closure", body),
        );
    }

    #[test]
    fn types_arithmetic_as_phpstan_reads_its_native_type() {
        let cases = [
            ("return $a + 1;", ": int|float"),
            ("return $a + $b;", ": float|int|array"),
            ("return $a - $b;", ": int|float"),
            ("return $a * 2;", ": int|float"),
            ("return $a / $b;", ": int|float"),
            ("return $i / 2;", ": int|float"),
            ("return $i + $a;", ": int|float"),
            ("return -$a;", ": int|float"),
            ("return $i - $a + 3;", ": int|float"),
            ("return $a + $b + $c;", ": float|int|array"),
            // one type is left to the numeric rules
            ("return $i + 1;", ""),
            ("return $f + $a;", ""),
            // an array operand adds an array or fails
            ("return [] + $a;", ""),
            ("return ($a ?? []) + $b;", ": float|int|array"),
            // max() and min() join the numbers of their arguments, the int first
            ("return max(0, $a - $b);", ": int|float"),
            ("return min($a * 2, 10);", ": int|float"),
            ("return max($f, $i);", ": int|float"),
            ("return max(0, $a);", ""),
            ("return max([$a, $b]);", ""),
        ];
        for (body, return_type) in cases {
            check(
                &method("public function run($a, $b, $c, int $i, float $f)", body),
                &method(
                    &format!("public function run($a, $b, $c, int $i, float $f){return_type}"),
                    body,
                ),
            );
        }
    }

    #[test]
    fn leaves_max_of_a_method_documented_as_a_number_untouched() {
        let source = |run: &str, ticks: &str| {
            format!(
                "<?php\nfinal class SomeClass\n{{\n    public function run(int $i){run}\n    {{\n        return max(0, $i - $this->now());\n    }}\n\n    public function ticks(int $i){ticks}\n    {{\n        return max(0, $i - $this->free());\n    }}\n\n    /** @return int */\n    private function now()\n    {{\n        return $GLOBALS['now'];\n    }}\n\n    private function free()\n    {{\n        return $GLOBALS['free'];\n    }}\n}}"
            )
        };
        // PHPStan reads `max(0, int - int)` with the docblock, `int|float` only without it
        check(&source("", ""), &source("", ": int|float"));
    }

    fn check_php82(source: &str, expected: &str) {
        check_on(Some(Version::new(8, 2)), source, expected);
    }

    #[test]
    fn types_null_a_class_and_an_array_null_last() {
        check(
            &method(
                "public function run($a, $b)",
                "if ($a) {\n            return null;\n        }\n        if ($b) {\n            return new DateTime('now');\n        }\n        return [];",
            ),
            &method(
                "public function run($a, $b): \\DateTime|array|null",
                "if ($a) {\n            return null;\n        }\n        if ($b) {\n            return new DateTime('now');\n        }\n        return [];",
            ),
        );
    }

    #[test]
    fn types_a_replacing_call_by_its_subject() {
        for (signature, typed) in [
            (
                "public function run($a, $s)",
                "public function run($a, $s): array|string|null",
            ),
            (
                "public function run($a, array|string $s)",
                "public function run($a, array|string $s): string|array|null",
            ),
        ] {
            let body = "if ($a) {\n            return null;\n        }\n        return str_replace('a', 'b', $s);";
            let source = method(signature, body);
            let mut signatures = Collector::new();
            rustor_base::testing::with_root(&source, |_, root| signatures.collect(root));
            assert_rule(
                &AddUnionReturnType::with_registry(Some(Version::new(8, 0)), None)
                    .with_signatures(Arc::new(signatures)),
                &source,
                &method(typed, body),
            );
        }
    }

    #[test]
    fn types_arrays_phpstan_tells_apart_as_one_array() {
        let bodies = [
            "if (is_null($value)) {\n            return [];\n        }\n        return is_array($value) ? $value : [$value];",
            "if ($value === '') {\n            return [];\n        }\n        $value = json_decode($value);\n        return is_array($value) ? $value : [];",
            "if ($value) {\n            return [\n                $value,\n                1,\n            ];\n        }\n        return explode('@', $value, 2);",
        ];
        for body in bodies {
            check(
                &method("public function run($value)", body),
                &method("public function run($value): array", body),
            );
        }
    }

    #[test]
    fn leaves_arrays_phpstan_may_read_as_one_type_untouched() {
        let bodies = [
            "if ($value) {\n            return $items;\n        }\n        return array_merge($items, $items);",
            "if ($value) {\n            return [];\n        }\n        $items['value'] = $value;\n        return $items;",
            "$value = [];\n        return is_array($value) ? $value : [];",
            "if ($value) {\n            return [...$items];\n        }\n        return array_merge($items, $items);",
        ];
        for body in bodies {
            let source = method("public function run($value, array $items)", body);
            check(&source, &source);
        }
    }

    #[test]
    fn types_false_and_a_native_string_function() {
        check(
            &method(
                "public function run($value)",
                "if ($value) {\n            return false;\n        }\n        return substr('warning', 1);",
            ),
            &method(
                "public function run($value): false|string",
                "if ($value) {\n            return false;\n        }\n        return substr('warning', 1);",
            ),
        );
    }

    #[test]
    fn puts_the_array_both_branches_hold_last() {
        check(
            &method(
                "public function run($value)",
                "return $value ? preg_split('/,/', $value) : [$value];",
            ),
            &method(
                "public function run($value): false|array",
                "return $value ? preg_split('/,/', $value) : [$value];",
            ),
        );
    }

    #[test]
    fn types_a_string_parameter_a_branch_decodes() {
        let body = "if ($value) {\n            $key = base64_decode($key);\n        }\n        return $key;";
        check(
            &method("public function run(string $key, $value)", body),
            &method("public function run(string $key, $value): string|false", body),
        );
    }

    #[test]
    fn leaves_a_decoded_string_returned_on_its_own_untouched() {
        let body = "if ($value) {\n            return base64_decode($value);\n        }\n        return 1;";
        check(
            &method("public function run($value)", body),
            &method("public function run($value)", body),
        );
    }

    #[test]
    fn widens_true_to_bool_before_php_8_2() {
        check(
            &method(
                "private function run($value)",
                "if ($value) {\n            return true;\n        }\n        return 'no';",
            ),
            &method(
                "private function run($value): bool|string",
                "if ($value) {\n            return true;\n        }\n        return 'no';",
            ),
        );
    }

    #[test]
    fn joins_a_typed_parameter() {
        check(
            &method(
                "public function run(callable $a)",
                "if (rand(0, 1)) {\n            return $a;\n        }\n        return [];",
            ),
            &method(
                "public function run(callable $a): callable|array",
                "if (rand(0, 1)) {\n            return $a;\n        }\n        return [];",
            ),
        );
    }

    #[test]
    fn types_a_value_of_any_type_a_check_proves_falsy() {
        let falsy = "false|int|float|string|array|null";
        let cases = [
            (
                "public function run($value)",
                "if ($value) {\n            throw new \\RuntimeException();\n        }\n        return $value;",
                falsy.to_string(),
            ),
            (
                "public function run($value)",
                "if (! $value) {\n            return $value;\n        }\n        return 1;",
                falsy.to_string(),
            ),
            (
                "public function run($value)",
                "if ($value) {\n            return 'a';\n        }\n        return $value;",
                "string|false|int|float|array|null".to_string(),
            ),
            (
                "public function run($value)",
                "if ($value && ! $value instanceof \\Countable) {\n            throw new \\RuntimeException();\n        }\n        return $value;",
                "false|int|float|string|array|\\Countable|null".to_string(),
            ),
        ];
        for (signature, body, union) in cases {
            check(
                &method(signature, body),
                &method(&format!("{signature}: {union}"), body),
            );
        }
        // a declared type is narrowed as before
        let body = "if ($value) {\n            throw new \\RuntimeException();\n        }\n        return $value;";
        check(
            &method("public function run(?string $value)", body),
            &method("public function run(?string $value)", body),
        );
    }

    #[test]
    fn types_a_ternary_by_the_branch_that_holds_the_other() {
        check(
            &method(
                "public function run(string $a, \\Countable|string $b)",
                "return rand(0, 1) ? $a : $b;",
            ),
            &method(
                "public function run(string $a, \\Countable|string $b): \\Countable|string",
                "return rand(0, 1) ? $a : $b;",
            ),
        );
    }

    #[test]
    fn keeps_a_created_class_next_to_the_created_class_it_extends() {
        // laravel/framework src/Illuminate/Broadcasting/BroadcastManager.php
        let source = |signature: &str, body: &str| {
            format!(
                "<?php\nclass Broadcaster {{}}\nclass Child extends Broadcaster {{}}\n{}",
                method(signature, body).trim_start_matches("<?php\n")
            )
        };
        let cases = [
            (
                "return match (true) {\n            $value instanceof \\stdClass => new Broadcaster(),\n            default => new Child(),\n        };",
                "public function run($value): \\Broadcaster|\\Child",
            ),
            (
                "return $value ? new Child() : new Broadcaster();",
                "public function run($value): \\Child|\\Broadcaster",
            ),
            // a typed parameter covers the class created next to it
            (
                "return $value ? new Child() : $broadcaster;",
                "public function run($value, Broadcaster $broadcaster)",
            ),
        ];
        for (body, typed) in cases {
            let signature = typed.split(')').next().unwrap_or_default().to_string() + ")";
            check(&source(&signature, body), &source(typed, body));
        }
    }

    #[test]
    fn folds_a_class_next_to_an_anonymous_class_into_object() {
        check(
            &method(
                "public function run()",
                "if (rand(0, 1)) {\n            return new Money();\n        }\n        return new class {};",
            ),
            &method(
                "public function run(): object",
                "if (rand(0, 1)) {\n            return new Money();\n        }\n        return new class {};",
            ),
        );
    }

    #[test]
    fn types_a_variable_assigned_an_anonymous_class() {
        check(
            &method(
                "public function run()",
                "if (rand(0, 1)) {\n            return new Money();\n        }\n        $object = new class {};\n        return $object;",
            ),
            &method(
                "public function run(): object",
                "if (rand(0, 1)) {\n            return new Money();\n        }\n        $object = new class {};\n        return $object;",
            ),
        );
    }

    #[test]
    fn leaves_a_variable_returned_before_its_assignment_untouched() {
        check(
            &method(
                "public function run()",
                "if (rand(0, 1)) {\n            return $object;\n        }\n        $object = new Money();\n        return $object;",
            ),
            &method(
                "public function run()",
                "if (rand(0, 1)) {\n            return $object;\n        }\n        $object = new Money();\n        return $object;",
            ),
        );
    }

    #[test]
    fn leaves_a_variable_written_again_with_an_unknown_value_untouched() {
        check(
            &method(
                "public function run()",
                "if (rand(0, 1)) {\n            return new Money();\n        }\n        $object = new class {};\n        $object = $this->unknown();\n        return $object;",
            ),
            &method(
                "public function run()",
                "if (rand(0, 1)) {\n            return new Money();\n        }\n        $object = new class {};\n        $object = $this->unknown();\n        return $object;",
            ),
        );
    }

    #[test]
    fn types_a_variable_by_its_last_top_level_write() {
        check(
            &method(
                "public function run()",
                "if (rand(0, 1)) {\n            return new Money();\n        }\n        $object = new class {};\n        $object = 5;\n        return $object;",
            ),
            &method(
                "public function run(): \\Money|int",
                "if (rand(0, 1)) {\n            return new Money();\n        }\n        $object = new class {};\n        $object = 5;\n        return $object;",
            ),
        );
    }

    #[test]
    fn types_a_variable_by_every_write_a_branch_may_make() {
        check(
            &method(
                "public function run()",
                "if (rand(0, 1)) {\n            return null;\n        }\n        $size = 5;\n        if ($size) {\n            $size = (string) $size;\n        }\n        return $size;",
            ),
            &method(
                "public function run(): int|string|null",
                "if (rand(0, 1)) {\n            return null;\n        }\n        $size = 5;\n        if ($size) {\n            $size = (string) $size;\n        }\n        return $size;",
            ),
        );
    }

    #[test]
    fn types_a_variable_returned_before_a_later_write_by_its_value_there() {
        check(
            &method(
                "public function run()",
                "$size = 5;\n        if (rand(0, 1)) {\n            return $size;\n        }\n        $size = 'a';\n        return 1.5;",
            ),
            &method(
                "public function run(): int|float",
                "$size = 5;\n        if (rand(0, 1)) {\n            return $size;\n        }\n        $size = 'a';\n        return 1.5;",
            ),
        );
    }

    #[test]
    fn types_a_function() {
        check(
            r#"<?php
function run($value)
{
    if ($value) {
        return 1;
    }
    return 'one';
}"#,
            r#"<?php
function run($value): int|string
{
    if ($value) {
        return 1;
    }
    return 'one';
}"#,
        );
    }

    #[test]
    fn leaves_one_type_and_null_to_the_nullable_rules() {
        check(
            &method(
                "public function run($value)",
                "if ($value) {\n            return null;\n        }\n        return false;",
            ),
            &method(
                "public function run($value)",
                "if ($value) {\n            return null;\n        }\n        return false;",
            ),
        );
    }

    #[test]
    fn leaves_a_single_type_untouched() {
        check(
            &method(
                "public function run($value)",
                "if ($value) {\n            return 1;\n        }\n        return 2;",
            ),
            &method(
                "public function run($value)",
                "if ($value) {\n            return 1;\n        }\n        return 2;",
            ),
        );
    }

    #[test]
    fn leaves_a_mixed_parameter_untouched() {
        check(
            &method(
                "public function run(mixed $param)",
                "if (rand(0, 1)) {\n            return $param;\n        }\n        return null;",
            ),
            &method(
                "public function run(mixed $param)",
                "if (rand(0, 1)) {\n            return $param;\n        }\n        return null;",
            ),
        );
    }

    #[test]
    fn leaves_a_parameter_passed_to_a_call_untouched() {
        check(
            &method(
                "public function run(int $param)",
                "modify($param);\n        if (rand(0, 1)) {\n            return $param;\n        }\n        return 'one';",
            ),
            &method(
                "public function run(int $param)",
                "modify($param);\n        if (rand(0, 1)) {\n            return $param;\n        }\n        return 'one';",
            ),
        );
    }

    #[test]
    fn leaves_a_body_that_may_fall_off_the_end_untouched() {
        check(
            &method(
                "public function run(int $i)",
                "while (++$i < 1) {\n            if (rand(0, 1)) {\n                return 1;\n            }\n            return '1';\n        }",
            ),
            &method(
                "public function run(int $i)",
                "while (++$i < 1) {\n            if (rand(0, 1)) {\n                return 1;\n            }\n            return '1';\n        }",
            ),
        );
    }

    #[test]
    fn leaves_a_generator_untouched() {
        check(
            &method(
                "public function run()",
                "if (rand(0, 1)) {\n            return 5;\n        }\n        yield '1';",
            ),
            &method(
                "public function run()",
                "if (rand(0, 1)) {\n            return 5;\n        }\n        yield '1';",
            ),
        );
    }

    #[test]
    fn leaves_an_unknown_call_untouched() {
        check(
            &method(
                "public function run()",
                "if (rand(0, 1)) {\n            return 5;\n        }\n        return $this->other();",
            ),
            &method(
                "public function run()",
                "if (rand(0, 1)) {\n            return 5;\n        }\n        return $this->other();",
            ),
        );
    }

    #[test]
    fn leaves_an_intersection_before_php_8_2_untouched() {
        check(
            &method(
                "public function run(\\Iterator&\\Countable $items)",
                "if (rand(0, 1)) {\n            return $items;\n        }\n        return '10';",
            ),
            &method(
                "public function run(\\Iterator&\\Countable $items)",
                "if (rand(0, 1)) {\n            return $items;\n        }\n        return '10';",
            ),
        );
    }

    #[test]
    fn php82_keeps_true_in_a_union() {
        check_php82(
            &method(
                "public function run($value)",
                "if ($value) {\n            return true;\n        }\n        return strtoupper('warning');",
            ),
            &method(
                "public function run($value): true|string",
                "if ($value) {\n            return true;\n        }\n        return strtoupper('warning');",
            ),
        );
    }

    #[test]
    fn php82_joins_true_and_false_into_bool() {
        check_php82(
            &method(
                "public function run($value)",
                "if ($value) {\n            return true;\n        }\n        if (rand(0, 1)) {\n            return false;\n        }\n        return 'no';",
            ),
            &method(
                "public function run($value): bool|string",
                "if ($value) {\n            return true;\n        }\n        if (rand(0, 1)) {\n            return false;\n        }\n        return 'no';",
            ),
        );
    }

    #[test]
    fn php82_puts_bool_where_the_last_of_true_and_false_stood() {
        check_php82(
            &method(
                "public function run($value)",
                "if ($value) {\n            return true;\n        }\n        if (rand(0, 1)) {\n            return 'no';\n        }\n        return false;",
            ),
            &method(
                "public function run($value): string|bool",
                "if ($value) {\n            return true;\n        }\n        if (rand(0, 1)) {\n            return 'no';\n        }\n        return false;",
            ),
        );
    }

    #[test]
    fn php82_joins_true_and_a_native_call_returning_false() {
        check_php82(
            &method(
                "public function run($value)",
                "if ($value === null) {\n            return true;\n        }\n        return preg_match('/a/', $value);",
            ),
            &method(
                "public function run($value): int|bool",
                "if ($value === null) {\n            return true;\n        }\n        return preg_match('/a/', $value);",
            ),
        );
    }

    #[test]
    fn php82_parenthesizes_an_intersection() {
        check_php82(
            &method(
                "public function run(\\Iterator&\\Countable $items)",
                "if (rand(0, 1)) {\n            return $items;\n        }\n        return '10';",
            ),
            &method(
                "public function run(\\Iterator&\\Countable $items): (\\Iterator&\\Countable)|string",
                "if (rand(0, 1)) {\n            return $items;\n        }\n        return '10';",
            ),
        );
    }

    #[test]
    fn types_a_local_by_the_path_that_reaches_the_return() {
        check_on(
            None,
            &method(
                "public function run(?string $value)",
                "if ($value === null) {\n            $value = [];\n        }\n        return $value;",
            ),
            &method(
                "public function run(?string $value): string|array",
                "if ($value === null) {\n            $value = [];\n        }\n        return $value;",
            ),
        );
    }

    #[test]
    fn reads_a_union_an_earlier_rule_added() {
        let members = |type_text: &str| {
            super::added_type_members(type_text)
                .map(|members| members.into_iter().map(|member| member.text).collect::<Vec<_>>())
        };
        assert_eq!(
            members("string|false"),
            Some(vec!["string".to_string(), "false".to_string()])
        );
        assert_eq!(members("?\\Foo"), Some(vec!["\\Foo".to_string(), "null".to_string()]));
        assert_eq!(members("(\\Foo&\\Bar)|null"), None);
        assert_eq!(members("Foo|null"), None);
    }

    #[test]
    fn reads_a_class_an_earlier_rule_added() {
        let type_node = |type_text: &str| {
            let arena = php_parser::ast::Arena::new();
            type_members(&methodreturn::type_identifier(&arena, type_text))
                .map(|members| members.into_iter().map(|member| member.text).collect::<Vec<_>>())
        };
        assert_eq!(type_node("\\App\\Info"), Some(vec!["\\App\\Info".to_string()]));
        assert_eq!(type_node("String"), Some(vec!["string".to_string()]));
    }

    #[test]
    fn types_overridden_method() {
        let source = "<?php\nclass Base\n{\n    public function run($value)\n    {\n        if ($value) {\n            return 1;\n        }\n        return 'one';\n    }\n}\nclass Child extends Base\n{\n    public function run($value)\n    {\n        return 2;\n    }\n}";
        check_on(
            None,
            source,
            &source.replacen("run($value)", "run($value): int|string", 1),
        );
    }

    #[test]
    fn skips_anonymous_class_with_parent() {
        let source = method(
            "public function run($value)",
            "return $value ? new class extends Base {} : 1;",
        );
        check_on(None, &source, &source);
    }

    #[test]
    fn skips_below_php80() {
        let source = method(
            "public function run($value)",
            "if ($value) {\n            return 1;\n        }\n        return 'one';",
        );
        check_on(Some(Version::new(7, 4)), &source, &source);
    }

    #[test]
    fn types_a_property_as_the_path_leaves_it() {
        let cases = [
            ("return $this->id;", ": int|string|null"),
            (
                "if ($this->name === null) {\n            return 5;\n        }\n        return $this->name;",
                ": int|string",
            ),
            (
                "if ($value) {\n            return 5;\n        }\n        return $this->name;",
                ": int|string|null",
            ),
        ];
        for (body, return_type) in cases {
            let source = |return_type: &str| {
                format!(
                    "<?php\nclass A\n{{\n    private int|string|null $id;\n    private ?string $name;\n    private function run($value){return_type}\n    {{\n        {body}\n    }}\n}}"
                )
            };
            check_on(None, &source(""), &source(return_type));
        }
    }
}
