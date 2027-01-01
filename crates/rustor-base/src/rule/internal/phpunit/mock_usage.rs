//! Tells whether a mock held in a variable or property needs the MockObject
//! API, for the rules that turn createMock() into createStub().

use std::rc::Rc;

use php_parser::ast::{Argument, ExprMethodCall, Node, Parameter, StmtClass, StmtClassMethod, StmtPropertyList};
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use crate::classsignature::{self, Collector};
use crate::rule::internal::flow::{Atom, TypeMap};
use crate::rule::internal::localcallee::{self, is_this};
use crate::rule::internal::localobject;
use crate::rule::internal::nodeutil::{name_text, text};
use crate::rule::internal::nodewalk::inspect;

use super::assign_count::{is_variable, mentions, variable_name};
use super::call::call_name;
use super::test_case_call::is_test_case_call;
use super::{MOCK_OBJECT_CLASS, extends_test_case};

type Matches<'m> = &'m dyn Fn(Option<&Node<'_>>) -> bool;

/// Sees only the test class and the file it sits in, so a callee it cannot
/// find counts as unknown.
pub struct MockUsage<'t, 'a> {
    class: &'t StmtClass<'a>,
    root: &'t Node<'a>,
    signatures: Option<&'t Collector>,
    types: Option<Rc<TypeMap>>,
    /// Whether the class is a test case, inheriting PHPUnit's `assert*()`.
    test_case: bool,
}

impl<'t, 'a> MockUsage<'t, 'a> {
    pub fn new(class: &'t StmtClass<'a>, root: &'t Node<'a>) -> Self {
        Self {
            class,
            root,
            signatures: None,
            types: None,
            test_case: extends_test_case(class),
        }
    }

    /// Tells whether the class is a test case, e.g. as [`super::TestClasses`] judges it.
    pub fn with_test_case(mut self, test_case: bool) -> Self {
        self.test_case = test_case;
        self
    }

    /// Also resolves a callee another file declares: a static method or the
    /// constructor of a named class, or a method of a local the method assigns
    /// a `new` of a named class and only calls or fetches on.
    pub fn with_signatures(mut self, signatures: Option<&'t Collector>) -> Self {
        self.signatures = signatures;
        self
    }

    /// Also resolves the receiver of a method call the flow pass proves the class of, e.g. a local a helper method of
    /// the test returned.
    pub fn with_types(mut self, types: Rc<TypeMap>) -> Self {
        self.types = Some(types);
        self
    }

    /// Whether the call's argument at the index lands on a parameter typed
    /// MockObject, none when the callee cannot be found. A PHPUnit `assert*()`
    /// method takes mixed values, so it is known not to, as is a method the
    /// receiver's class is proven not to have.
    pub fn argument_needs_mock(&self, call: &Node<'_>, argument_index: usize) -> Option<bool> {
        let Some(Node::Argument(argument)) = call_arguments(call).get(argument_index) else {
            return None;
        };
        if argument.variadic_tkn.is_some() {
            return None;
        }
        if is_return_value_call(call) {
            return Some(false);
        }
        let Some(params) = self.callee_params(call) else {
            return self.signature_needs_mock(call, argument, argument_index);
        };
        Some(match_param(params, argument, argument_index).is_some_and(|param| {
            type_requires_mock(param.r#type.as_ref()) || self.is_param_expected_in_own_method(call, param)
        }))
    }

    /// Whether the variable (no `$`), in the method, is called on
    /// (`$mock->expects()`, `$mock->method()`) or passed to a method whose
    /// parameter needs a MockObject or cannot be resolved. A constructor argument
    /// counts only when the constructor is found and asks for a MockObject.
    pub fn is_variable_used_for_mocking(&self, method: &StmtClassMethod<'_>, variable_name: &str) -> bool {
        let Some(body) = &method.stmt else {
            return false;
        };
        let matches = |expr: Option<&Node<'_>>| is_variable(expr, variable_name);
        let mut used = false;
        inspect(body, &mut |node| {
            if used {
                return false;
            }
            used = match node {
                Node::ExprMethodCall(call) => {
                    is_variable(call.var.as_ref(), variable_name) || self.passes_to_mock_param(node, &matches, true)
                }
                Node::ExprNullsafeMethodCall(call) => is_variable(call.var.as_ref(), variable_name),
                Node::ExprStaticCall(_) => self.passes_to_mock_param(node, &matches, true),
                Node::ExprNew(_) => self.passes_to_mock_param(node, &matches, false),
                _ => false,
            };
            !used
        });
        used
    }

    /// Whether the variable (no `$`) is put in an array assigned to another
    /// variable or iterated, assigned to another variable, or captured by a
    /// closure or arrow function: the alias may be the one configured.
    pub fn is_variable_escaping_to_alias(&self, method: &StmtClassMethod<'_>, variable_name: &str) -> bool {
        let Some(body) = &method.stmt else {
            return false;
        };
        let mut escapes = false;
        inspect(body, &mut |node| {
            if escapes {
                return false;
            }
            escapes = match node {
                Node::StmtForeach(foreach) => is_variable_in_array(foreach.expr.as_ref(), variable_name),
                Node::ExprAssign(assign) => {
                    is_variable(assign.expr.as_ref(), variable_name)
                        || is_variable_in_array(assign.expr.as_ref(), variable_name)
                }
                Node::ExprAssignReference(assign) => {
                    is_variable(assign.expr.as_ref(), variable_name)
                        || is_variable_in_array(assign.expr.as_ref(), variable_name)
                }
                Node::ExprClosureUse(closure_use) => is_variable(closure_use.var.as_ref(), variable_name),
                Node::ExprArrowFunction(arrow) => mentions(arrow.expr.as_ref(), variable_name),
                _ => false,
            };
            !escapes
        });
        escapes
    }

    /// Whether a `$this->name` property is undeclared in the class, called on
    /// anywhere in it, or passed to a method whose parameter needs a MockObject
    /// or cannot be resolved.
    pub fn is_property_used_for_mocking(&self, property_name: &str) -> bool {
        if find_property(self.class, property_name).is_none() {
            return true;
        }
        let is_fetch = |expr: Option<&Node<'_>>| is_this_property_fetch(expr, property_name);
        let mut used = false;
        for statement in self.class.stmts.iter().flatten() {
            let Node::StmtClassMethod(method) = statement else {
                continue;
            };
            let Some(body) = &method.stmt else {
                continue;
            };
            inspect(body, &mut |node| {
                if used {
                    return false;
                }
                used = match node {
                    Node::ExprMethodCall(call) => {
                        is_fetch(call.var.as_ref()) || self.passes_to_mock_param(node, &is_fetch, true)
                    }
                    Node::ExprNullsafeMethodCall(call) => is_fetch(call.var.as_ref()),
                    Node::ExprStaticCall(_) => self.passes_to_mock_param(node, &is_fetch, true),
                    Node::ExprNew(_) => self.passes_to_mock_param(node, &is_fetch, false),
                    _ => false,
                };
                !used
            });
        }
        used
    }

    /// Whether one of the call's arguments matches and lands on a MockObject
    /// parameter; an unresolved callee counts when unknown_counts is set.
    fn passes_to_mock_param(&self, call: &Node<'_>, matches: Matches<'_>, unknown_counts: bool) -> bool {
        call_arguments(call)
            .iter()
            .enumerate()
            .any(|(argument_index, argument)| {
                let Node::Argument(argument) = argument else {
                    return false;
                };
                if !matches(argument.expr.as_ref()) {
                    return false;
                }
                match self.argument_needs_mock(call, argument_index) {
                    Some(needs_mock) => needs_mock,
                    None => unknown_counts,
                }
            })
    }

    fn callee_params(&self, call: &Node<'_>) -> Option<&'t [Node<'a>]> {
        let name = call_name(call);
        match call {
            Node::ExprMethodCall(typed) => {
                if !is_this(typed.var.as_ref()) {
                    return None;
                }
                self.own_method_params(name?)
            }
            Node::ExprStaticCall(typed) => {
                let name = name?;
                let class_name = typed.class.as_ref().map(name_text).unwrap_or_default().to_lowercase();
                if class_name == "self" || class_name == "static" {
                    return self.own_method_params(name);
                }
                (is_test_case_call(call, true) && is_assert_name(name)).then_some(&[])
            }
            Node::ExprNew(typed) => {
                let class = self.new_class(typed.class.as_ref())?;
                if let Some(constructor) = localcallee::method(class, "__construct") {
                    return Some(constructor.params.as_deref().unwrap_or_default());
                }
                class.extends.is_none().then_some(&[])
            }
            _ => None,
        }
    }

    /// Whether a helper method of the test class configures its parameter with expects(), even when the parameter has
    /// the mocked type, or keeps or hands it on to code that may: assigned, returned, captured by a closure or passed to
    /// another method of the test. Only a class with an expects() call has such code. A variadic parameter counts always, as
    /// its items are hard to follow.
    fn is_param_expected_in_own_method(&self, call: &Node<'_>, param: &Parameter<'_>) -> bool {
        if matches!(call, Node::ExprNew(_)) {
            return false;
        }
        if param.variadic_tkn.is_some() {
            return true;
        }
        let Some(name) = param.var.as_ref().and_then(variable_name) else {
            return false;
        };
        let Some(body) = call_name(call)
            .and_then(|method_name| localcallee::method(self.class, method_name))
            .and_then(|method| method.stmt.as_ref())
        else {
            return false;
        };
        let class_expects = class_has_expects_call(self.class);
        let mut expected = false;
        inspect(body, &mut |node| {
            expected = expected
                || match node {
                    Node::ExprMethodCall(typed) if is_variable(typed.var.as_ref(), name) => {
                        call_name(node).is_some_and(|called| called.eq_ignore_ascii_case("expects"))
                    }
                    _ if !class_expects => false,
                    Node::ExprMethodCall(typed) if is_this(typed.var.as_ref()) => passes(node, name),
                    Node::ExprStaticCall(typed) => {
                        let class = typed.class.as_ref().map(name_text).unwrap_or_default().to_lowercase();
                        ["self", "static", "parent"].contains(&class.as_str()) && passes(node, name)
                    }
                    Node::ExprFunctionCall(_) => pushes(node, name),
                    Node::ExprAssign(assign) => {
                        may_be_variable(assign.expr.as_ref(), name) || is_variable_in_array(assign.expr.as_ref(), name)
                    }
                    Node::StmtReturn(statement) => {
                        may_be_variable(statement.expr.as_ref(), name)
                            || is_variable_in_array(statement.expr.as_ref(), name)
                    }
                    Node::ExprClosureUse(closure_use) => is_variable(closure_use.var.as_ref(), name),
                    Node::ExprArrowFunction(arrow) => mentions(arrow.expr.as_ref(), name),
                    _ => false,
                };
            !expected
        });
        expected
    }

    /// A method of the test class itself; an inherited `assert*()` is PHPUnit's
    /// and takes mixed values.
    fn own_method_params(&self, name: &str) -> Option<&'t [Node<'a>]> {
        if let Some(method) = localcallee::method(self.class, name) {
            return Some(method.params.as_deref().unwrap_or_default());
        }
        (is_assert_name(name) && self.test_case).then_some(&[])
    }

    fn new_class(&self, class_name: Option<&Node<'_>>) -> Option<&'t StmtClass<'a>> {
        let class_name = class_name?;
        match name_text(class_name).to_lowercase().as_str() {
            "" => return None,
            "self" | "static" => return Some(self.class),
            _ => {}
        }
        let resolved = trim_backslash(resolved_name(class_name).unwrap_or_default());
        if resolved.is_empty() {
            return None;
        }
        let mut found = None;
        inspect(self.root, &mut |node| {
            if let Node::StmtClass(class) = node
                && class.name.is_some()
                && trim_backslash(attributes_resolved_name(&class.attributes).unwrap_or_default())
                    .eq_ignore_ascii_case(resolved)
            {
                found = Some(&**class);
            }
            found.is_none()
        });
        found
    }

    /// Reads the callee from the project-wide signatures.
    fn signature_needs_mock(&self, call: &Node<'_>, argument: &Argument<'_>, argument_index: usize) -> Option<bool> {
        let signatures = self.signatures?;
        let class_name = self.callee_class(call)?;
        let name = match call {
            Node::ExprNew(_) => "__construct",
            _ => call_name(call)?,
        };
        let Some(method) = signatures.method(&class_name, name) else {
            // a method no class on the way declares has no parameter to ask for a mock
            let missing = |method_name| signatures.declares_or_inherits_method(&class_name, method_name) == Some(false);
            return [name, "__call", "__callStatic"]
                .into_iter()
                .all(missing)
                .then_some(false);
        };
        let Some(parameter) = match_signature_param(&method.params, argument, argument_index) else {
            return Some(false);
        };
        Some(
            parameter
                .r#type
                .source
                .to_lowercase()
                .contains(&MOCK_OBJECT_CLASS.to_lowercase()),
        )
    }

    /// The class a call's method belongs to: a named class of a static call or
    /// a `new`, or the class a local receiver is proven to hold.
    fn callee_class(&self, call: &Node<'_>) -> Option<String> {
        match call {
            Node::ExprStaticCall(_) | Node::ExprNew(_) => {
                let class = match call {
                    Node::ExprStaticCall(typed) => typed.class.as_ref()?,
                    Node::ExprNew(typed) => typed.class.as_ref()?,
                    _ => return None,
                };
                if matches!(
                    name_text(class).to_lowercase().as_str(),
                    "" | "self" | "static" | "parent"
                ) {
                    return None;
                }
                let class_name = resolved_name(class).filter(|name| !name.is_empty())?;
                Some(trim_backslash(class_name).to_string())
            }
            Node::ExprMethodCall(typed) => {
                let receiver = typed.var.as_ref()?;
                self.assigned_receiver_class(typed, receiver, call).or_else(|| {
                    match self.types.as_ref()?.get_defined(receiver)?.atoms() {
                        [Atom::Class(name)] => Some(name.to_string()),
                        _ => None,
                    }
                })
            }
            _ => None,
        }
    }

    /// The class of a local receiver the method assigns a `new` and only calls or fetches on.
    fn assigned_receiver_class(
        &self,
        typed: &ExprMethodCall<'_>,
        receiver: &Node<'_>,
        call: &Node<'_>,
    ) -> Option<String> {
        let variable_name = variable_name(receiver)?;
        if variable_name == "this" {
            return None;
        }
        for statement in self.class.stmts.iter().flatten() {
            let Node::StmtClassMethod(method) = statement else {
                continue;
            };
            if !encloses(statement, call) {
                continue;
            }
            let class_name = assigned_new_class(method, variable_name)?;
            let lower = class_name.to_lowercase();
            let mut proven = false;
            localobject::calls(statement, &[lower.as_str()], &mut |visited| {
                proven = proven || same(visited, typed);
            });
            return proven.then_some(class_name);
        }
        None
    }
}

/// Whether a call hands its arguments out of a configured mock method, as `->method('getUser')->willReturn($user)`.
fn is_return_value_call(call: &Node<'_>) -> bool {
    let Node::ExprMethodCall(typed) = call else {
        return false;
    };
    let returns = |name: &str| {
        ["willReturn", "willReturnOnConsecutiveCalls"]
            .iter()
            .any(|known| name.eq_ignore_ascii_case(known))
    };
    if !call_name(call).is_some_and(returns) {
        return false;
    }
    let mut receiver = typed.var.as_ref();
    while let Some(node @ Node::ExprMethodCall(inner)) = receiver {
        if call_name(node).is_some_and(|name| name.eq_ignore_ascii_case("method")) {
            return true;
        }
        receiver = inner.var.as_ref();
    }
    false
}

/// The property list declaring the named property (no `$`).
pub fn find_property<'t, 'a>(class: &'t StmtClass<'a>, property_name: &str) -> Option<&'t StmtPropertyList<'a>> {
    class.stmts.iter().flatten().find_map(|statement| {
        let Node::StmtPropertyList(list) = statement else {
            return None;
        };
        let declares = list.props.iter().flatten().any(|property| {
            matches!(property, Node::StmtProperty(property)
                if property.var.as_ref().and_then(variable_name) == Some(property_name))
        });
        declares.then_some(&**list)
    })
}

/// Whether a native type only admits a MockObject: MockObject itself,
/// nullable, or in an intersection.
pub fn type_requires_mock(type_node: Option<&Node<'_>>) -> bool {
    let Some(type_node) = type_node else {
        return false;
    };
    match type_node {
        Node::Name(_) | Node::NameFullyQualified(_) => {
            trim_backslash(resolved_name(type_node).unwrap_or_default()).eq_ignore_ascii_case(MOCK_OBJECT_CLASS)
        }
        Node::Nullable(nullable) => type_requires_mock(nullable.expr.as_ref()),
        Node::Intersection(intersection) => intersection
            .types
            .iter()
            .flatten()
            .any(|member| type_requires_mock(Some(member))),
        Node::Union(union) => {
            let mut required = false;
            for member in union.types.iter().flatten() {
                if is_null_type(member) {
                    continue;
                }
                if !type_requires_mock(Some(member)) {
                    return false;
                }
                required = true;
            }
            required
        }
        _ => false,
    }
}

/// The expression as a `$this->createMock(...)` call.
pub fn create_mock_call<'t, 'a>(expr: &'t Node<'a>) -> Option<&'t ExprMethodCall<'a>> {
    let Node::ExprMethodCall(call) = expr else {
        return None;
    };
    if !is_this(call.var.as_ref()) || !call_name(expr).is_some_and(|name| name.eq_ignore_ascii_case("createMock")) {
        return None;
    }
    Some(call)
}

/// Whether any method of the class configures a mock with expects().
pub fn class_has_expects_call(class: &StmtClass<'_>) -> bool {
    class.stmts.iter().flatten().any(|statement| {
        matches!(statement, Node::StmtClassMethod(method) if method.stmt.as_ref().is_some_and(has_expects_call))
    })
}

fn is_null_type(member: &Node<'_>) -> bool {
    match member {
        Node::Identifier(identifier) => text(identifier.value).eq_ignore_ascii_case("null"),
        Node::Name(_) => name_text(member).eq_ignore_ascii_case("null"),
        _ => false,
    }
}

fn trim_backslash(name: &str) -> &str {
    name.strip_prefix('\\').unwrap_or(name)
}

fn is_assert_name(name: &str) -> bool {
    name.to_lowercase().starts_with("assert")
}

fn match_param<'t, 'a>(
    params: &'t [Node<'a>],
    argument: &Argument<'_>,
    argument_index: usize,
) -> Option<&'t Parameter<'a>> {
    let as_param = |node: &'t Node<'a>| match node {
        Node::Parameter(param) => Some(&**param),
        _ => None,
    };
    if let Some(Node::Identifier(argument_name)) = &argument.name {
        let argument_name = text(argument_name.value);
        return params
            .iter()
            .filter_map(as_param)
            .find(|param| param.var.as_ref().and_then(variable_name) == Some(argument_name));
    }
    if let Some(param) = params.get(argument_index) {
        return as_param(param);
    }
    params
        .last()
        .and_then(as_param)
        .filter(|param| param.variadic_tkn.is_some())
}

/// The class of the first `new` the method assigns the variable (no `$`).
fn assigned_new_class(method: &StmtClassMethod<'_>, variable_name: &str) -> Option<String> {
    let body = method.stmt.as_ref()?;
    let mut class_name = String::new();
    inspect(body, &mut |node| {
        let Node::ExprAssign(assign) = node else {
            return class_name.is_empty();
        };
        if !class_name.is_empty() || !is_variable(assign.var.as_ref(), variable_name) {
            return class_name.is_empty();
        }
        if let Some(Node::ExprNew(created)) = &assign.expr {
            let resolved = created.class.as_ref().and_then(resolved_name).unwrap_or_default();
            class_name = trim_backslash(resolved).to_string();
        }
        false
    });
    (!class_name.is_empty()).then_some(class_name)
}

fn encloses(root: &Node<'_>, target: &Node<'_>) -> bool {
    let mut found = false;
    inspect(root, &mut |node| {
        found = found || same(node, target);
        !found
    });
    found
}

/// Whether both references point at the same node.
fn same<T: ?Sized, U: ?Sized>(left: &T, right: &U) -> bool {
    std::ptr::addr_eq(left as *const T, right as *const U)
}

fn match_signature_param<'p>(
    params: &'p [classsignature::Parameter],
    argument: &Argument<'_>,
    argument_index: usize,
) -> Option<&'p classsignature::Parameter> {
    if let Some(Node::Identifier(argument_name)) = &argument.name {
        let argument_name = text(argument_name.value);
        return params
            .iter()
            .find(|param| param.name.strip_prefix('$').unwrap_or(&param.name) == argument_name);
    }
    if let Some(param) = params.get(argument_index) {
        return Some(param);
    }
    params.last().filter(|param| param.variadic)
}

