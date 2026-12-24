//! Replaces the AuthorizationChecker a Symfony voter is injected with by the AccessDecisionManager, as Symfony 7.3
//! recommends inside voters.

use std::collections::HashSet;

use php_parser::ast::{Arena, ExprMethodCall, Node, StmtClass, StmtClassMethod};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::positional_arguments;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token};
use rustor_base::rule::internal::samefile::find_method;
use rustor_base::rule::internal::snippet::parse_expression;
use rustor_base::rule::internal::symfony::{append_to_list, is_name, rename, set_leading};

const VOTER_CLASS: &str = "Symfony\\Component\\Security\\Core\\Authorization\\Voter\\Voter";
const AUTHORIZATION_CHECKER_INTERFACE: &str =
    "Symfony\\Component\\Security\\Core\\Authorization\\AuthorizationCheckerInterface";
const ACCESS_DECISION_MANAGER: &str =
    "Symfony\\Component\\Security\\Core\\Authorization\\AccessDecisionManagerInterface";
const OLD_PROPERTY: &str = "authorizationChecker";
const NEW_PROPERTY: &str = "accessDecisionManager";

/// Retypes a private promoted `AuthorizationCheckerInterface $authorizationChecker` of a Voter, or a property of that
/// type the constructor assigns from such a parameter, to `AccessDecisionManagerInterface $accessDecisionManager`,
/// and turns `$this->authorizationChecker->isGranted($attribute, $subject)` in voteOnAttribute() into
/// `$this->accessDecisionManager->decide($token, [$attribute], $subject)`.
///
/// Unlike Rector, the class changes only when every use of the property is such an isGranted() call, or the
/// constructor assignment of a property.
#[derive(Default)]
pub struct AuthorizationCheckerToAccessDecisionManagerInVoter;

impl AuthorizationCheckerToAccessDecisionManagerInVoter {
    pub fn new() -> Self {
        AuthorizationCheckerToAccessDecisionManagerInVoter
    }
}

impl Rule for AuthorizationCheckerToAccessDecisionManagerInVoter {
    fn name(&self) -> &'static str {
        "authorization-checker-to-access-decision-manager-in-voter"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node
                && class
                    .extends
                    .as_ref()
                    .and_then(resolved_name)
                    .is_some_and(|name| is_name(name, VOTER_CLASS))
                && let Some(plan) = Plan::of(node)
            {
                plan.apply(arena, node);
                changed = true;
            }
            true
        });
        changed
    }
}

/// The decisions taken on a voter before it changes.
struct Plan {
    constructor: usize,
    parameter: usize,
    /// The statement index of the property the constructor assigns, none for a promoted one.
    property: Option<usize>,
    vote_method: usize,
    token_name: String,
    calls: HashSet<usize>,
}

impl Plan {
    fn of(node: &Node<'_>) -> Option<Plan> {
        let Node::StmtClass(class) = node else {
            return None;
        };
        let (constructor, parameter, property) = checker(class)?;
        let constructor_method = method_at(class, constructor)?;
        if declares_property(class, NEW_PROPERTY)
            || property.is_none()
                && constructor_method
                    .stmt
                    .as_ref()
                    .is_some_and(|body| uses_variable(body, &format!("${OLD_PROPERTY}")))
        {
            return None;
        }
        let vote_method = method_index(class, "voteOnAttribute")?;
        let vote = method_at(class, vote_method)?;
        let Some(Node::Parameter(token_parameter)) = vote.params.as_ref().and_then(|params| params.get(2)) else {
            return None;
        };
        let Some(Node::ExprVariable(token_variable)) = token_parameter.var.as_ref() else {
            return None;
        };
        let token_name = identifier_name(token_variable.name.as_ref())?.to_string();
        let calls = is_granted_calls(node, vote, property.map(|_| constructor_method))?;
        Some(Plan {
            constructor,
            parameter,
            property,
            vote_method,
            token_name,
            calls,
        })
    }

