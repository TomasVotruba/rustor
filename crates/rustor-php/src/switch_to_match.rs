//! Rewrites a switch into the match expression PHP 8.0 added, porting
//! Rector's ChangeSwitchToMatchRector: every case returns, every case assigns
//! the same target, or every case evaluates one expression, a throw fitting any
//! of them. A switch without a default takes the `return` or `throw` right
//! after it as the default arm. The switch stays when its case values differ
//! in type, when its subject is an object, or when match's strict comparison
//! could pick another arm than switch's loose one.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{
    Arena, ExprAssign, ExprCastString, ExprConstFetch, ExprMatch, ExprThrow, IntoNode, MatchArm, Name, Node, Parameter,
    StmtClass, StmtExpression, StmtReturn, StmtSwitch, Vec,
};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::blankline;
use rustor_base::rule::internal::flow::Kind as NativeKind;
use rustor_base::rule::internal::localvalue::Values;
use rustor_base::rule::internal::nodeutil::{identifier_name, is_boolean_constant, name_part, text};
use rustor_base::rule::internal::nodewalk::{
    clone, indentation, inspect, leading_token, reindent, rewrite_statements, set_leading_trivia, token_text,
};
use rustor_base::rule::internal::tokens::{self, Trivia};
use rustor_base::rule::internal::types::Types;

/// The indentation one nesting level adds.
const INDENT_STEP: &str = "    ";

/// Rewrites a switch into a match expression.
#[derive(Default)]
pub struct SwitchToMatch {
    php_version: Option<Version>,
}

impl SwitchToMatch {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        SwitchToMatch {
            php_version: Some(php_version),
        }
    }
}

impl Rule for SwitchToMatch {
    fn name(&self) -> &'static str {
        "switch-to-match"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return false;
        }
        let plans = plan(root, context);
        if plans.is_empty() {
            return false;
        }
        let arena = context.arena;
        rewrite_statements(root, &mut |statements| rewrite(arena, statements, &plans));
        true
    }
}

/// What a case body does with its value.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum ArmKind {
    Normal,
    Return,
    Assign,
    Throw,
}

/// Where an arm's expression comes from: the body of the case at an index of
/// the switch, or the statement after the switch.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Case(usize),
    Next,
}

/// One future match arm: the indexes of the cases whose values share a body
/// (none for the default), where its expression comes from, and the comments
/// of its cases and body, which move in front of the arm.
struct ArmSpec<'a> {
    conds: Option<std::vec::Vec<usize>>,
    source: Source,
    kind: ArmKind,
    comments: std::vec::Vec<Token<'a>>,
    body_indent: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Expression,
    Assign,
    Return,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Subject {
    Keep,
    String,
    True,
}

/// The decision taken for one switch, before the tree changes.
struct Plan<'a> {
    arms: std::vec::Vec<ArmSpec<'a>>,
    mode: Mode,
    subject: Subject,
    remove_next: bool,
    indent: String,
}

fn address(switch: &StmtSwitch<'_>) -> usize {
    std::ptr::from_ref(switch) as usize
}

/// Decides every switch sitting in a statement list, keyed by address.
fn plan<'a>(root: &Node<'a>, context: &FileContext<'a>) -> HashMap<usize, Plan<'a>> {
    let types = TypeResolver::new(root, context);
    let by_reference = by_reference_switches(root);
    let mut plans = HashMap::new();
    inspect(root, &mut |node| {
        let statements = statements(node);
        for (index, statement) in statements.iter().enumerate() {
            let Node::StmtSwitch(switch) = statement else {
                continue;
            };
            let switch: &StmtSwitch<'a> = switch;
            if by_reference.contains(&address(switch)) {
                continue;
            }
            if let Some(plan) = convert(statement, switch, statements.get(index + 1), &types) {
                plans.insert(address(switch), plan);
            }
        }
        true
    });
    plans
}

/// The statement list a node holds, as [`rewrite_statements`] reaches them.
fn statements<'t, 'a>(node: &'t Node<'a>) -> &'t [Node<'a>] {
    let statements = match node {
        Node::Root(n) => &n.stmts,
        Node::StmtCase(n) => &n.stmts,
        Node::StmtCatch(n) => &n.stmts,
        Node::StmtClass(n) => &n.stmts,
        Node::StmtDefault(n) => &n.stmts,
        Node::StmtFinally(n) => &n.stmts,
        Node::StmtFunction(n) => &n.stmts,
        Node::StmtEnum(n) => &n.stmts,
        Node::StmtInterface(n) => &n.stmts,
        Node::StmtNamespace(n) => &n.stmts,
        Node::StmtStmtList(n) => &n.stmts,
        Node::StmtTrait(n) => &n.stmts,
        Node::StmtTry(n) => &n.stmts,
        Node::ExprClosure(n) => &n.stmts,
        _ => return &[],
    };
    statements.as_deref().unwrap_or_default()
}

/// The switches inside a function that returns by reference, where Rector
/// leaves them.
fn by_reference_switches(root: &Node<'_>) -> HashSet<usize> {
    let mut switches = HashSet::new();
    inspect(root, &mut |node| {
        let by_reference = match node {
            Node::StmtFunction(n) => n.ampersand_tkn.is_some(),
            Node::StmtClassMethod(n) => n.ampersand_tkn.is_some(),
            Node::ExprClosure(n) => n.ampersand_tkn.is_some(),
            Node::ExprArrowFunction(n) => n.ampersand_tkn.is_some(),
            _ => false,
        };
        if by_reference {
            inspect(node, &mut |child| {
                if let Node::StmtSwitch(switch) = child {
                    switches.insert(address(switch));
                }
                true
            });
        }
        true
    });
    switches
}

/// A case or the default, keyed by its place in the switch.
#[derive(Clone, Copy)]
struct SwitchCase<'t, 'a> {
    key: usize,
    /// The place in the switch, which a moved default keeps
    index: usize,
    cond: Option<&'t Node<'a>>,
    stmts: &'t [Node<'a>],
    leading: Trivia<'a>,
}

fn cases_of<'t, 'a>(node: &'t StmtSwitch<'a>) -> std::vec::Vec<SwitchCase<'t, 'a>> {
    let mut cases = std::vec::Vec::new();
    for (key, case_node) in node.cases.iter().flatten().enumerate() {
        let leading = leading_token(case_node).and_then(|token| token.free_floating);
        match case_node {
            Node::StmtCase(case) => cases.push(SwitchCase {
                key,
                index: key,
                cond: case.cond.as_ref(),
                stmts: case.stmts.as_deref().unwrap_or_default(),
                leading,
            }),
            Node::StmtDefault(case) => cases.push(SwitchCase {
                key,
                index: key,
                cond: None,
                stmts: case.stmts.as_deref().unwrap_or_default(),
                leading,
            }),
            _ => {}
        }
    }
    cases
}

/// The value of the case at key.
fn case_cond<'t, 'a>(switch: &'t StmtSwitch<'a>, key: usize) -> Option<&'t Node<'a>> {
    match switch.cases.as_deref()?.get(key)? {
        Node::StmtCase(case) => case.cond.as_ref(),
        _ => None,
    }
}

/// The case values of an arm.
fn arm_conds<'t, 'a>(switch: &'t StmtSwitch<'a>, arm: &ArmSpec<'_>) -> std::vec::Vec<&'t Node<'a>> {
    arm.conds
        .iter()
        .flatten()
        .filter_map(|&key| case_cond(switch, key))
        .collect()
}

/// The assignment an arm evaluates, if it is one.
fn arm_assign<'t, 'a>(
    switch: &'t StmtSwitch<'a>,
    next: Option<&'t Node<'a>>,
    arm: &ArmSpec<'_>,
) -> Option<&'t ExprAssign<'a>> {
    let expr = match arm.source {
        Source::Case(key) => match switch.cases.as_deref()?.get(key)? {
            Node::StmtCase(case) => case.stmts.as_deref()?.first()?,
            Node::StmtDefault(case) => case.stmts.as_deref()?.first()?,
            _ => return None,
        },
        Source::Next => next?,
    };
    let expr = match expr {
        Node::StmtExpression(statement) => statement.expr.as_ref()?,
        Node::StmtReturn(statement) => statement.expr.as_ref()?,
        _ => return None,
    };
    match expr {
        Node::ExprAssign(assign) => Some(assign),
        _ => None,
    }
}

/// The target the first assigning arm writes.
fn first_target<'t, 'a>(
    switch: &'t StmtSwitch<'a>,
    next: Option<&'t Node<'a>>,
    arms: &[ArmSpec<'_>],
) -> Option<&'t Node<'a>> {
    arms.iter()
        .find_map(|arm| arm_assign(switch, next, arm))
        .and_then(|assign| assign.var.as_ref())
}

/// Decides whether the switch becomes a match and how.
fn convert<'t, 'a>(
    statement: &'t Node<'a>,
    node: &'t StmtSwitch<'a>,
    next: Option<&'t Node<'a>>,
    types: &TypeResolver<'t, 'a>,
) -> Option<Plan<'a>> {
    let arms = resolve_arms(node)?;
    if should_skip_switch(node, &arms, next, types) || !have_match_potential(node, next, &arms) {
        return None;
    }
    let is_return = arms.iter().any(|arm| arm.kind == ArmKind::Return);
    let cond = node.cond.as_ref()?;
    if types.is_object(cond) {
        return None;
    }
    let (arms, remove_next) = with_next_default(node, arms, next)?;
    if types.is_loose_comparison_changed(node, cond, &arms) || !arms.iter().any(|arm| arm.conds.is_none()) {
        return None;
    }

    let mut subject = Subject::Keep;
    if types.casts_to_string(node, cond, &arms) {
        subject = Subject::String;
    }
    if is_dynamic_bool(node, cond, &arms) {
        subject = Subject::True;
    }
    let mode = if first_target(node, next, &arms).is_some() {
        Mode::Assign
    } else if is_return {
        Mode::Return
    } else {
        Mode::Expression
    };
    Some(Plan {
        arms,
        mode,
        subject,
        remove_next: remove_next && is_return,
        indent: indentation(statement),
    })
}