fn call_arguments<'t, 'a>(call: &'t Node<'a>) -> &'t [Node<'a>] {
    let arguments = match call {
        Node::ExprMethodCall(typed) => &typed.args,
        Node::ExprNullsafeMethodCall(typed) => &typed.args,
        Node::ExprStaticCall(typed) => &typed.args,
        Node::ExprNew(typed) => &typed.args,
        _ => return &[],
    };
    arguments.as_deref().unwrap_or_default()
}

fn has_expects_call(body: &Node<'_>) -> bool {
    let mut found = false;
    inspect(body, &mut |node| {
        if call_name(node).is_some_and(|name| name.eq_ignore_ascii_case("expects")) {
            found = true;
        }
        !found
    });
    found
}

/// Whether a call other than PHPUnit's `assert*()` passes the variable (no `$`) as an argument.
fn passes(call: &Node<'_>, variable_name: &str) -> bool {
    !call_name(call).is_some_and(is_assert_name)
        && call_arguments(call).iter().any(
            |argument| matches!(argument, Node::Argument(argument) if is_variable(argument.expr.as_ref(), variable_name)),
        )
}

/// Whether the call adds the variable (no `$`) to an array, e.g. `array_push($this->items, $item)`.
fn pushes(call: &Node<'_>, variable_name: &str) -> bool {
    let Node::ExprFunctionCall(typed) = call else {
        return false;
    };
    let function_name = typed
        .function
        .as_ref()
        .map(name_text)
        .unwrap_or_default()
        .to_lowercase();
    ["array_push", "array_unshift"].contains(&trim_backslash(&function_name))
        && typed.args.iter().flatten().skip(1).any(
            |argument| matches!(argument, Node::Argument(argument) if is_variable(argument.expr.as_ref(), variable_name)),
        )
}