    fn apply<'a>(&self, arena: &'a Arena, node: &mut Node<'a>) {
        let Node::StmtClass(class) = node else {
            return;
        };
        let Some(statements) = class.stmts.as_mut() else {
            return;
        };
        if let Some(Node::StmtPropertyList(list)) = self.property.and_then(|index| statements.get_mut(index)) {
            let trivia = list
                .r#type
                .as_ref()
                .and_then(leading_token)
                .and_then(|token| token.free_floating);
            list.r#type = Some(fully_qualified_name(arena, ACCESS_DECISION_MANAGER, trivia));
            for property in list.props.iter_mut().flatten() {
                if let Node::StmtProperty(property) = property
                    && let Some(Node::ExprVariable(variable)) = property.var.as_mut()
                    && let Some(name) = variable.name.as_mut()
                {
                    rename(arena, name, &format!("${NEW_PROPERTY}"));
                }
            }
        }
        if self.property.is_some()
            && let Some(Node::StmtClassMethod(constructor)) = statements.get_mut(self.constructor)
            && let Some(body) = constructor.stmt.as_mut()
        {
            rename_in_constructor(arena, body);
        }
        if let Some(Node::StmtClassMethod(constructor)) = statements.get_mut(self.constructor)
            && let Some(Node::Parameter(parameter)) = constructor
                .params
                .as_mut()
                .and_then(|params| params.get_mut(self.parameter))
        {
            let trivia = parameter
                .r#type
                .as_ref()
                .and_then(leading_token)
                .and_then(|token| token.free_floating);
            parameter.r#type = Some(fully_qualified_name(arena, ACCESS_DECISION_MANAGER, trivia));
            if let Some(Node::ExprVariable(variable)) = parameter.var.as_mut()
                && let Some(name) = variable.name.as_mut()
            {
                rename(arena, name, &format!("${NEW_PROPERTY}"));
            }
        }
        let Some(vote) = statements.get_mut(self.vote_method) else {
            return;
        };
        inspect_mut(vote, &mut |node| {
            let address = node_address(node);
            if let Node::ExprMethodCall(call) = node
                && self.calls.contains(&address)
            {
                if let Some(Node::ExprPropertyFetch(fetch)) = call.var.as_mut()
                    && let Some(property) = fetch.prop.as_mut()
                {
                    rename(arena, property, NEW_PROPERTY);
                }
                if let Some(method) = call.method.as_mut() {
                    rename(arena, method, "decide");
                }
                decide_arguments(arena, call, &self.token_name);
            }
            true
        });
    }
}

fn method_index(class: &StmtClass<'_>, name: &str) -> Option<usize> {
    let found = find_method(Some(class), name)?;
    class
        .stmts
        .iter()
        .flatten()
        .position(|statement| matches!(statement, Node::StmtClassMethod(method) if std::ptr::eq(&**method, found)))
}

fn method_at<'t, 'a>(class: &'t StmtClass<'a>, index: usize) -> Option<&'t StmtClassMethod<'a>> {
    match class.stmts.as_ref()?.get(index)? {
        Node::StmtClassMethod(method) => Some(method),
        _ => None,
    }
}

fn is_checker_type(node: Option<&Node<'_>>) -> bool {
    node.and_then(resolved_name)
        .is_some_and(|name| is_name(name, AUTHORIZATION_CHECKER_INTERFACE))
}

fn is_private(parameter: &php_parser::ast::Parameter<'_>) -> bool {
    parameter
        .modifiers
        .iter()
        .flatten()
        .any(|modifier| identifier_name(Some(modifier)).is_some_and(|name| name.eq_ignore_ascii_case("private")))
}