/// Reads the cases into arms as Rector's SwitchExprsResolver does, failing on
/// a case body that does not fit.
fn resolve_arms<'a>(node: &StmtSwitch<'a>) -> Option<std::vec::Vec<ArmSpec<'a>>> {
    let cases = cases_of(node);
    if !cases.iter().all(is_valid_case) || cases.iter().any(|current| has_var_doc(current.stmts)) {
        return None;
    }
    // read before the default moves, as they depend on the written order
    let mut comments = case_comments(&cases);
    let cases = move_default_case_to_last(cases);

    let mut empty_conds = std::collections::VecDeque::new();
    for current in &cases {
        if !current.stmts.is_empty() {
            continue;
        }
        current.cond?;
        empty_conds.push_back(current.key);
    }

    let mut arms = std::vec::Vec::new();
    for current in &cases {
        let Some(first) = current.stmts.first() else {
            continue;
        };
        let conds = current.cond.map(|_| {
            let mut conds = std::vec::Vec::new();
            while let Some(&key) = empty_conds.front()
                && key <= current.key
            {
                conds.push(key);
                empty_conds.pop_front();
            }
            conds.push(current.key);
            conds
        });
        let kind = match first {
            Node::StmtThrow(_) => ArmKind::Throw,
            Node::StmtReturn(statement) => {
                statement.expr.as_ref()?;
                ArmKind::Return
            }
            Node::StmtExpression(statement) => match &statement.expr {
                Some(Node::ExprThrow(_)) => ArmKind::Throw,
                Some(Node::ExprAssign(_)) => ArmKind::Assign,
                _ => ArmKind::Normal,
            },
            _ => return None,
        };
        arms.push(ArmSpec {
            conds,
            source: Source::Case(current.index),
            kind,
            comments: comments.remove(&current.index).unwrap_or_default(),
            body_indent: indentation(first),
        });
    }
    Some(arms)
}

/// The comments of each case with a body, by its place in the switch: those above it and above the empty cases
/// falling into it, those in front of its body, and the one closing its last line.
fn case_comments<'a>(cases: &[SwitchCase<'_, 'a>]) -> HashMap<usize, std::vec::Vec<Token<'a>>> {
    let mut comments: HashMap<usize, std::vec::Vec<Token<'a>>> = HashMap::new();
    let mut pending = std::vec::Vec::new();
    let mut previous: Option<&SwitchCase<'_, 'a>> = None;
    for current in cases {
        let leading = current.leading.unwrap_or_default();
        let above = match previous {
            Some(previous) if !previous.stmts.is_empty() => {
                let (closing, above) = leading.split_at(tokens::same_line_trivia(leading));
                comments
                    .entry(previous.index)
                    .or_default()
                    .extend(trivia_comments(closing));
                above
            }
            _ => leading,
        };
        pending.extend(trivia_comments(above));
        previous = Some(current);
        if !current.stmts.is_empty() {
            pending.extend(body_comments(current.stmts));
            comments.insert(current.index, std::mem::take(&mut pending));
        }
    }
    comments
}

/// Accepts an empty case, a body ending in a break after one statement, a
/// single return, or any single statement in the default.
fn is_valid_case(current: &SwitchCase<'_, '_>) -> bool {
    match current.stmts {
        [] => true,
        [_, second] => matches!(second, Node::StmtBreak(_)),
        // a statement-level throw is an expression statement in nikic/php-parser,
        // which Rector does not count as a throw here
        [Node::StmtReturn(_)] => true,
        [_] => current.cond.is_none(),
        _ => false,
    }
}

/// Moves a default with a body behind the other cases, dropping the empty
/// cases falling into it.
fn move_default_case_to_last<'t, 'a>(cases: std::vec::Vec<SwitchCase<'t, 'a>>) -> std::vec::Vec<SwitchCase<'t, 'a>> {
    for (index, current) in cases.iter().enumerate() {
        if current.cond.is_some() {
            continue;
        }
        if index == cases.len() - 1 || current.stmts.is_empty() {
            return cases;
        }
        let mut first = index;
        while first > 0 && cases[first - 1].stmts.is_empty() {
            first -= 1;
        }
        let mut moved: std::vec::Vec<SwitchCase<'t, 'a>> = cases[..first].to_vec();
        moved.extend_from_slice(&cases[index + 1..]);
        moved.push(SwitchCase {
            key: cases.len(),
            ..*current
        });
        return moved;
    }
    cases
}

/// Ports Rector's MatchSwitchAnalyzer::shouldSkipSwitch.
fn should_skip_switch(
    node: &StmtSwitch<'_>,
    arms: &[ArmSpec<'_>],
    next: Option<&Node<'_>>,
    types: &TypeResolver<'_, '_>,
) -> bool {
    if arms.is_empty() || !has_each_case_break(node) || types.has_different_type_cases(node) {
        return true;
    }
    let cases = cases_of(node);
    if cases
        .iter()
        .any(|current| current.cond.is_some() && without_breaks(current.stmts) != 1)
    {
        return false;
    }
    if let Some(default) = cases.iter().find(|current| current.cond.is_none())
        && without_breaks(default.stmts) == 1
    {
        return false;
    }
    if is_next_return_of_assigned(&cases, next) {
        return false;
    }
    !matches!(next, Some(Node::StmtThrow(_)))
}

/// Whether a `return` with a value after the switch returns whatever every
/// case assigns.
fn is_next_return_of_assigned(cases: &[SwitchCase<'_, '_>], next: Option<&Node<'_>>) -> bool {
    let Some(Node::StmtReturn(return_node)) = next else {
        return false;
    };
    let Some(returned) = &return_node.expr else {
        return false;
    };
    for current in cases {
        for statement in current.stmts {
            if let Node::StmtExpression(expression) = statement
                && let Some(Node::ExprAssign(assign)) = &expression.expr
                && !same_node(assign.var.as_ref(), Some(returned))
            {
                return false;
            }
        }
    }
    true
}

fn without_breaks(statements: &[Node<'_>]) -> usize {
    statements
        .iter()
        .filter(|statement| !matches!(statement, Node::StmtBreak(_)))
        .count()
}

/// Whether every case but the last ends in a break or return, or is empty; a
/// lone case has to return.
fn has_each_case_break(node: &StmtSwitch<'_>) -> bool {
    let cases = cases_of(node);
    if let [only] = cases.as_slice() {
        return only
            .stmts
            .iter()
            .any(|statement| matches!(statement, Node::StmtReturn(_)));
    }
    for (index, current) in cases.iter().enumerate() {
        if index == cases.len() - 1 {
            return true;
        }
        if current.stmts.is_empty() {
            continue;
        }
        if !current
            .stmts
            .iter()
            .any(|statement| matches!(statement, Node::StmtBreak(_) | Node::StmtReturn(_)))
        {
            return false;
        }
    }
    true
}

/// Whether the arms share one kind, throws aside, and assign at most one
/// target.
fn have_match_potential<'t, 'a>(node: &'t StmtSwitch<'a>, next: Option<&'t Node<'a>>, arms: &[ArmSpec<'_>]) -> bool {
    let mut kinds = HashSet::new();
    let mut targets = HashSet::new();
    for arm in arms {
        if arm.kind != ArmKind::Throw {
            kinds.insert(arm.kind);
        }
        if let Some(assign) = arm_assign(node, next, arm) {
            targets.insert(target_key(assign.var.as_ref()));
        }
    }
    kinds.len() <= 1 && targets.len() <= 1
}

/// Names an assigned target the way Rector compares them: a dim fetch by its
/// text, anything else by its node type and name.
fn target_key(target: Option<&Node<'_>>) -> String {
    let text_of = |node: Option<&Node<'_>>| node.map(token_text).unwrap_or_default();
    match target {
        Some(node @ Node::ExprArrayDimFetch(_)) => format!("dim:{}", token_text(node)),
        Some(Node::ExprVariable(node)) => format!("variable:{}", text_of(node.name.as_ref())),
        Some(Node::ExprPropertyFetch(node)) => format!("property:{}", text_of(node.prop.as_ref())),
        Some(Node::ExprStaticPropertyFetch(node)) => format!("static:{}", text_of(node.prop.as_ref())),
        other => format!("other:{}", text_of(other)),
    }
}

/// Adds the default a switch without one finds in the statement after it: a
/// throw, or a return - of the assigned target when the cases assign.
fn with_next_default<'a>(
    node: &StmtSwitch<'a>,
    mut arms: std::vec::Vec<ArmSpec<'a>>,
    next: Option<&Node<'a>>,
) -> Option<(std::vec::Vec<ArmSpec<'a>>, bool)> {
    if arms.iter().any(|arm| arm.conds.is_none()) {
        return Some((arms, false));
    }
    let mut remove_next = false;
    if let Some(statement @ Node::StmtThrow(_)) = next {
        arms.push(ArmSpec {
            conds: None,
            source: Source::Next,
            kind: ArmKind::Return,
            comments: body_comments(std::slice::from_ref(statement)),
            body_indent: indentation(statement),
        });
        remove_next = true;
    }
    if let Some(statement @ Node::StmtReturn(return_node)) = next
        && let Some(returned) = &return_node.expr
    {
        let target = first_target(node, next, &arms);
        if matches!(target, Some(Node::ExprArrayDimFetch(_))) {
            return None;
        }
        if target.is_some() && !same_node(Some(returned), target) {
            return None;
        }
        remove_next = target.is_none();
        arms.push(ArmSpec {
            conds: None,
            source: Source::Next,
            kind: ArmKind::Return,
            comments: body_comments(std::slice::from_ref(statement)),
            body_indent: indentation(statement),
        });
    }
    Some((arms, remove_next))
}

/// Whether every case value is a bool expression, which a match over `true`
/// tests, unless the subject is already a bool literal.
fn is_dynamic_bool(node: &StmtSwitch<'_>, subject: &Node<'_>, arms: &[ArmSpec<'_>]) -> bool {
    if is_bool_literal(subject) {
        return false;
    }
    let mut changed = false;
    for arm in arms {
        for cond in arm_conds(node, arm) {
            if !is_bool_expression(cond) {
                return false;
            }
            changed = true;
        }
    }
    changed
}

/// Whether two nodes print the same, comments aside.
fn same_node(left: Option<&Node<'_>>, right: Option<&Node<'_>>) -> bool {
    let text_of = |node: Option<&Node<'_>>| node.map(token_text).unwrap_or_default();
    text_of(left).trim() == text_of(right).trim()
}

/// The comments in front of a case body's first statement.
fn body_comments<'a>(statements: &[Node<'a>]) -> std::vec::Vec<Token<'a>> {
    let Some(leading) = statements.first().and_then(leading_token) else {
        return std::vec::Vec::new();
    };
    trivia_comments(leading.free_floating.unwrap_or_default()).collect()
}