/// Whether an expression evaluates to the variable (no `$`), on a branch of `??` or a ternary too.
fn may_be_variable(expr: Option<&Node<'_>>, variable_name: &str) -> bool {
    match expr {
        Some(Node::ExprBinaryCoalesce(coalesce)) => [&coalesce.left, &coalesce.right]
            .into_iter()
            .any(|side| may_be_variable(side.as_ref(), variable_name)),
        Some(Node::ExprTernary(ternary)) => [
            ternary.if_true.as_ref().or(ternary.cond.as_ref()),
            ternary.if_false.as_ref(),
        ]
        .into_iter()
        .any(|branch| may_be_variable(branch, variable_name)),
        _ => is_variable(expr, variable_name),
    }
}

fn is_variable_in_array(expr: Option<&Node<'_>>, variable_name: &str) -> bool {
    let Some(Node::ExprArray(array)) = expr else {
        return false;
    };
    array
        .items
        .iter()
        .flatten()
        .any(|item| matches!(item, Node::ExprArrayItem(item) if is_variable(item.val.as_ref(), variable_name)))
}

fn is_this_property_fetch(expr: Option<&Node<'_>>, property_name: &str) -> bool {
    let Some(Node::ExprPropertyFetch(fetch)) = expr else {
        return false;
    };
    is_this(fetch.var.as_ref())
        && matches!(&fetch.prop, Some(Node::Identifier(identifier)) if text(identifier.value) == property_name)
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Node;

    use super::MockUsage;
    use crate::rule::internal::nodeutil::identifier_name;
    use crate::rule::internal::phpunit::each_test_case;
    use crate::testing::with_root;

    fn source(body: &str) -> String {
        format!(
            r"<?php
use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;

final class Helper
{{
    public function __construct(MockObject $mock) {{}}
}}

final class SomeTest extends TestCase
{{
    private MockObject $mock;

    public function test() {{ {body} }}

    private function untyped($mock) {{}}

    private function typed(int $other = 1, ?MockObject $mock = null) {{}}
}}"
        )
    }

    /// Hands the usage of the test class and its `test` method to check.
    fn with_test_method(body: &str, check: impl FnOnce(&MockUsage<'_, '_>, &php_parser::ast::StmtClassMethod<'_>)) {
        with_root(&source(body), |_, root| {
            let root: &Node<'_> = root;
            let mut class = None;
            each_test_case(root, &mut |found| {
                class.get_or_insert(found);
            });
            let class = class.expect("test case");
            let method = class
                .stmts
                .iter()
                .flatten()
                .find_map(|statement| match statement {
                    Node::StmtClassMethod(method) if identifier_name(method.name.as_ref()) == Some("test") => {
                        Some(&**method)
                    }
                    _ => None,
                })
                .expect("test method");
            check(&MockUsage::new(class, root), method);
        });
    }

    #[test]
    fn is_variable_used_for_mocking() {
        let cases = [
            ("$mock = $this->createMock(Foo::class);", false),
            (
                "$mock = $this->createMock(Foo::class); $mock->expects($this->once());",
                true,
            ),
            ("$mock = $this->createMock(Foo::class); $mock?->method('run');", true),
            (
                "$mock = $this->createMock(Foo::class); $this->assertSame($mock, $other);",
                false,
            ),
            ("$mock = $this->createMock(Foo::class); $this->untyped($mock);", false),
            ("$mock = $this->createMock(Foo::class); $this->typed(1, $mock);", true),
            (
                "$mock = $this->createMock(Foo::class); $this->typed(mock: $mock);",
                true,
            ),
            ("$mock = $this->createMock(Foo::class); $this->unknown($mock);", true),
            ("$mock = $this->createMock(Foo::class); $other->run($mock);", true),
            ("$mock = $this->createMock(Foo::class); new Unknown($mock);", false),
            ("$mock = $this->createMock(Foo::class); new Helper($mock);", true),
            (
                "$mock = $this->createMock(Foo::class); $run = fn () => $mock->expects($this->once());",
                true,
            ),
        ];
        for (body, expected) in cases {
            with_test_method(body, |usage, method| {
                assert_eq!(usage.is_variable_used_for_mocking(method, "mock"), expected, "{body}");
            });
        }
    }

    #[test]
    fn is_variable_escaping_to_alias() {
        let cases = [
            ("$alias = $mock; $alias->expects($this->once());", true),
            ("$mocks = [$mock]; $other->expects($this->once());", true),
            ("foreach ([$mock] as $item) { $item->expects($this->once()); }", true),
            (
                "$run = function () use ($mock) { $mock->expects($this->once()); };",
                true,
            ),
            ("$run = fn () => $mock->expects($this->once());", true),
            ("$mocks = [$mock];", true),
            ("$this->run([$mock]); $other->expects($this->once());", false),
        ];
        for (body, expected) in cases {
            with_test_method(body, |usage, method| {
                assert_eq!(usage.is_variable_escaping_to_alias(method, "mock"), expected, "{body}");
            });
        }
    }

    #[test]
    fn is_property_used_for_mocking() {
        let cases = [
            ("$this->assertSame(1, $this->mock);", "mock", false),
            ("$this->mock->expects($this->once());", "mock", true),
            ("$this->typed(1, $this->mock);", "mock", true),
            ("$other->run($this->mock);", "mock", true),
            ("$this->assertSame(1, $this->missing);", "missing", true),
        ];
        for (body, property, expected) in cases {
            with_test_method(body, |usage, _| {
                assert_eq!(usage.is_property_used_for_mocking(property), expected, "{body}");
            });
        }
    }
}