/// The constructor and parameter index of the `$authorizationChecker` typed AuthorizationCheckerInterface, with the
/// statement index of the one `$authorizationChecker` property of that type it fills, else private promoted.
fn checker(class: &StmtClass<'_>) -> Option<(usize, usize, Option<usize>)> {
    let old_variable = format!("${OLD_PROPERTY}");
    let mut property = None;
    for (index, statement) in class.stmts.iter().flatten().enumerate() {
        if let Node::StmtPropertyList(list) = statement
            && is_checker_type(list.r#type.as_ref())
        {
            let props = list.props.as_deref().unwrap_or_default();
            let [Node::StmtProperty(single)] = props else {
                return None;
            };
            if property.is_some() || variable_name(single.var.as_ref()) != Some(old_variable.as_str()) {
                return None;
            }
            property = Some(index);
        }
    }
    let constructor = method_index(class, "__construct")?;
    let method = method_at(class, constructor)?;
    let old_variable = format!("${OLD_PROPERTY}");
    let mut found = None;
    for (index, parameter) in method.params.iter().flatten().enumerate() {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        if !is_checker_type(parameter.r#type.as_ref()) {
            continue;
        }
        let promoted = parameter
            .modifiers
            .as_ref()
            .is_some_and(|modifiers| !modifiers.is_empty());
        if found.is_some()
            || variable_name(parameter.var.as_ref()) != Some(old_variable.as_str())
            || if property.is_some() {
                promoted
            } else {
                !is_private(parameter)
            }
        {
            return None;
        }
        found = Some(index);
    }
    found.map(|parameter| (constructor, parameter, property))
}

/// Renames `$authorizationChecker` and `$this->authorizationChecker` in the constructor body.
fn rename_in_constructor<'a>(arena: &'a Arena, body: &mut Node<'a>) {
    let old_variable = format!("${OLD_PROPERTY}");
    inspect_mut(body, &mut |node| {
        match node {
            Node::ExprVariable(variable) if identifier_name(variable.name.as_ref()) == Some(old_variable.as_str()) => {
                if let Some(name) = variable.name.as_mut() {
                    rename(arena, name, &format!("${NEW_PROPERTY}"));
                }
            }
            Node::ExprPropertyFetch(_) if is_checker_fetch(node) => {
                if let Node::ExprPropertyFetch(fetch) = node
                    && let Some(property) = fetch.prop.as_mut()
                {
                    rename(arena, property, NEW_PROPERTY);
                }
            }
            _ => {}
        }
        true
    });
}

fn declares_property(class: &StmtClass<'_>, name: &str) -> bool {
    let variable = format!("${name}");
    for statement in class.stmts.iter().flatten() {
        let Node::StmtPropertyList(list) = statement else {
            continue;
        };
        for property in list.props.iter().flatten() {
            if let Node::StmtProperty(typed) = property
                && variable_name(typed.var.as_ref()) == Some(variable.as_str())
            {
                return true;
            }
        }
    }
    let Some(constructor) = find_method(Some(class), "__construct") else {
        return false;
    };
    constructor.params.iter().flatten().any(|parameter| {
        matches!(parameter, Node::Parameter(parameter)
            if parameter.modifiers.as_ref().is_some_and(|modifiers| !modifiers.is_empty())
                && variable_name(parameter.var.as_ref()) == Some(variable.as_str()))
    })
}

fn uses_variable(body: &Node<'_>, name: &str) -> bool {
    let mut found = false;
    inspect(body, &mut |node| {
        if variable_name(Some(node)) == Some(name) {
            found = true;
        }
        !found
    });
    found
}

/// The addresses of the `$this->authorizationChecker->isGranted()` calls of voteOnAttribute(), none when the
/// property is used any other way or anywhere else in the class but the constructor it is assigned in.
fn is_granted_calls(
    class: &Node<'_>,
    vote: &StmtClassMethod<'_>,
    assigning_constructor: Option<&StmtClassMethod<'_>>,
) -> Option<HashSet<usize>> {
    let mut allowed = HashSet::new();
    let mut calls = HashSet::new();
    if let Some(body) = assigning_constructor.and_then(|constructor| constructor.stmt.as_ref()) {
        inspect(body, &mut |node| {
            if let Node::ExprAssign(assign) = node
                && let Some(fetch) = assign.var.as_ref()
                && is_checker_fetch(fetch)
                && variable_name(assign.expr.as_ref()) == Some(format!("${OLD_PROPERTY}").as_str())
            {
                allowed.insert(node_address(fetch));
            }
            true
        });
    }
    if let Some(body) = vote.stmt.as_ref() {
        inspect(body, &mut |node| {
            if let Node::ExprMethodCall(call) = node
                && let Some(fetch) = call.var.as_ref()
                && is_checker_fetch(fetch)
                && is_granted(call)
            {
                allowed.insert(node_address(fetch));
                calls.insert(node_address(node));
            }
            true
        });
    }
    let mut clean = true;
    inspect(class, &mut |node| {
        if is_checker_fetch(node) && !allowed.contains(&node_address(node)) {
            clean = false;
        }
        if let Node::ScalarString(scalar) = node
            && text(scalar.value).contains(OLD_PROPERTY)
        {
            clean = false;
        }
        clean
    });
    (clean && !calls.is_empty()).then_some(calls)
}