fn trivia_comments<'t, 'a>(trivia: &'t [Token<'a>]) -> impl Iterator<Item = Token<'a>> + 't {
    trivia
        .iter()
        .filter(|trivia| trivia.id == TokenId::T_COMMENT || trivia.id == TokenId::T_DOC_COMMENT)
        .copied()
}

/// Whether a case statement carries an inline `@var` doc comment, which a match
/// arm would move away from the variable it types.
fn has_var_doc(statements: &[Node<'_>]) -> bool {
    statements.iter().filter_map(leading_token).any(|leading| {
        leading
            .free_floating
            .unwrap_or_default()
            .iter()
            .any(|trivia| trivia.id == TokenId::T_DOC_COMMENT && text(trivia.value).contains("@var"))
    })
}

/// Swaps each planned switch of a statement list for its match statement,
/// dropping the statement after it when the match took it as its default.
fn rewrite<'a>(arena: &'a Arena, statements: &mut Vec<'a, Node<'a>>, plans: &HashMap<usize, Plan<'a>>) {
    let planned = |node: &Node<'_>| matches!(node, Node::StmtSwitch(switch) if plans.contains_key(&address(switch)));
    if !statements.iter().any(planned) {
        return;
    }
    let mut items: std::vec::Vec<Option<Node<'a>>> = std::mem::replace(statements, Vec::new_in(arena))
        .into_iter()
        .map(Some)
        .collect();
    for index in 0..items.len() {
        let Some(mut node) = items[index].take() else {
            continue;
        };
        if let Node::StmtSwitch(switch) = &mut node
            && let Some(plan) = plans.get(&address(switch))
        {
            let next = items.get_mut(index + 1).and_then(Option::as_mut);
            let mut built = build_statement(arena, switch, next, plan);
            if plan.remove_next
                && let Some(slot) = items.get_mut(index + 1)
            {
                *slot = None;
                // Rector removes the switch and the statement after it and adds the match, with the switch's comments
                let is_first = statements.is_empty();
                blankline::place_added(arena, &mut built, is_first, true);
                if is_first && let Some(Some(after)) = items.get_mut(index + 2) {
                    blankline::close_up(arena, after);
                }
            }
            statements.push(built);
            continue;
        }
        statements.push(node);
    }
}

/// Assembles the `return match (…) { … };`, the `$target = match (…) { … };`
/// or the bare `match (…) { … };` standing in for the switch, taking over its
/// leading whitespace and comments.
fn build_statement<'a>(
    arena: &'a Arena,
    node: &mut StmtSwitch<'a>,
    mut next: Option<&mut Node<'a>>,
    plan: &Plan<'a>,
) -> Node<'a> {
    let mut cond = node.cond.take();
    if let Some(cond) = &mut cond {
        set_leading_trivia(arena, cond, None);
    }
    let subject = match plan.subject {
        Subject::Keep => cond,
        Subject::String => {
            if let Some(cond) = &mut cond {
                set_leading_trivia(arena, cond, tokens::whitespace(arena, " "));
            }
            Some(
                ExprCastString {
                    cast_tkn: Some(keyword(arena, TokenId::T_STRING_CAST, "(string)", "")),
                    expr: cond,
                    ..Default::default()
                }
                .node(arena),
            )
        }
        Subject::True => {
            let mut parts = Vec::new_in(arena);
            parts.push(name_part(arena, "true", None));
            Some(
                ExprConstFetch {
                    r#const: Some(
                        Name {
                            parts: Some(parts),
                            ..Default::default()
                        }
                        .node(arena),
                    ),
                    ..Default::default()
                }
                .node(arena),
            )
        }
    };

    let mut cases: std::vec::Vec<Node<'a>> = node.cases.take().into_iter().flatten().collect();
    let arm_indent = format!("{}{INDENT_STEP}", plan.indent);
    let mut target = None;
    let mut arms = Vec::new_in(arena);
    let mut separators = Vec::new_in(arena);
    for spec in &plan.arms {
        let expr = match spec.source {
            Source::Case(key) => cases.get_mut(key).and_then(|case| take_case_expr(arena, case)),
            Source::Next => next
                .as_deref_mut()
                .and_then(|next| next_expr(arena, next, plan.remove_next)),
        };
        let (mut value, var) = split_assign(expr);
        if target.is_none() {
            target = var;
        }
        if spec.source == Source::Next && !plan.remove_next {
            // the statement after the switch stays and shares the moved value
            if let Some(original) = next.as_deref_mut().and_then(shared_value) {
                place_value(arena, original, spec, &arm_indent);
            }
        }
        if let Some(value) = &mut value {
            place_value(arena, value, spec, &arm_indent);
        }
        let conds = spec.conds.as_ref().map(|keys| {
            keys.iter()
                .filter_map(|&key| match cases.get_mut(key) {
                    Some(Node::StmtCase(case)) => case.cond.take(),
                    _ => None,
                })
                .collect()
        });
        arms.push(build_arm(arena, spec, conds, value, &arm_indent));
        // a separator after every arm leaves the trailing comma match allows
        separators.push(tokens::char_token(arena, b','));
    }

    let mut match_node = ExprMatch {
        match_tkn: Some(keyword(arena, TokenId::T_MATCH, "match", " ")),
        open_parenthesis_tkn: Some(keyword(arena, TokenId::char(b'('), "(", " ")),
        expr: subject,
        close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
        open_curly_bracket_tkn: Some(keyword(arena, TokenId::char(b'{'), "{", " ")),
        arms: Some(arms),
        separator_tkns: Some(separators),
        close_curly_bracket_tkn: Some(keyword(arena, TokenId::char(b'}'), "}", &format!("\n{}", plan.indent))),
        ..Default::default()
    };

    let switch_leading: Trivia<'a> = node.switch_tkn.and_then(|token| token.free_floating);
    let semicolon = Some(tokens::char_token(arena, b';'));
    match (plan.mode, target) {
        (Mode::Assign, Some(mut target)) => {
            set_leading_trivia(arena, &mut target, switch_leading);
            StmtExpression {
                expr: Some(
                    ExprAssign {
                        var: Some(target),
                        equal_tkn: Some(keyword(arena, TokenId::char(b'='), "=", " ")),
                        expr: Some(match_node.node(arena)),
                        ..Default::default()
                    }
                    .node(arena),
                ),
                semi_colon_tkn: semicolon,
                ..Default::default()
            }
            .node(arena)
        }
        (Mode::Return, _) => {
            let return_token = keyword(arena, TokenId::T_RETURN, "return", "");
            StmtReturn {
                return_tkn: Some(tokens::with_trivia(arena, return_token, switch_leading)),
                expr: Some(match_node.node(arena)),
                semi_colon_tkn: semicolon,
                ..Default::default()
            }
            .node(arena)
        }
        _ => {
            match_node.match_tkn = match_node
                .match_tkn
                .map(|token| tokens::with_trivia(arena, token, switch_leading));
            StmtExpression {
                expr: Some(match_node.node(arena)),
                semi_colon_tkn: semicolon,
                ..Default::default()
            }
            .node(arena)
        }
    }
}

/// Takes the expression a case body evaluates; a throw statement becomes a
/// throw expression.
fn take_case_expr<'a>(arena: &'a Arena, case: &mut Node<'a>) -> Option<Node<'a>> {
    let statements = match case {
        Node::StmtCase(case) => case.stmts.as_mut()?,
        Node::StmtDefault(case) => case.stmts.as_mut()?,
        _ => return None,
    };
    match statements.first_mut()? {
        Node::StmtThrow(statement) => Some(throw_expr(arena, statement.throw_tkn, statement.expr.take())),
        Node::StmtReturn(statement) => statement.expr.take(),
        Node::StmtExpression(statement) => statement.expr.take(),
        _ => None,
    }
}

/// The expression the statement after the switch gives the default arm, a
/// copy when that statement stays.
fn next_expr<'a>(arena: &'a Arena, next: &mut Node<'a>, remove: bool) -> Option<Node<'a>> {
    match next {
        Node::StmtThrow(statement) => {
            let expr = if remove {
                statement.expr.take()
            } else {
                statement.expr.as_ref().map(|expr| clone(arena, expr))
            };
            Some(throw_expr(arena, statement.throw_tkn, expr))
        }
        Node::StmtReturn(statement) if remove => statement.expr.take(),
        Node::StmtReturn(statement) => statement.expr.as_ref().map(|expr| clone(arena, expr)),
        _ => None,
    }
}