fn is_granted(call: &ExprMethodCall<'_>) -> bool {
    let arguments = call.args.as_deref().unwrap_or_default();
    identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("isGranted"))
        && (1..=2).contains(&arguments.len())
        && positional_arguments(arguments).is_some()
}

fn is_checker_fetch(node: &Node<'_>) -> bool {
    let Node::ExprPropertyFetch(fetch) = node else {
        return false;
    };
    variable_name(fetch.var.as_ref()) == Some("$this") && identifier_name(fetch.prop.as_ref()) == Some(OLD_PROPERTY)
}

/// Turns `($attribute, $subject)` into `($token, [$attribute], $subject)`.
fn decide_arguments<'a>(arena: &'a Arena, call: &mut ExprMethodCall<'a>, token_name: &str) {
    let Some(Node::ExprFunctionCall(template)) = parse_expression(arena, &format!("x({token_name}, [null])")) else {
        return;
    };
    let Some(mut arguments) = call.args.take() else {
        return;
    };
    let subject = if arguments.len() == 2 { arguments.pop() } else { None };
    let attribute = match arguments.first_mut() {
        Some(Node::Argument(argument)) => argument.expr.take(),
        _ => None,
    };
    if let Some(mut attribute) = attribute
        && let Some(Node::Argument(argument)) = template.args.as_mut().and_then(|args| args.get_mut(1))
        && let Some(Node::ExprArray(array)) = argument.expr.as_mut()
        && let Some(Node::ExprArrayItem(item)) = array.items.as_mut().and_then(|items| items.first_mut())
    {
        set_leading(arena, &mut attribute, None);
        item.val = Some(attribute);
    }
    let mut arguments = template.args.take();
    let mut separators = template.separator_tkns.take();
    if let Some(subject) = subject {
        append_to_list(arena, &mut arguments, &mut separators, subject);
    }
    call.args = arguments;
    call.separator_tkns = separators;
}

fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    match node {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::AuthorizationCheckerToAccessDecisionManagerInVoter;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(
            &AuthorizationCheckerToAccessDecisionManagerInVoter::new(),
            source,
            expected,
        );
    }

    #[test]
    fn retypes_the_checker_and_calls_decide() {
        check(
            "<?php
use Symfony\\Component\\Security\\Core\\Authorization\\AuthorizationCheckerInterface;
use Symfony\\Component\\Security\\Core\\Authorization\\Voter\\Voter;
use Symfony\\Component\\Security\\Core\\Authentication\\Token\\TokenInterface;
final class AuthorizationCheckerVoter extends Voter
{
    public function __construct(
        private AuthorizationCheckerInterface $authorizationChecker
    ) {}
    protected function supports(string $attribute, mixed $subject): bool
    {
        return true;
    }
    protected function voteOnAttribute(string $attribute, $subject, TokenInterface $token): bool
    {
        return $this->authorizationChecker->isGranted('ROLE_ADMIN');
    }
}",
            "<?php
use Symfony\\Component\\Security\\Core\\Authorization\\AuthorizationCheckerInterface;
use Symfony\\Component\\Security\\Core\\Authorization\\Voter\\Voter;
use Symfony\\Component\\Security\\Core\\Authentication\\Token\\TokenInterface;
final class AuthorizationCheckerVoter extends Voter
{
    public function __construct(
        private \\Symfony\\Component\\Security\\Core\\Authorization\\AccessDecisionManagerInterface $accessDecisionManager
    ) {}
    protected function supports(string $attribute, mixed $subject): bool
    {
        return true;
    }
    protected function voteOnAttribute(string $attribute, $subject, TokenInterface $token): bool
    {
        return $this->accessDecisionManager->decide($token, ['ROLE_ADMIN']);
    }
}",
        );
    }

    #[test]
    fn passes_the_subject_on_to_decide() {
        check(
            "<?php
use Symfony\\Component\\Security\\Core\\Authorization\\AuthorizationCheckerInterface;
use Symfony\\Component\\Security\\Core\\Authorization\\Voter\\Voter;
use Symfony\\Component\\Security\\Core\\Authentication\\Token\\TokenInterface;
final class AuthorizationCheckerVoterWithSubject extends Voter
{
    public function __construct(
        private AuthorizationCheckerInterface $authorizationChecker
    ) {}
    protected function supports(string $attribute, mixed $subject): bool
    {
        return true;
    }
    protected function voteOnAttribute(string $attribute, $subject, TokenInterface $token): bool
    {
        return $this->authorizationChecker->isGranted('ROLE_ADMIN', $subject);
    }
}",
            "<?php
use Symfony\\Component\\Security\\Core\\Authorization\\AuthorizationCheckerInterface;
use Symfony\\Component\\Security\\Core\\Authorization\\Voter\\Voter;
use Symfony\\Component\\Security\\Core\\Authentication\\Token\\TokenInterface;
final class AuthorizationCheckerVoterWithSubject extends Voter
{
    public function __construct(
        private \\Symfony\\Component\\Security\\Core\\Authorization\\AccessDecisionManagerInterface $accessDecisionManager
    ) {}
    protected function supports(string $attribute, mixed $subject): bool
    {
        return true;
    }
    protected function voteOnAttribute(string $attribute, $subject, TokenInterface $token): bool
    {
        return $this->accessDecisionManager->decide($token, ['ROLE_ADMIN'], $subject);
    }
}",
        );
    }

    #[test]
    fn leaves_a_checker_used_outside_isgranted_untouched() {
        let source = "<?php
use Symfony\\Component\\Security\\Core\\Authorization\\AuthorizationCheckerInterface;
use Symfony\\Component\\Security\\Core\\Authorization\\Voter\\Voter;
final class SomeVoter extends Voter
{
    public function __construct(
        private AuthorizationCheckerInterface $authorizationChecker
    ) {}
    protected function supports(string $attribute, mixed $subject): bool
    {
        return $this->authorizationChecker->isGranted('ROLE_USER');
    }
    protected function voteOnAttribute(string $attribute, $subject, $token): bool
    {
        return $this->authorizationChecker->isGranted('ROLE_ADMIN');
    }
}";
        check(source, source);
    }

    #[test]
    fn retypes_a_plain_checker_property_and_its_constructor_assignment() {
        check(
            "<?php
use Symfony\\Component\\Security\\Core\\Authorization\\AuthorizationCheckerInterface;
use Symfony\\Component\\Security\\Core\\Authorization\\Voter\\Voter;
final class SomeVoter extends Voter
{
    private AuthorizationCheckerInterface $authorizationChecker;
    public function __construct(AuthorizationCheckerInterface $authorizationChecker)
    {
        $this->authorizationChecker = $authorizationChecker;
    }
    protected function voteOnAttribute(string $attribute, $subject, $token): bool
    {
        return $this->authorizationChecker->isGranted('ROLE_ADMIN');
    }
}",
            "<?php
use Symfony\\Component\\Security\\Core\\Authorization\\AuthorizationCheckerInterface;
use Symfony\\Component\\Security\\Core\\Authorization\\Voter\\Voter;
final class SomeVoter extends Voter
{
    private \\Symfony\\Component\\Security\\Core\\Authorization\\AccessDecisionManagerInterface $accessDecisionManager;
    public function __construct(\\Symfony\\Component\\Security\\Core\\Authorization\\AccessDecisionManagerInterface $accessDecisionManager)
    {
        $this->accessDecisionManager = $accessDecisionManager;
    }
    protected function voteOnAttribute(string $attribute, $subject, $token): bool
    {
        return $this->accessDecisionManager->decide($token, ['ROLE_ADMIN']);
    }
}",
        );
    }

    #[test]
    fn leaves_a_plain_checker_property_assigned_something_else_untouched() {
        let source = "<?php
use Symfony\\Component\\Security\\Core\\Authorization\\AuthorizationCheckerInterface;
use Symfony\\Component\\Security\\Core\\Authorization\\Voter\\Voter;
final class SomeVoter extends Voter
{
    private AuthorizationCheckerInterface $authorizationChecker;
    public function __construct(AuthorizationCheckerInterface $authorizationChecker)
    {
        $this->authorizationChecker = new SomeChecker($authorizationChecker);
    }
    protected function voteOnAttribute(string $attribute, $subject, $token): bool
    {
        return $this->authorizationChecker->isGranted('ROLE_ADMIN');
    }
}";
        check(source, source);
    }
}