/// The part of a kept statement after the switch that an arm prints too.
fn shared_value<'t, 'a>(next: &'t mut Node<'a>) -> Option<&'t mut Node<'a>> {
    if matches!(next, Node::StmtThrow(_)) {
        return Some(next);
    }
    let Node::StmtReturn(statement) = next else {
        return None;
    };
    match &mut statement.expr {
        Some(Node::ExprAssign(assign)) => assign.expr.as_mut(),
        expr => expr.as_mut(),
    }
}

/// Splits an assignment into the assigned value and its target.
fn split_assign<'a>(expr: Option<Node<'a>>) -> (Option<Node<'a>>, Option<Node<'a>>) {
    match expr {
        Some(Node::ExprAssign(assign)) => (assign.expr.take(), assign.var.take()),
        other => (other, None),
    }
}

fn throw_expr<'a>(arena: &'a Arena, throw_tkn: Option<&'a Token<'a>>, expr: Option<Node<'a>>) -> Node<'a> {
    ExprThrow {
        throw_tkn,
        expr,
        ..Default::default()
    }
    .node(arena)
}

/// Moves a value spanning several lines from the case body's indentation to
/// the arm's, one space after the `=>`.
fn place_value<'a>(arena: &'a Arena, value: &mut Node<'a>, spec: &ArmSpec<'a>, arm_indent: &str) {
    if !spec.body_indent.is_empty() {
        reindent(arena, value, &spec.body_indent, arm_indent);
    }
    set_leading_trivia(arena, value, tokens::whitespace(arena, " "));
}

/// Renders one arm on its own line at arm_indent, behind the comments its case
/// body carried, each on a line of its own.
fn build_arm<'a>(
    arena: &'a Arena,
    spec: &ArmSpec<'a>,
    conds: Option<std::vec::Vec<Node<'a>>>,
    value: Option<Node<'a>>,
    arm_indent: &str,
) -> Node<'a> {
    let line_break = || whitespace_token(arena, &format!("\n{arm_indent}"));
    let mut leading = vec![line_break()];
    for comment in &spec.comments {
        let trimmed = text(comment.value).trim_end_matches(['\r', '\n']);
        let reformatted: &'a str = arena.alloc_str(&reformat_comment(trimmed, arm_indent));
        leading.push(Token {
            id: comment.id,
            value: Some(reformatted.as_bytes()),
            position: None,
            free_floating: None,
        });
        leading.push(line_break());
    }
    let leading: Trivia<'a> = Some(arena.alloc_slice_copy(&leading));

    let mut arm = MatchArm {
        double_arrow_tkn: Some(keyword(arena, TokenId::T_DOUBLE_ARROW, "=>", " ")),
        return_expr: value,
        ..Default::default()
    };
    match conds {
        None => {
            let default = keyword(arena, TokenId::T_DEFAULT, "default", "");
            arm.default_tkn = Some(tokens::with_trivia(arena, default, leading));
        }
        Some(conds) => {
            let mut exprs = Vec::new_in(arena);
            let mut separators = Vec::new_in(arena);
            for (index, mut cond) in conds.into_iter().enumerate() {
                if index == 0 {
                    set_leading_trivia(arena, &mut cond, leading);
                } else {
                    separators.push(tokens::char_token(arena, b','));
                    set_leading_trivia(arena, &mut cond, tokens::whitespace(arena, " "));
                }
                exprs.push(cond);
            }
            arm.exprs = Some(exprs);
            if !separators.is_empty() {
                arm.separator_tkns = Some(separators);
            }
        }
    }
    arm.node(arena)
}

/// Re-indents a block comment whose inner lines start with `*` to the arm's
/// indentation, as Rector's printer does.
fn reformat_comment(comment: &str, arm_indent: &str) -> String {
    let lines: std::vec::Vec<&str> = comment.split('\n').collect();
    if lines.len() == 1
        || !lines[1..]
            .iter()
            .all(|line| line.trim_start_matches([' ', '\t']).starts_with('*'))
    {
        return comment.to_string();
    }
    let mut reformatted = vec![lines[0].to_string()];
    for line in &lines[1..] {
        reformatted.push(format!("{arm_indent} {}", line.trim_start_matches([' ', '\t'])));
    }
    reformatted.join("\n")
}

fn whitespace_token<'a>(arena: &'a Arena, value: &str) -> Token<'a> {
    let value: &'a str = arena.alloc_str(value);
    Token {
        id: TokenId::T_WHITESPACE,
        value: Some(value.as_bytes()),
        position: None,
        free_floating: None,
    }
}

/// A token carrying the whitespace that precedes it.
fn keyword<'a>(arena: &'a Arena, id: TokenId, value: &str, leading: &str) -> &'a Token<'a> {
    let token = tokens::token(arena, id, value);
    if leading.is_empty() {
        return token;
    }
    tokens::with_trivia(arena, token, tokens::whitespace(arena, leading))
}

/// Stands in for the PHPStan types Rector reads: the native type of a
/// literal, a typed parameter or a local, and the value of a class constant
/// this file declares. Switches are keyed by address.
struct TypeResolver<'t, 'a> {
    native: Values<'t, 'a>,
    kinds: Types<'t>,
    /// The class each switch sits in
    class_of: HashMap<usize, &'t StmtClass<'a>>,
    /// The function, method or closure each switch sits in
    function_of: HashMap<usize, &'t Node<'a>>,
}

/// What the native type of a case value says: its kind and, for a string,
/// the literal value when known.
struct NativeArm {
    kind: NativeKind,
    text: String,
    has_constant: bool,
}

impl<'t, 'a> TypeResolver<'t, 'a> {
    fn new(root: &'t Node<'a>, context: &'t FileContext<'a>) -> Self {
        let mut class_of = HashMap::new();
        let mut function_of = HashMap::new();
        inspect(root, &mut |node| {
            match node {
                Node::StmtClass(class) => {
                    let class: &'t StmtClass<'a> = class;
                    inspect(node, &mut |child| {
                        if let Node::StmtSwitch(switch) = child {
                            class_of.insert(address(switch), class);
                        }
                        true
                    });
                }
                Node::StmtFunction(_) | Node::StmtClassMethod(_) | Node::ExprClosure(_) => {
                    inspect(node, &mut |child| {
                        if let Node::StmtSwitch(switch) = child {
                            function_of.insert(address(switch), node);
                        }
                        true
                    });
                }
                _ => {}
            }
            true
        });
        TypeResolver {
            native: Values::new(root, context),
            kinds: context.file_object_types(root),
            class_of,
            function_of,
        }
    }

    /// The generalized type of a case value, as Rector's
    /// hasDifferentTypeCases compares them; "mixed" when unknown.
    fn case_type(&self, switch: &StmtSwitch<'_>, expr: &Node<'_>) -> &'static str {
        match self.constant_value(switch, expr) {
            Some(value) => self.value_type(value),
            None => self.value_type(expr),
        }
    }

    fn value_type(&self, expr: &Node<'_>) -> &'static str {
        if let Node::ExprConstFetch(fetch) = expr {
            let name = fetch
                .r#const
                .as_ref()
                .map(token_text)
                .unwrap_or_default()
                .to_lowercase();
            return match name.trim() {
                "true" | "false" => "bool",
                "null" => "null",
                _ => "mixed",
            };
        }
        match self.kinds.kind(expr) {
            NativeKind::Bool => "bool",
            NativeKind::Int => "int",
            NativeKind::Float => "float",
            NativeKind::String => "string",
            NativeKind::Array => "array",
            NativeKind::Object => "object",
            NativeKind::Unknown => "mixed",
        }
    }

    /// Whether the case values have several types, or int cases sit over a
    /// subject that may be a string.
    fn has_different_type_cases(&self, node: &StmtSwitch<'_>) -> bool {
        let types: HashSet<&str> = cases_of(node)
            .iter()
            .filter_map(|current| current.cond.map(|cond| self.case_type(node, cond)))
            .collect();
        if types.len() == 1
            && types.contains("int")
            && node.cond.as_ref().is_some_and(|cond| self.maybe_string(node, cond))
        {
            return true;
        }
        types.len() > 1
    }

    /// Whether a subject whose type is not known only may be a string: a
    /// parameter typed with a union holding one, or a local seeded from a call
    /// or a ternary.
    fn maybe_string(&self, switch: &StmtSwitch<'_>, expr: &Node<'_>) -> bool {
        if self.kinds.kind(expr) != NativeKind::Unknown {
            return false;
        }
        let Node::ExprVariable(variable) = expr else {
            return false;
        };
        let name = variable.name.as_ref().map(token_text).unwrap_or_default();
        if let Some(parameter) = self.parameter(switch, name.trim()) {
            let Some(parameter_type) = &parameter.r#type else {
                return false;
            };
            let type_text = token_text(parameter_type).to_lowercase();
            return type_text.contains("string") || type_text.contains("scalar");
        }
        matches!(
            self.native.get(expr),
            Some(Node::ExprTernary(_) | Node::ExprBinaryCoalesce(_) | Node::ExprFunctionCall(_))
        )
    }

    /// The parameter of the switch's function with the name.
    fn parameter(&self, switch: &StmtSwitch<'_>, name: &str) -> Option<&'t Parameter<'a>> {
        let params = match self.function_of.get(&address(switch))? {
            Node::StmtFunction(function) => function.params.as_deref(),
            Node::StmtClassMethod(method) => method.params.as_deref(),
            Node::ExprClosure(closure) => closure.params.as_deref(),
            _ => None,
        };
        params.unwrap_or_default().iter().find_map(|node| match node {
            Node::Parameter(parameter) if parameter.var.as_ref().map(token_text).unwrap_or_default().trim() == name => {
                Some(&**parameter)
            }
            _ => None,
        })
    }

    /// Whether the subject is an object: `$this`, a `new`, or a parameter
    /// typed with a class.
    fn is_object(&self, expr: &Node<'_>) -> bool {
        if let Node::ExprVariable(variable) = expr
            && variable.name.as_ref().map(token_text).unwrap_or_default().trim() == "$this"
        {
            return true;
        }
        self.kinds.kind(expr) == NativeKind::Object
    }

    fn native_arm(&self, switch: &StmtSwitch<'_>, expr: &Node<'_>) -> NativeArm {
        match self.constant_value(switch, expr) {
            Some(value) => self.native_value(value),
            None => self.native_value(expr),
        }
    }

    fn native_value(&self, expr: &Node<'_>) -> NativeArm {
        if let Some(text) = string_value(expr) {
            return NativeArm {
                kind: NativeKind::String,
                text,
                has_constant: true,
            };
        }
        NativeArm {
            kind: self.kinds.kind(expr),
            text: String::new(),
            has_constant: false,
        }
    }

    /// Ports Rector's check that match's strict comparison picks the arm
    /// switch's loose one does.
    fn is_loose_comparison_changed(&self, switch: &StmtSwitch<'_>, subject: &Node<'_>, arms: &[ArmSpec<'_>]) -> bool {
        let subject_kind = self.kinds.kind(subject);
        let mut string_arms = std::vec::Vec::new();
        let mut has_non_string_arm = false;
        let mut has_int_arm = false;
        for arm in arms {
            for cond in arm_conds(switch, arm) {
                let native = self.native_arm(switch, cond);
                if native.kind == NativeKind::String {
                    string_arms.push(native);
                    continue;
                }
                has_non_string_arm = true;
                if native.kind == NativeKind::Int {
                    has_int_arm = true;
                }
            }
        }

        // a (int) cast would turn loose "777abc" == 777 (false) into 777 === 777
        if subject_kind == NativeKind::String {
            return has_int_arm;
        }
        // an unknown subject: true == 'a', 1 == '1' or '1' == 1 would stop matching
        if (has_int_arm || !string_arms.is_empty()) && subject_kind != NativeKind::Int {
            return true;
        }
        if string_arms.is_empty() {
            return false;
        }
        // one (string) cast cannot fit both string and non-string arms
        if has_non_string_arm {
            return true;
        }
        string_arms
            .iter()
            .any(|native| !native.has_constant || (is_numeric(&native.text) && !is_canonical_int(&native.text)))
    }

    /// Whether an int subject is compared to string arms, which the match
    /// reads through a `(string)` cast.
    fn casts_to_string(&self, switch: &StmtSwitch<'_>, subject: &Node<'_>, arms: &[ArmSpec<'_>]) -> bool {
        if self.kinds.kind(subject) != NativeKind::Int {
            return false;
        }
        for arm in arms {
            let conds = arm_conds(switch, arm);
            if let Some(first) = conds.first() {
                return self.native_arm(switch, first).kind == NativeKind::String;
            }
        }
        false
    }

    /// The value of a `self::NAME`, `static::NAME` or `ClassName::NAME` the
    /// switch's own class declares.
    fn constant_value(&self, switch: &StmtSwitch<'_>, expr: &Node<'_>) -> Option<&'t Node<'a>> {
        let Node::ExprClassConstFetch(fetch) = expr else {
            return None;
        };
        let class = self.class_of.get(&address(switch))?;
        let class_name = fetch.class.as_ref().map(token_text).unwrap_or_default();
        let class_name = class_name.trim().to_lowercase();
        let own_name = identifier_name(class.name.as_ref()).unwrap_or_default().to_lowercase();
        if class_name != "self" && class_name != "static" && (own_name.is_empty() || class_name != own_name) {
            return None;
        }
        let constant_name = identifier_name(fetch.r#const.as_ref())?;
        for statement in class.stmts.iter().flatten() {
            let Node::StmtClassConstList(list) = statement else {
                continue;
            };
            for item in list.consts.iter().flatten() {
                if let Node::StmtConstant(constant) = item
                    && identifier_name(constant.name.as_ref()) == Some(constant_name)
                {
                    return constant.expr.as_ref();
                }
            }
        }
        None
    }
}

/// Whether Rector counts the expression as a bool: a negation, isset, empty,
/// instanceof, a bool cast, a comparison or a logical operator, or a call to
/// a native function returning bool.
fn is_bool_expression(node: &Node<'_>) -> bool {
    match node {
        Node::ExprInstanceOf(_)
        | Node::ExprBooleanNot(_)
        | Node::ExprIsset(_)
        | Node::ExprEmpty(_)
        | Node::ExprCastBool(_)
        | Node::ExprBinaryBooleanAnd(_)
        | Node::ExprBinaryBooleanOr(_)
        | Node::ExprBinaryLogicalAnd(_)
        | Node::ExprBinaryLogicalOr(_)
        | Node::ExprBinaryLogicalXor(_)
        | Node::ExprBinaryEqual(_)
        | Node::ExprBinaryNotEqual(_)
        | Node::ExprBinaryIdentical(_)
        | Node::ExprBinaryNotIdentical(_)
        | Node::ExprBinarySmaller(_)
        | Node::ExprBinarySmallerOrEqual(_)
        | Node::ExprBinaryGreater(_)
        | Node::ExprBinaryGreaterOrEqual(_) => true,
        Node::ExprFunctionCall(call) => match &call.function {
            Some(function @ (Node::Name(_) | Node::NameFullyQualified(_))) => {
                let name = token_text(function);
                BOOL_FUNCTIONS.contains(&name.strip_prefix('\\').unwrap_or(&name).to_lowercase().as_str())
            }
            _ => false,
        },
        Node::ExprBrackets(brackets) => brackets.expr.as_ref().is_some_and(is_bool_expression),
        _ => false,
    }
}

/// Builtins that always return a bool.
const BOOL_FUNCTIONS: [&str; 18] = [
    "is_array",
    "is_bool",
    "is_callable",
    "is_countable",
    "is_float",
    "is_int",
    "is_integer",
    "is_iterable",
    "is_null",
    "is_numeric",
    "is_object",
    "is_resource",
    "is_scalar",
    "is_string",
    "method_exists",
    "property_exists",
    "in_array",
    "array_key_exists",
];

/// Whether the node is the `true` or `false` constant.
fn is_bool_literal(node: &Node<'_>) -> bool {
    matches!(node, Node::ExprConstFetch(constant) if is_boolean_constant(constant))
}

/// The value of a string literal, none for a double quoted one with escapes,
/// whose value the raw text does not spell out.
fn string_value(node: &Node<'_>) -> Option<String> {
    let Node::ScalarString(literal) = node else {
        return None;
    };
    let raw = literal.value.unwrap_or_default();
    if raw.len() < 2 {
        return None;
    }
    let inner = &raw[1..raw.len() - 1];
    if raw[0] == b'"' && inner.iter().any(|byte| matches!(byte, b'\\' | b'$')) {
        return None;
    }
    Some(String::from_utf8_lossy(inner).into_owned())
}

/// Mirrors PHP's is_numeric(): an int or float literal, leading and trailing
/// whitespace allowed.
fn is_numeric(text: &str) -> bool {
    let trimmed = text.trim_matches([' ', '\t', '\n', '\r', '\u{b}', '\u{c}']);
    let unsigned = trimmed.trim_start_matches(['+', '-']);
    if trimmed.is_empty()
        || trimmed.contains(['x', 'X', '_'])
        || ["inf", "infinity", "nan"]
            .iter()
            .any(|special| unsigned.eq_ignore_ascii_case(special))
    {
        return false;
    }
    trimmed.parse::<f64>().is_ok_and(f64::is_finite)
}

/// Whether the string is exactly how PHP prints some int.
fn is_canonical_int(text: &str) -> bool {
    text.parse::<i64>().is_ok_and(|number| number.to_string() == text)
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::SwitchToMatch;
    use rustor_base::testing::assert_rule;

    #[test]
    fn applies() {
        let cases = [
            // rewrites a switch of string cases
            (
                r#"<?php
class Report
{
    public function weight(string $status): int
    {
        switch ($status) {
            case 'draft':
                return 0;
            case 'live':
                return 1;
            default:
                return -1;
        }
    }
}"#,
                r#"<?php
class Report
{
    public function weight(string $status): int
    {
        return match ($status) {
            'draft' => 0,
            'live' => 1,
            default => -1,
        };
    }
}"#,
            ),
            // collapses cases that fall into one another
            (
                r#"<?php
class Report
{
    public function weight(string $status): int
    {
        switch ($status) {
            case 'draft':
                return 0;
            case 'live':
            case 'archived':
                return 1;
            default:
                return -1;
        }
    }
}"#,
                r#"<?php
class Report
{
    public function weight(string $status): int
    {
        return match ($status) {
            'draft' => 0,
            'live', 'archived' => 1,
            default => -1,
        };
    }
}"#,
            ),
            // rewrites a switch of integer cases
            (
                r#"<?php
class Report
{
    public function label(int $code): string
    {
        switch ($code) {
            case 1:
                return 'one';
            case 2:
                return 'two';
            default:
                return 'other';
        }
    }
}"#,
                r#"<?php
class Report
{
    public function label(int $code): string
    {
        return match ($code) {
            1 => 'one',
            2 => 'two',
            default => 'other',
        };
    }
}"#,
            ),
            // rewrites negative integer cases
            (
                r#"<?php
class Report
{
    public function label(int $code): string
    {
        switch ($code) {
            case -1:
                return 'below';
            case 0:
                return 'zero';
            default:
                return 'above';
        }
    }
}"#,
                r#"<?php
class Report
{
    public function label(int $code): string
    {
        return match ($code) {
            -1 => 'below',
            0 => 'zero',
            default => 'above',
        };
    }
}"#,
            ),
            // keeps arm expressions of any shape
            (
                r#"<?php
class Report
{
    public function render(string $status): string
    {
        switch ($status) {
            case 'draft':
                return $this->renderDraft($status);
            case 'live':
                return sprintf('%s!', $status);
            default:
                return '';
        }
    }
}"#,
                r#"<?php
class Report
{
    public function render(string $status): string
    {
        return match ($status) {
            'draft' => $this->renderDraft($status),
            'live' => sprintf('%s!', $status),
            default => '',
        };
    }
}"#,
            ),
            // leaves a file-level switch over an untyped subject untouched
            (
                r#"<?php
switch ($status) {
    case 'draft':
        return 0;
    case 'live':
        return 1;
    default:
        return -1;
}"#,
                r#"<?php
switch ($status) {
    case 'draft':
        return 0;
    case 'live':
        return 1;
    default:
        return -1;
}"#,
            ),
            // leaves a switch without a default untouched
            (
                r#"<?php
class Report
{
    public function weight(string $status): ?int
    {
        switch ($status) {
            case 'draft':
                return 0;
            case 'live':
                return 1;
        }
    }
}"#,
                r#"<?php
class Report
{
    public function weight(string $status): ?int
    {
        switch ($status) {
            case 'draft':
                return 0;
            case 'live':
                return 1;
        }
    }
}"#,
            ),
            // leaves a switch with a non-returning arm untouched
            (
                r#"<?php
class Report
{
    public function weight(string $status): int
    {
        switch ($status) {
            case 'draft':
                $this->log($status);
                return 0;
            case 'live':
                return 1;
            default:
                return -1;
        }
    }
}"#,
                r#"<?php
class Report
{
    public function weight(string $status): int
    {
        switch ($status) {
            case 'draft':
                $this->log($status);
                return 0;
            case 'live':
                return 1;
            default:
                return -1;
        }
    }
}"#,
            ),
            // leaves a switch with a break untouched
            (
                r#"<?php
class Report
{
    public function weight(string $status): int
    {
        switch ($status) {
            case 'draft':
                break;
            case 'live':
                return 1;
            default:
                return -1;
        }
    }
}"#,
                r#"<?php
class Report
{
    public function weight(string $status): int
    {
        switch ($status) {
            case 'draft':
                break;
            case 'live':
                return 1;
            default:
                return -1;
        }
    }
}"#,
            ),
            // rewrites a switch on class constants, as Rector does
            (
                r#"<?php
class Report
{
    public function weight(string $status): int
    {
        switch ($status) {
            case self::DRAFT:
                return 0;
            case self::LIVE:
                return 1;
            default:
                return -1;
        }
    }
}"#,
                r#"<?php
class Report
{
    public function weight(string $status): int
    {
        return match ($status) {
            self::DRAFT => 0,
            self::LIVE => 1,
            default => -1,
        };
    }
}"#,
            ),
            // leaves a switch mixing literal kinds untouched
            (
                r#"<?php
class Report
{
    public function weight($status): int
    {
        switch ($status) {
            case '1':
                return 0;
            case 2:
                return 1;
            default:
                return -1;
        }
    }
}"#,
                r#"<?php
class Report
{
    public function weight($status): int
    {
        switch ($status) {
            case '1':
                return 0;
            case 2:
                return 1;
            default:
                return -1;
        }
    }
}"#,
            ),
            // leaves a bare return arm untouched
            (
                r#"<?php
class Report
{
    public function weight(string $status): void
    {
        switch ($status) {
            case 'draft':
                return;
            case 'live':
                return;
            default:
                return;
        }
    }
}"#,
                r#"<?php
class Report
{
    public function weight(string $status): void
    {
        switch ($status) {
            case 'draft':
                return;
            case 'live':
                return;
            default:
                return;
        }
    }
}"#,
            ),
            // moves a default that is not last to the end
            (
                r#"<?php
class Report
{
    public function weight(string $status): int
    {
        switch ($status) {
            default:
                return -1;
            case 'draft':
                return 0;
            case 'live':
                return 1;
        }
    }
}"#,
                r#"<?php
class Report
{
    public function weight(string $status): int
    {
        return match ($status) {
            'draft' => 0,
            'live' => 1,
            default => -1,
        };
    }
}"#,
            ),
            // drops a case falling into the default
            (
                r#"<?php
class Report
{
    public function weight(string $status): int
    {
        switch ($status) {
            case 'draft':
                return 0;
            case 'live':
            default:
                return -1;
        }
    }
}"#,
                r#"<?php
class Report
{
    public function weight(string $status): int
    {
        return match ($status) {
            'draft' => 0,
            default => -1,
        };
    }
}"#,
            ),
            // moves an assigning default in the middle to the end
            (
                r#"<?php
function label(string $status): string
{
    switch ($status) {
        case 'draft':
            $label = 'new';
            break;
        case 'unknown':
        default:
            $label = 'none';
            break;
        case 'live':
            $label = 'old';
            break;
    }
    return $label;
}"#,
                r#"<?php
function label(string $status): string
{
    $label = match ($status) {
        'draft' => 'new',
        'live' => 'old',
        default => 'none',
    };
    return $label;
}"#,
            ),
            // rewrites a case falling into the default whose value a later case repeats, as Rector does
            (
                r#"<?php
function weight(string $status): int
{
    switch ($status) {
        case 'live':
        default:
            return -1;
        case "live":
            return 1;
    }
}"#,
                r#"<?php
function weight(string $status): int
{
    return match ($status) {
        "live" => 1,
        default => -1,
    };
}"#,
            ),
            // leaves a default falling into the next case untouched
            (
                r#"<?php
function label(string $status): string
{
    switch ($status) {
        default:
            $label = 'none';
        case 'draft':
            $label = 'new';
            break;
        case 'live':
            $label = 'old';
            break;
    }
    return $label;
}"#,
                r#"<?php
function label(string $status): string
{
    switch ($status) {
        default:
            $label = 'none';
        case 'draft':
            $label = 'new';
            break;
        case 'live':
            $label = 'old';
            break;
    }
    return $label;
}"#,
            ),
            // leaves an empty default falling into the next case untouched
            (
                r#"<?php
function weight(string $status): int
{
    switch ($status) {
        default:
        case 'draft':
            return 0;
        case 'live':
            return 1;
    }
}"#,
                r#"<?php
function weight(string $status): int
{
    switch ($status) {
        default:
        case 'draft':
            return 0;
        case 'live':
            return 1;
    }
}"#,
            ),
            // rewrites a switch of only a default, as Rector does
            (
                r#"<?php
class Report
{
    public function weight(string $status): int
    {
        switch ($status) {
            default:
                return -1;
        }
    }
}"#,
                r#"<?php
class Report
{
    public function weight(string $status): int
    {
        return match ($status) {
            default => -1,
        };
    }
}"#,
            ),
            // rewrites a trailing empty case, as Rector does
            (
                r#"<?php
class Report
{
    public function weight(string $status): int
    {
        switch ($status) {
            case 'draft':
                return 0;
            default:
                return -1;
            case 'live':
        }
    }
}"#,
                r#"<?php
class Report
{
    public function weight(string $status): int
    {
        return match ($status) {
            'draft' => 0,
            default => -1,
        };
    }
}"#,
            ),
            // casts an int subject to string for numeric string cases
            (
                r#"<?php
class Report
{
    public function label(int $code): string
    {
        switch ($code) {
            case '777':
                return 'one';
            case '88':
                return 'two';
            default:
                return 'other';
        }
    }
}"#,
                r#"<?php
class Report
{
    public function label(int $code): string
    {
        return match ((string) $code) {
            '777' => 'one',
            '88' => 'two',
            default => 'other',
        };
    }
}"#,
            ),
            // leaves int cases on a string subject untouched
            (
                r#"<?php
class Report
{
    public function label(string $code): string
    {
        switch ($code) {
            case 777:
                return 'one';
            case 88:
                return 'two';
            default:
                return 'other';
        }
    }
}"#,
                r#"<?php
class Report
{
    public function label(string $code): string
    {
        switch ($code) {
            case 777:
                return 'one';
            case 88:
                return 'two';
            default:
                return 'other';
        }
    }
}"#,
            ),
            // leaves int cases over an untyped subject untouched, '1' loosely equalling 1
            (
                r#"<?php
class Report
{
    public function label($code): string
    {
        switch ($code) {
            case 1:
                return 'one';
            case 2:
                return 'two';
            default:
                return 'other';
        }
    }
}"#,
                r#"<?php
class Report
{
    public function label($code): string
    {
        switch ($code) {
            case 1:
                return 'one';
            case 2:
                return 'two';
            default:
                return 'other';
        }
    }
}"#,
            ),
            // rewrites numeric string cases on a string subject, as Rector does
            (
                r#"<?php
class Report
{
    public function label(string $code): string
    {
        switch ($code) {
            case '1':
                return 'one';
            case '2':
                return 'two';
            default:
                return 'other';
        }
    }
}"#,
                r#"<?php
class Report
{
    public function label(string $code): string
    {
        return match ($code) {
            '1' => 'one',
            '2' => 'two',
            default => 'other',
        };
    }
}"#,
            ),
            // leaves int cases over a parameter reassigned to an unknown value untouched
            (
                r#"<?php
class Report
{
    public function label(int $code): string
    {
        $code = $this->normalize($code);
        switch ($code) {
            case 1:
                return 'one';
            case 2:
                return 'two';
            default:
                return 'other';
        }
    }
}"#,
                r#"<?php
class Report
{
    public function label(int $code): string
    {
        $code = $this->normalize($code);
        switch ($code) {
            case 1:
                return 'one';
            case 2:
                return 'two';
            default:
                return 'other';
        }
    }
}"#,
            ),
            // leaves int cases over a nullable int parameter untouched, null loosely equalling 0
            (
                r#"<?php
class Report
{
    public function label(?int $code): string
    {
        switch ($code) {
            case 0:
                return 'zero';
            case 1:
                return 'one';
            default:
                return 'other';
        }
    }
}"#,
                r#"<?php
class Report
{
    public function label(?int $code): string
    {
        switch ($code) {
            case 0:
                return 'zero';
            case 1:
                return 'one';
            default:
                return 'other';
        }
    }
}"#,
            ),
            // rewrites a switch nested in another statement
            (
                r#"<?php
class Report
{
    public function weight(string $status): int
    {
        if (PHP_VERSION_ID > 80000) {
            switch ($status) {
                case 'draft':
                    return 0;
                case 'live':
                    return 1;
                default:
                    return -1;
            }
        }

        return -1;
    }
}"#,
                r#"<?php
class Report
{
    public function weight(string $status): int
    {
        if (PHP_VERSION_ID > 80000) {
            return match ($status) {
                'draft' => 0,
                'live' => 1,
                default => -1,
            };
        }

        return -1;
    }
}"#,
            ),
            // moves comments in front of case bodies onto their arms
            (
                r#"<?php
class Report
{
    public function weight(string $status): int
    {
        switch ($status) {
            case 'draft':
                // not published yet
                return 0;
            case 'live':
                return 1;
            default:
                /* anything else */
                return -1;
        }
    }

    public function label(string $status): void
    {
        switch ($status) {
            case 'draft':
                // not published yet
                $label = 'new';
                break;
            default:
                # anything else
                $label = 'none';
        }
    }
}"#,
                r#"<?php
class Report
{
    public function weight(string $status): int
    {
        return match ($status) {
            // not published yet
            'draft' => 0,
            'live' => 1,
            /* anything else */
            default => -1,
        };
    }

    public function label(string $status): void
    {
        $label = match ($status) {
            // not published yet
            'draft' => 'new',
            # anything else
            default => 'none',
        };
    }
}"#,
            ),
            // moves comments above a case and behind its body onto its arm
            (
                r#"<?php
function weight(string $status): int
{
    switch ($status) {
        // drafts first
        case 'draft':
            return 0;
        default:
            return -1;
    }
    switch ($status) {
        case 'draft':
            return 0; // not published yet
        default:
            return -1;
    }
    switch ($status) {
        case 'draft':
            /*
             * not published yet
             */
            return 0;
        default:
            return -1;
    }
}"#,
                r#"<?php
function weight(string $status): int
{
    return match ($status) {
        // drafts first
        'draft' => 0,
        default => -1,
    };
    return match ($status) {
        // not published yet
        'draft' => 0,
        default => -1,
    };
    return match ($status) {
        /*
         * not published yet
         */
        'draft' => 0,
        default => -1,
    };
}"#,
            ),
            // skips a case with an inline @var, which the match would move away from its variable
            (
                r#"<?php
class Entry
{
    public function setEagerLoadedElements(string $handle, array $elements, object $plan): void
    {
        switch ($handle) {
            case 'author':
            case 'authors':
                /** @var User[] $elements */
                $this->setAuthors($elements);
                break;
            default:
                $this->traitSetEagerLoadedElements($handle, $elements, $plan);
        }
    }
}"#,
                r#"<?php
class Entry
{
    public function setEagerLoadedElements(string $handle, array $elements, object $plan): void
    {
        switch ($handle) {
            case 'author':
            case 'authors':
                /** @var User[] $elements */
                $this->setAuthors($elements);
                break;
            default:
                $this->traitSetEagerLoadedElements($handle, $elements, $plan);
        }
    }
}"#,
            ),
            // keeps a comment in front of the switch
            (
                r#"<?php
class Report
{
    public function weight(string $status): int
    {
        // status to weight
        switch ($status) {
            case 'draft':
                return 0;
            default:
                return -1;
        }
    }
}"#,
                r#"<?php
class Report
{
    public function weight(string $status): int
    {
        // status to weight
        return match ($status) {
            'draft' => 0,
            default => -1,
        };
    }
}"#,
            ),
            // turns the return after a switch without a default into the default arm
            (
                r#"<?php
class Report
{
    public function weight(string $status): int
    {
        switch ($status) {
            case 'draft':
            case 'new':
                return 0;
            case 'live':
                return 1;
        }
        // anything else
        return $this->fallback($status);
    }
}"#,
                r#"<?php
class Report
{
    public function weight(string $status): int
    {
        return match ($status) {
            'draft', 'new' => 0,
            'live' => 1,
            // anything else
            default => $this->fallback($status),
        };
    }
}"#,
            ),
            // rewrites a switch without a default untouched unless every case returns into a directly following return, as Rector does
            (
                r#"<?php
function weight(string $status): int
{
    switch ($status) {
        case 'draft':
            return 0;
        case 'live':
            return 1;
    }
    log($status);
    return -1;
}

function label(string $status): string
{
    $label = 'none';
    switch ($status) {
        case 'draft':
            $label = 'new';
            break;
        case 'live':
            $label = 'old';
            break;
    }
    return $label;
}

function rank(string $status): int
{
    switch ($status) {
        case 'draft':
            return 0;
        case 'live':
            return 1;
        case 'archived':
    }
    return -1;
}

function order(string $status): int
{
    switch ($status) {
        case 'draft':
            return 0;
        case 'live':
            return 1;
    }
    /*
     * anything else
     */
    return -1;
}"#,
                r#"<?php
function weight(string $status): int
{
    switch ($status) {
        case 'draft':
            return 0;
        case 'live':
            return 1;
    }
    log($status);
    return -1;
}

function label(string $status): string
{
    $label = 'none';
    $label = match ($status) {
        'draft' => 'new',
        'live' => 'old',
        default => $label,
    };
    return $label;
}

function rank(string $status): int
{
    return match ($status) {
        'draft' => 0,
        'live' => 1,
        default => -1,
    };
}

function order(string $status): int
{
    return match ($status) {
        'draft' => 0,
        'live' => 1,
        /*
         * anything else
         */
        default => -1,
    };
}"#,
            ),
            // rewrites a switch assigning one variable
            (
                r#"<?php
class Report
{
    public function label(int $code): string
    {
        switch ($code) {
            case 1:
                $label = 'bad';
                break;
            case 2:
            case 3:
                $label = 'missing';
                break;
            default:
                $label = 'failed';
        }

        return $label;
    }
}"#,
                r#"<?php
class Report
{
    public function label(int $code): string
    {
        $label = match ($code) {
            1 => 'bad',
            2, 3 => 'missing',
            default => 'failed',
        };

        return $label;
    }
}"#,
            ),
            // rewrites a switch assigning one $this property
            (
                r#"<?php
class Report
{
    public function load(string $status): void
    {
        switch ($status) {
            case 'draft':
                $this->weight = 0;
                break;
            default:
                $this->weight = 1;
                break;
        }
    }
}"#,
                r#"<?php
class Report
{
    public function load(string $status): void
    {
        $this->weight = match ($status) {
            'draft' => 0,
            default => 1,
        };
    }
}"#,
            ),
            // leaves an assigning case without a break untouched
            (
                r#"<?php
function label(string $status): string
{
    switch ($status) {
        case 'draft':
            $label = 'new';
        case 'live':
            $label = 'old';
            break;
        default:
            $label = 'none';
    }
    return $label;
}"#,
                r#"<?php
function label(string $status): string
{
    switch ($status) {
        case 'draft':
            $label = 'new';
        case 'live':
            $label = 'old';
            break;
        default:
            $label = 'none';
    }
    return $label;
}"#,
            ),
            // leaves cases assigning different variables untouched
            (
                r#"<?php
function label(string $status): void
{
    switch ($status) {
        case 'draft':
            $label = 'new';
            break;
        default:
            $title = 'none';
    }
}"#,
                r#"<?php
function label(string $status): void
{
    switch ($status) {
        case 'draft':
            $label = 'new';
            break;
        default:
            $title = 'none';
    }
}"#,
            ),
            // leaves a switch mixing returns and assignments untouched
            (
                r#"<?php
function label(string $status)
{
    switch ($status) {
        case 'draft':
            return 'new';
        default:
            $label = 'none';
    }
}"#,
                r#"<?php
function label(string $status)
{
    switch ($status) {
        case 'draft':
            return 'new';
        default:
            $label = 'none';
    }
}"#,
            ),
            // rewrites assignments to an array item, a compound assignment and a break out of a loop, as Rector does
            (
                r#"<?php
function label(string $status, array $labels)
{
    switch ($status) {
        case 'draft':
            $labels['status'] = 'new';
            break;
        default:
            $labels['status'] = 'none';
    }
    switch ($status) {
        case 'draft':
            $label .= 'new';
            break;
        default:
            $label .= 'none';
    }
    foreach ($labels as $label) {
        switch ($status) {
            case 'draft':
                $label = 'new';
                break 2;
            default:
                $label = 'none';
        }
    }
}"#,
                r#"<?php
function label(string $status, array $labels)
{
    $labels['status'] = match ($status) {
        'draft' => 'new',
        default => 'none',
    };
    match ($status) {
        'draft' => $label .= 'new',
        default => $label .= 'none',
    };
    foreach ($labels as $label) {
        $label = match ($status) {
            'draft' => 'new',
            default => 'none',
        };
    }
}"#,
            ),
            // rewrites int cases assigned over an int subject
            (
                r#"<?php
function label(int $code)
{
    switch ($code) {
        case 1:
            $label = 'bad';
            break;
        default:
            $label = 'none';
    }
    return $label;
}"#,
                r#"<?php
function label(int $code)
{
    $label = match ($code) {
        1 => 'bad',
        default => 'none',
    };
    return $label;
}"#,
            ),
            // turns a throwing default into a throw expression arm
            (
                r#"<?php
function label(int $code): string
{
    switch ($code) {
        case 1:
            return 'one';
        default:
            throw new \InvalidArgumentException(
                'unknown code'
            );
    }
}"#,
                r#"<?php
function label(int $code): string
{
    return match ($code) {
        1 => 'one',
        default => throw new \InvalidArgumentException(
            'unknown code'
        ),
    };
}"#,
            ),
            // keeps a throwing default on an assigning switch
            (
                r#"<?php
function label(int $code): string
{
    switch ($code) {
        case 1:
            $label = 'one';
            break;
        default:
            throw new \InvalidArgumentException();
    }
    return $label;
}"#,
                r#"<?php
function label(int $code): string
{
    $label = match ($code) {
        1 => 'one',
        default => throw new \InvalidArgumentException(),
    };
    return $label;
}"#,
            ),
            // leaves a switch whose every arm throws untouched
            (
                r#"<?php
function label(int $code): string
{
    switch ($code) {
        case 1:
            throw new \LogicException();
        default:
            throw new \InvalidArgumentException();
    }
}"#,
                r#"<?php
function label(int $code): string
{
    switch ($code) {
        case 1:
            throw new \LogicException();
        default:
            throw new \InvalidArgumentException();
    }
}"#,
            ),
            // matches true on bool cases over a callable subject
            (
                r#"<?php
function reflect(callable $filter): void
{
    switch ($filter) {
        case $filter instanceof \Closure:
            $reflection = new \ReflectionFunction($filter);
            break;
        case is_object($filter) && method_exists($filter, '__invoke'):
            $reflection = new \ReflectionMethod($filter, '__invoke');
            break;
        default:
            throw new \InvalidArgumentException();
    }
}"#,
                r#"<?php
function reflect(callable $filter): void
{
    $reflection = match (true) {
        $filter instanceof \Closure => new \ReflectionFunction($filter),
        is_object($filter) && method_exists($filter, '__invoke') => new \ReflectionMethod($filter, '__invoke'),
        default => throw new \InvalidArgumentException(),
    };
}"#,
            ),
            // rewrites bool cases over an untyped subject, as Rector does
            (
                r#"<?php
function reflect($filter)
{
    switch ($filter) {
        case $filter instanceof \Closure:
            return 'closure';
        default:
            return 'other';
    }
}"#,
                r#"<?php
function reflect($filter)
{
    return match (true) {
        $filter instanceof \Closure => 'closure',
        default => 'other',
    };
}"#,
            ),
            // leaves bool cases over an object subject untouched, an empty SimpleXMLElement being falsy
            (
                r#"<?php
function reflect(object $filter)
{
    switch ($filter) {
        case $filter instanceof \Closure:
            return 'closure';
        default:
            return 'other';
    }
}"#,
                r#"<?php
function reflect(object $filter)
{
    switch ($filter) {
        case $filter instanceof \Closure:
            return 'closure';
        default:
            return 'other';
    }
}"#,
            ),
            // leaves a callable switch with a case of unknown type untouched
            (
                r#"<?php
function reflect(callable $filter)
{
    switch ($filter) {
        case $filter instanceof \Closure:
            return 'closure';
        case isInvokable($filter):
            return 'invokable';
        default:
            return 'other';
    }
}"#,
                r#"<?php
function reflect(callable $filter)
{
    switch ($filter) {
        case $filter instanceof \Closure:
            return 'closure';
        case isInvokable($filter):
            return 'invokable';
        default:
            return 'other';
    }
}"#,
            ),
            // rewrites a callable switch whose case writes a variable, as Rector does
            (
                r#"<?php
function reflect(callable $filter)
{
    switch ($filter) {
        case ($filter = 0) === 0:
            return 'reset';
        default:
            return 'other';
    }
}"#,
                r#"<?php
function reflect(callable $filter)
{
    return match (true) {
        ($filter = 0) === 0 => 'reset',
        default => 'other',
    };
}"#,
            ),
            // rewrites a callable switch with a bool case folded into the default, as Rector does
            (
                r#"<?php
function reflect(callable $filter)
{
    switch ($filter) {
        case $filter instanceof \Closure:
            return 'closure';
        case is_object($filter):
        default:
            return 'other';
    }
}"#,
                r#"<?php
function reflect(callable $filter)
{
    return match (true) {
        $filter instanceof \Closure => 'closure',
        default => 'other',
    };
}"#,
            ),
            // leaves non-numeric string cases over a bool subject untouched, true loosely equalling any such string
            (
                r#"<?php
function label(bool $status)
{
    switch ($status) {
        case 'draft':
            return 0;
        default:
            return -1;
    }
}"#,
                r#"<?php
function label(bool $status)
{
    switch ($status) {
        case 'draft':
            return 0;
        default:
            return -1;
    }
}"#,
            ),
            // leaves non-numeric string cases over an untyped subject untouched
            (
                r#"<?php
function label($status)
{
    switch ($status) {
        case 'draft':
            return 0;
        default:
            return -1;
    }
}"#,
                r#"<?php
function label($status)
{
    switch ($status) {
        case 'draft':
            return 0;
        default:
            return -1;
    }
}"#,
            ),
            // leaves non-numeric string cases over a Stringable subject untouched, its __toString taking part in loose comparison
            (
                r#"<?php
function label(\Stringable $status)
{
    switch ($status) {
        case 'draft':
            return 0;
        default:
            return -1;
    }
}"#,
                r#"<?php
function label(\Stringable $status)
{
    switch ($status) {
        case 'draft':
            return 0;
        default:
            return -1;
    }
}"#,
            ),
            // leaves non-numeric string cases over a float subject untouched, INF loosely equalling 'INF'
            (
                r#"<?php
function label(float $status)
{
    switch ($status) {
        case 'draft':
            return 0;
        default:
            return -1;
    }
}"#,
                r#"<?php
function label(float $status)
{
    switch ($status) {
        case 'draft':
            return 0;
        default:
            return -1;
    }
}"#,
            ),
            // rewrites non-numeric string cases over an int subject
            (
                r#"<?php
function label(int $status)
{
    switch ($status) {
        case 'draft':
            return 0;
        default:
            return -1;
    }
}"#,
                r#"<?php
function label(int $status)
{
    return match ((string) $status) {
        'draft' => 0,
        default => -1,
    };
}"#,
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&SwitchToMatch::new(), source, expected);
        }
    }

    #[test]
    fn keeps_the_comments_of_grouped_cases_and_of_a_moved_default() {
        assert_rule(
            &SwitchToMatch::new(),
            r#"<?php
function run(int $value)
{
    switch ($value) {
        case 100:
            return 1000;
        // same as default
        case 200:
        // everything else
        default:
            return 3000; // three thousand
        // the last one
        case 300:
            return 4000;
    }
}"#,
            r#"<?php
function run(int $value)
{
    return match ($value) {
        100 => 1000,
        // the last one
        300 => 4000,
        // same as default
        // everything else
        // three thousand
        default => 3000,
    };
}"#,
        );
    }

    #[test]
    fn keeps_the_comment_behind_a_break_and_above_the_next_throw() {
        assert_rule(
            &SwitchToMatch::new(),
            r#"<?php
function name(int $value)
{
    switch ($value) {
        case 100:
            $result = 1000;
            break; // one thousand
        default:
            $result = 3000;
    }

    return $result;
}
function run(int $value)
{
    switch ($value) {
        case 100:
            return 1000;
        case 200:
            return 2000;
    }

    // no other value is allowed
    throw new \InvalidArgumentException();
}"#,
            r#"<?php
function name(int $value)
{
    $result = match ($value) {
        // one thousand
        100 => 1000,
        default => 3000,
    };

    return $result;
}
function run(int $value)
{
    return match ($value) {
        100 => 1000,
        200 => 2000,
        // no other value is allowed
        default => throw new \InvalidArgumentException(),
    };
}"#,
        );
    }

    #[test]
    fn skips_older_php() {
        let source = r#"<?php
switch ($status) {
    case 'draft':
        return 0;
    case 'live':
        return 1;
    default:
        return -1;
}"#;
        assert_rule(&SwitchToMatch::with_version(Version::new(7, 4)), source, source);
    }

    #[test]
    fn reads_the_int_a_native_function_returns_into_the_subject() {
        assert_rule(
            &SwitchToMatch::new(),
            "<?php\nfunction label()\n{\n    $random = rand(1, 3);\n    switch ($random) {\n        case 1:\n            $out = 'one';\n            break;\n        default:\n            $out = 'other';\n    }\n}",
            "<?php\nfunction label()\n{\n    $random = rand(1, 3);\n    $out = match ($random) {\n        1 => 'one',\n        default => 'other',\n    };\n}",
        );
    }

    #[test]
    fn prints_a_match_taking_the_next_statement_as_rector_adds_it() {
        // below a statement: on the next line, with the switch's comment
        assert_rule(
            &SwitchToMatch::new(),
            "<?php\nfunction label(int $v)\n{\n    $a = 1;\n\n    // the switch\n    switch ($v) {\n        case 1:\n            return 'one';\n    }\n\n    throw new \\Exception('x');\n}",
            "<?php\nfunction label(int $v)\n{\n    $a = 1;\n    // the switch\n    return match ($v) {\n        1 => 'one',\n        default => throw new \\Exception('x'),\n    };\n}",
        );
        // opening the list: the statement after goes right below it
        assert_rule(
            &SwitchToMatch::new(),
            "<?php\nfunction label(int $v)\n{\n    switch ($v) {\n        case 1:\n            return 'one';\n    }\n\n    return 'two';\n\n    // tail\n    echo 1;\n}",
            "<?php\nfunction label(int $v)\n{\n    return match ($v) {\n        1 => 'one',\n        default => 'two',\n    };\n    // tail\n    echo 1;\n}",
        );
    }
}
