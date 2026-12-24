//! Marks a PHPUnit test that asserts nothing with `#[DoesNotPerformAssertions]`,
//! dropping its `addToAssertionCount()` calls - port of Rector's
//! AddDoesNotPerformAssertionToNonAssertingTestRector.
//!
//! A test is marked only when everything it runs is visible: calls on the test
//! case itself, into its own methods, those of parents declared in the file or
//! abstract ones another file declares, those of traits the file declares, or
//! the framework base the chain ends at, and native functions. A parent's hook
//! only counts when the test case does not override it, or calls it through
//! `parent::`. Requires PHP 8.1+, as PHPUnit 10 does.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Arena, Node, StmtClass, StmtClassMethod, StmtTrait};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;
use php_parser::visitor::leading::leading_token_mut;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{count_tags, doc_comment, method_leading_token};
use rustor_base::rule::internal::localcallee::{self, is_this};
use rustor_base::rule::internal::nativefunction;
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, remove_statements};
use rustor_base::rule::internal::phpunit::{append_attributes, attribute, has_short_named_attribute, parse_attributes};
use rustor_base::rule::internal::tokens;

/// The base classes whose own methods assert only through `assert*` and
/// `expect*` names, lowercased.
const FRAMEWORK_TEST_CASES: [&str; 5] = [
    "phpunit\\framework\\testcase",
    "phpunit_framework_testcase",
    "symfony\\bundle\\frameworkbundle\\test\\kerneltestcase",
    "symfony\\bundle\\frameworkbundle\\test\\webtestcase",
    "symfony\\component\\form\\test\\typetestcase",
];

/// Open the names of calls that assert, expect or mock, lowercased.
const ASSERTING_PREFIXES: [&str; 5] = ["assert", "expect", "setexpectedexception", "should", "fail"];

/// Hint at a mock whose expectations count as assertions.
const MOCKING_NAMES: [&str; 4] = ["mock", "prophe", "stub", "spy"];

/// How deep Rector follows the calls of a test into the methods they reach.
const MAX_NESTED_METHOD_CALL_LEVEL: usize = 5;
const HOOK_NAMES: [&str; 4] = ["setup", "teardown", "assertpreconditions", "assertpostconditions"];
const HOOK_ATTRIBUTES: [&str; 4] = ["Before", "After", "PreCondition", "PostCondition"];
const HOOK_TAGS: [&str; 4] = ["@before", "@after", "@preCondition", "@postCondition"];

/// Marks the tests asserting nothing.
pub struct AddDoesNotPerformAssertionToNonAssertingTest {
    pub php_version: Option<Version>,
    parents: Option<Arc<ParentCollector>>,
}

impl AddDoesNotPerformAssertionToNonAssertingTest {
    pub fn new(php_version: Option<Version>) -> Self {
        AddDoesNotPerformAssertionToNonAssertingTest {
            php_version,
            parents: None,
        }
    }

    /// Also follows parents other files declare, as the collector recorded them.
    pub fn with_parents(php_version: Option<Version>, parents: Arc<ParentCollector>) -> Self {
        AddDoesNotPerformAssertionToNonAssertingTest {
            php_version,
            parents: Some(parents),
        }
    }
}

impl Rule for AddDoesNotPerformAssertionToNonAssertingTest {
    fn name(&self) -> &'static str {
        "add-does-not-perform-assertion-to-non-asserting-test"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 1)))
        {
            return false;
        }
        let marked = marked_methods(root, self.parents.as_deref());
        if marked.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node
                && marked.contains(&method_address(method))
                && remove_add_to_assertion_count(arena, method)
            {
                changed = true;
                if let Some(groups) = parse_attributes(arena, &[attribute("DoesNotPerformAssertions", &[] as &[&str])])
                {
                    append_attributes(arena, node, groups);
                }
            }
            true
        });
        changed
    }
}

/// Records project-wide the abstract classes extending another, the test case
/// bases a test may inherit from another file.
#[derive(Default)]
pub struct ParentCollector {
    /// Lowercased class name to the class as the analyzer sees it
    classes: HashMap<String, ProjectClass>,
    /// Lowercased class name to its declaration count
    seen: HashMap<String, usize>,
    /// Lowercased trait name to its methods, none for a trait using traits itself
    traits: HashMap<String, Option<Vec<Arc<MethodInfo>>>>,
    /// Lowercased trait name to its declaration count
    seen_traits: HashMap<String, usize>,
    next_id: usize,
}

struct ProjectClass {
    /// Lowercased parent name
    parent: String,
    uses_trait: bool,
    methods: Vec<Arc<MethodInfo>>,
}

impl ParentCollector {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records the abstract classes and the traits declared under root, names resolved.
    pub fn collect(&mut self, root: &Node<'_>) {
        inspect(root, &mut |node| {
            if let Node::StmtTrait(r#trait) = node {
                self.collect_trait(node, r#trait);
                return true;
            }
            let Node::StmtClass(class) = node else {
                return true;
            };
            let Some(name) = resolved_name(node) else {
                return true;
            };
            let key = lowered_name(name);
            *self.seen.entry(key.clone()).or_insert(0) += 1;
            if class.extends.is_none() || !is_abstract(class) {
                return true;
            }
            let mut methods = Vec::new();
            for method in own_methods(class) {
                self.next_id += 1;
                methods.push(Arc::new(MethodInfo::read(method, MethodKey::Project(self.next_id))));
            }
            let project_class = ProjectClass {
                parent: parent_name(class),
                uses_trait: uses_trait(class),
                methods,
            };
            self.classes.insert(key, project_class);
            true
        });
    }

    fn collect_trait(&mut self, node: &Node<'_>, r#trait: &StmtTrait<'_>) {
        let Some(name) = resolved_name(node) else {
            return;
        };
        let key = lowered_name(name);
        *self.seen_traits.entry(key.clone()).or_insert(0) += 1;
        let mut methods = Some(Vec::new());
        for statement in r#trait.stmts.iter().flatten() {
            match statement {
                Node::StmtTraitUse(_) => methods = None,
                Node::StmtClassMethod(method) => {
                    self.next_id += 1;
                    let info = Arc::new(MethodInfo::read(method, MethodKey::Project(self.next_id)));
                    if let Some(methods) = &mut methods {
                        methods.push(info);
                    }
                }
                _ => {}
            }
        }
        self.traits.insert(key, methods);
    }

    /// Folds in a collector of files that come after the ones collected here, renumbering its methods after these.
    pub fn merge(&mut self, other: ParentCollector) {
        let offset = self.next_id;
        for (key, mut class) in other.classes {
            renumber(&mut class.methods, offset);
            self.classes.insert(key, class);
        }
        for (key, mut methods) in other.traits {
            if let Some(methods) = &mut methods {
                renumber(methods, offset);
            }
            self.traits.insert(key, methods);
        }
        for (key, count) in other.seen {
            *self.seen.entry(key).or_default() += count;
        }
        for (key, count) in other.seen_traits {
            *self.seen_traits.entry(key).or_default() += count;
        }
        self.next_id += other.next_id;
    }

    /// The recorded class of the name, when declared once.
    fn class(&self, name: &str) -> Option<&ProjectClass> {
        if self.seen.get(name) != Some(&1) {
            return None;
        }
        self.classes.get(name)
    }

    /// The methods of the recorded trait of the name, when declared once and using no traits itself.
    fn trait_methods(&self, name: &str) -> Option<&[Arc<MethodInfo>]> {
        if self.seen_traits.get(name) != Some(&1) {
            return None;
        }
        self.traits.get(name)?.as_deref()
    }
}

/// Moves the ids of collected methods past the offset.
fn renumber(methods: &mut [Arc<MethodInfo>], offset: usize) {
    for method in methods {
        if let Some(MethodInfo {
            key: MethodKey::Project(id),
            ..
        }) = Arc::get_mut(method)
        {
            *id += offset;
        }
    }
}

/// Identifies a method across the file and the collected classes.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum MethodKey {
    Local(usize),
    Project(usize),
}

/// What a method body runs that may assert, in the order its walk meets it.
enum Call {
    /// Anything outside the test case: asserts as far as reco knows
    Asserts,
    /// `$this->name()` or `static::name()`
    Virtual(Option<String>),
    /// `self::name()`, or `parent::name()` when parent is set
    Own(Option<String>, bool),
}

/// A method as the analyzer sees it.
struct MethodInfo {
    key: MethodKey,
    name: Option<String>,
    is_hook: bool,
    calls: Vec<Call>,
}

impl MethodInfo {
    fn read(method: &StmtClassMethod<'_>, key: MethodKey) -> Self {
        let mut calls = Vec::new();
        if let Some(body) = &method.stmt {
            inspect(body, &mut |node| match call_of(node) {
                Some(call) => {
                    let asserts = matches!(call, Call::Asserts);
                    calls.push(call);
                    !asserts
                }
                None => true,
            });
        }
        MethodInfo {
            key,
            name: identifier_name(method.name.as_ref()).map(str::to_string),
            is_hook: is_hook(method),
            calls,
        }
    }

    fn is_named(&self, name: &str) -> bool {
        self.name.as_deref().is_some_and(|own| own.eq_ignore_ascii_case(name))
    }
}

fn call_of(node: &Node<'_>) -> Option<Call> {
    let name = |node: Option<&Node<'_>>| identifier_name(node).map(str::to_string);
    Some(match node {
        Node::ExprMethodCall(call) => {
            if !is_this(call.var.as_ref()) {
                return Some(Call::Asserts);
            }
            Call::Virtual(name(call.method.as_ref()))
        }
        Node::ExprNullsafeMethodCall(_) => Call::Asserts,
        Node::ExprStaticCall(call) => {
            let class = call.class.as_ref();
            if is_keyword(class, "parent") {
                Call::Own(name(call.call.as_ref()), true)
            } else if is_keyword(class, "self") {
                Call::Own(name(call.call.as_ref()), false)
            } else if is_static_keyword(class) {
                Call::Virtual(name(call.call.as_ref()))
            } else {
                Call::Asserts
            }
        }
        Node::ExprFunctionCall(_) => {
            if nativefunction::return_type(node).is_some() {
                return None;
            }
            Call::Asserts
        }
        Node::StmtClass(_) | Node::ExprEval(_) | Node::ExprInclude(_) => Call::Asserts,
        _ => return None,
    })
}

fn is_keyword(class: Option<&Node<'_>>, keyword: &str) -> bool {
    let Some(Node::Name(name)) = class else {
        return false;
    };
    matches!(name.parts.as_deref(), Some([Node::NamePart(part)]) if text(part.value).eq_ignore_ascii_case(keyword))
}

fn is_static_keyword(class: Option<&Node<'_>>) -> bool {
    matches!(class, Some(Node::Identifier(identifier)) if text(identifier.value).eq_ignore_ascii_case("static"))
}

fn method_address(method: &StmtClassMethod<'_>) -> usize {
    std::ptr::from_ref(method) as usize
}

fn lowered_name(name: &str) -> String {
    name.strip_prefix('\\').unwrap_or(name).to_lowercase()
}

fn parent_name(class: &StmtClass<'_>) -> String {
    class
        .extends
        .as_ref()
        .and_then(resolved_name)
        .map(lowered_name)
        .unwrap_or_default()
}

fn own_methods<'t, 'a>(class: &'t StmtClass<'a>) -> impl Iterator<Item = &'t StmtClassMethod<'a>> {
    class.stmts.iter().flatten().filter_map(|statement| match statement {
        Node::StmtClassMethod(method) => Some(&**method),
        _ => None,
    })
}

/// The classes and traits the file declares, by lowercased fully qualified
/// name, and the parents other files declare.
struct Declarations<'t, 'a, 'c> {
    classes: HashMap<String, &'t StmtClass<'a>>,
    traits: HashMap<String, &'t StmtTrait<'a>>,
    project: Option<&'c ParentCollector>,
}

/// A class of the chain: declared in the file or collected from another.
#[derive(Clone, Copy)]
enum Level<'t, 'a, 'c> {
    Local(&'t StmtClass<'a>),
    Project(&'c ProjectClass),
}

impl Level<'_, '_, '_> {
    fn id(&self) -> usize {
        match self {
            Level::Local(class) => std::ptr::from_ref(*class) as usize,
            Level::Project(class) => std::ptr::from_ref(*class) as usize,
        }
    }
}

impl<'t, 'a, 'c> Declarations<'t, 'a, 'c> {
    /// A class the file declares, else one another file does.
    fn class(&self, name: &str) -> Option<Level<'t, 'a, 'c>> {
        if let Some(class) = self.classes.get(name) {
            return Some(Level::Local(class));
        }
        self.project?.class(name).map(Level::Project)
    }
}

/// The methods to mark, by [`method_address`].
fn marked_methods(root: &Node<'_>, project: Option<&ParentCollector>) -> HashSet<usize> {
    let mut declared = Declarations {
        classes: HashMap::new(),
        traits: HashMap::new(),
        project,
    };
    let mut classes = Vec::new();
    inspect(root, &mut |node| {
        match node {
            Node::StmtClass(class) => {
                classes.push(&**class);
                if let Some(name) = resolved_name(node) {
                    declared.classes.insert(lowered_name(name), class);
                }
            }
            Node::StmtTrait(r#trait) => {
                if let Some(name) = resolved_name(node) {
                    declared.traits.insert(lowered_name(name), r#trait);
                }
            }
            _ => {}
        }
        true
    });
    let mut marked = HashSet::new();
    for class in classes {
        mark_class(class, &declared, &mut marked);
    }
    marked
}

/// Picks the class's own tests that assert nothing.
fn mark_class<'t, 'a>(class: &'t StmtClass<'a>, declared: &Declarations<'t, 'a, '_>, marked: &mut HashSet<usize>) {
    if class.extends.is_none() || is_abstract(class) {
        return;
    }
    let Some(chain) = class_chain(class, declared) else {
        return;
    };
    let mut analyzer = Analyzer {
        chain,
        verdicts: HashMap::new(),
    };
    for hook in analyzer.effective_hooks() {
        if analyzer.may_assert(&hook) {
            return;
        }
    }
    for method in own_methods(class) {
        if !is_candidate(method) {
            continue;
        }
        let info = analyzer
            .lookup_key(MethodKey::Local(method_address(method)))
            .unwrap_or_else(|| Arc::new(MethodInfo::read(method, MethodKey::Local(method_address(method)))));
        if !analyzer.may_assert(&info) {
            marked.insert(method_address(method));
        }
    }
}

/// The class and its parents up to the one extending a framework test case,
/// each with the methods of the traits it uses that the file declares.
fn class_chain<'t, 'a>(
    class: &'t StmtClass<'a>,
    declared: &Declarations<'t, 'a, '_>,
) -> Option<Vec<Vec<Arc<MethodInfo>>>> {
    let mut chain = Vec::new();
    let mut seen = HashSet::new();
    let mut current = Some(Level::Local(class));
    while let Some(level) = current {
        if !seen.insert(level.id()) {
            break;
        }
        let parent = match level {
            Level::Local(class) => {
                chain.push(with_trait_methods(class, declared)?);
                parent_name(class)
            }
            Level::Project(class) => {
                // a trait another file declares cannot be followed
                if class.uses_trait {
                    return None;
                }
                chain.push(class.methods.clone());
                class.parent.clone()
            }
        };
        if FRAMEWORK_TEST_CASES.contains(&parent.as_str()) {
            return Some(chain);
        }
        current = declared.class(&parent);
    }
    None
}

/// The methods of the class as the analyzer sees them: its own followed by
/// those of the traits it uses that it does not declare itself. A trait not
/// declared in the file, one using traits itself, or a use with adaptations
/// fails.
fn with_trait_methods(class: &StmtClass<'_>, declared: &Declarations<'_, '_, '_>) -> Option<Vec<Arc<MethodInfo>>> {
    let mut methods: Vec<Arc<MethodInfo>> = own_methods(class)
        .map(|method| Arc::new(MethodInfo::read(method, MethodKey::Local(method_address(method)))))
        .collect();
    for statement in class.stmts.iter().flatten() {
        let Node::StmtTraitUse(trait_use) = statement else {
            continue;
        };
        if trait_use
            .adaptations
            .as_deref()
            .is_some_and(|adaptations| !adaptations.is_empty())
        {
            return None;
        }
        for trait_name in trait_use.traits.iter().flatten() {
            let key = lowered_name(resolved_name(trait_name).unwrap_or_default());
            let Some(r#trait) = declared.traits.get(&key) else {
                // a trait another file declares
                let trait_methods = declared.project?.trait_methods(&key)?;
                methods.extend(
                    trait_methods
                        .iter()
                        .filter(|method| {
                            method
                                .name
                                .as_deref()
                                .is_none_or(|name| localcallee::method(class, name).is_none())
                        })
                        .cloned(),
                );
                continue;
            };
            for trait_statement in r#trait.stmts.iter().flatten() {
                let method = match trait_statement {
                    Node::StmtTraitUse(_) => return None,
                    Node::StmtClassMethod(method) => method,
                    _ => continue,
                };
                if let Some(name) = identifier_name(method.name.as_ref())
                    && localcallee::method(class, name).is_some()
                {
                    continue;
                }
                methods.push(Arc::new(MethodInfo::read(
                    method,
                    MethodKey::Local(method_address(method)),
                )));
            }
        }
    }
    Some(methods)
}

fn is_abstract(class: &StmtClass<'_>) -> bool {
    class
        .modifiers
        .iter()
        .flatten()
        .any(|modifier| identifier_name(Some(modifier)).is_some_and(|name| name.eq_ignore_ascii_case("abstract")))
}

fn uses_trait(class: &StmtClass<'_>) -> bool {
    class
        .stmts
        .iter()
        .flatten()
        .any(|statement| matches!(statement, Node::StmtTraitUse(_)))
}

fn is_hook(method: &StmtClassMethod<'_>) -> bool {
    let name = identifier_name(method.name.as_ref()).unwrap_or_default().to_lowercase();
    if HOOK_NAMES.contains(&name.as_str()) {
        return true;
    }
    if HOOK_ATTRIBUTES
        .iter()
        .any(|attribute| has_short_named_attribute(method, attribute))
    {
        return true;
    }
    doc_comment(method_leading_token(method))
        .is_some_and(|(_, comment)| HOOK_TAGS.iter().any(|tag| count_tags(comment, tag) > 0))
}

/// Whether the method is a concrete test not yet marked as asserting nothing
/// or expecting an exception.
fn is_candidate(method: &StmtClassMethod<'_>) -> bool {
    if ["private", "protected", "abstract"]
        .iter()
        .any(|modifier| has_modifier(method, modifier))
    {
        return false;
    }
    if !matches!(method.stmt, Some(Node::StmtStmtList(_))) {
        return false;
    }
    if has_short_named_attribute(method, "DoesNotPerformAssertions") {
        return false;
    }
    let comment = doc_comment(method_leading_token(method)).map(|(_, comment)| comment);
    if comment.is_some_and(|comment| {
        count_tags(comment, "@doesNotPerformAssertions") > 0 || count_tags(comment, "@expectedException") > 0
    }) {
        return false;
    }
    identifier_name(method.name.as_ref()).is_some_and(|name| name.starts_with("test"))
        || has_short_named_attribute(method, "Test")
        || comment.is_some_and(|comment| count_tags(comment, "@test") > 0)
}

/// Judges whether a method of the class may assert, following its own method
/// calls through the chain of the class and its parents.
struct Analyzer {
    chain: Vec<Vec<Arc<MethodInfo>>>,
    /// By method and nesting level, as a method reached deeper has less of the budget left
    verdicts: HashMap<(MethodKey, usize), bool>,
}

impl Analyzer {
    /// The method a call reaches starting at a level of the chain.
    fn lookup(&self, name: &str, from: usize) -> Option<Arc<MethodInfo>> {
        self.chain
            .iter()
            .skip(from)
            .find_map(|class| declared_method(class, name))
    }

    fn lookup_key(&self, key: MethodKey) -> Option<Arc<MethodInfo>> {
        self.chain.iter().flatten().find(|method| method.key == key).cloned()
    }

    /// The most derived declaration of every method name a class of the chain
    /// declares as a hook.
    fn effective_hooks(&self) -> Vec<Arc<MethodInfo>> {
        let mut hooks = Vec::new();
        let mut seen = HashSet::new();
        for method in self.chain.iter().flatten() {
            if !method.is_hook {
                continue;
            }
            let name = method.name.clone().unwrap_or_default();
            if !seen.insert(name.to_lowercase()) {
                continue;
            }
            if let Some(effective) = self.lookup(&name, 0) {
                hooks.push(effective);
            }
        }
        hooks
    }

    fn level_of(&self, method: &MethodInfo) -> usize {
        self.chain
            .iter()
            .position(|class| class.iter().any(|candidate| candidate.key == method.key))
            .unwrap_or(0)
    }

    /// Whether a test or hook may assert, as Rector's AssertCallAnalyzer judges it from the first nesting level.
    fn may_assert(&mut self, method: &MethodInfo) -> bool {
        self.may_assert_at(method, 1)
    }

    /// Whether the method, reached at the nesting level, may assert; past the last level it is taken to not.
    fn may_assert_at(&mut self, method: &MethodInfo, nesting: usize) -> bool {
        if nesting > MAX_NESTED_METHOD_CALL_LEVEL {
            return false;
        }
        if let Some(verdict) = self.verdicts.get(&(method.key, nesting)) {
            return *verdict;
        }
        let level = self.level_of(method);
        let verdict = method.calls.iter().any(|call| match call {
            Call::Asserts => true,
            Call::Virtual(name) => self.may_assert_virtual_call(name.as_deref(), method, nesting),
            Call::Own(name, parent) => {
                self.may_assert_own_call(name.as_deref(), level + usize::from(*parent), method, nesting)
            }
        });
        self.verdicts.insert((method.key, nesting), verdict);
        verdict
    }

    /// Judges a call on the test case itself by its name, and by the body of
    /// the method the chain declares from the given level on; past the chain it
    /// reaches the framework base, which asserts only by name.
    fn may_assert_own_call(&mut self, name: Option<&str>, from: usize, caller: &MethodInfo, nesting: usize) -> bool {
        let Some(name) = name.filter(|name| !is_asserting_name(name)) else {
            return true;
        };
        match self.lookup(name, from) {
            // a method calling itself reaches nothing new
            Some(method) if method.key == caller.key => false,
            Some(method) => self.may_assert_at(&method, nesting + 1),
            None => false,
        }
    }

    /// Judges a `$this->` or `static::` call, which may reach the declaration
    /// of any class in the chain.
    fn may_assert_virtual_call(&mut self, name: Option<&str>, caller: &MethodInfo, nesting: usize) -> bool {
        let Some(name) = name.filter(|name| !is_asserting_name(name)) else {
            return true;
        };
        let declarations: Vec<Arc<MethodInfo>> = self
            .chain
            .iter()
            .filter_map(|class| declared_method(class, name))
            .filter(|method| method.key != caller.key)
            .collect();
        declarations
            .iter()
            .any(|method| self.may_assert_at(method, nesting + 1))
    }
}

/// The first method of the class under the name, matched without regard to case.
fn declared_method(class: &[Arc<MethodInfo>], name: &str) -> Option<Arc<MethodInfo>> {
    class.iter().find(|method| method.is_named(name)).cloned()
}

fn is_asserting_name(name: &str) -> bool {
    let lowered = name.to_lowercase();
    ASSERTING_PREFIXES.iter().any(|prefix| lowered.starts_with(prefix))
        || MOCKING_NAMES.iter().any(|mocking| lowered.contains(mocking))
}

/// Drops the `$this->addToAssertionCount()` statements with a comment trailing
/// on their line, reporting false when one sits where it cannot go.
fn remove_add_to_assertion_count<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>) -> bool {
    let Some(body) = &mut method.stmt else {
        return true;
    };
    let mut total = 0;
    let mut found = 0;
    inspect(body, &mut |node| {
        if let Some(statements) = holder(node) {
            found += statements
                .iter()
                .filter(|statement| is_add_to_assertion_count(statement))
                .count();
        }
        if let Node::ExprMethodCall(call) = node
            && is_this(call.var.as_ref())
            && is_named(call.method.as_ref(), "addToAssertionCount")
        {
            total += 1;
        }
        true
    });
    if found != total {
        return false;
    }

    inspect_mut(body, &mut |node| {
        let (statements, closing) = match node {
            Node::StmtStmtList(n) => (&mut n.stmts, &mut n.close_curly_bracket_tkn),
            Node::StmtTry(n) => (&mut n.stmts, &mut n.close_curly_bracket_tkn),
            Node::StmtCatch(n) => (&mut n.stmts, &mut n.close_curly_bracket_tkn),
            Node::StmtFinally(n) => (&mut n.stmts, &mut n.close_curly_bracket_tkn),
            _ => return true,
        };
        let Some(statements) = statements else {
            return true;
        };
        for index in 0..statements.len() {
            if !is_add_to_assertion_count(&statements[index]) {
                continue;
            }
            let next = match statements.get_mut(index + 1) {
                Some(next) => leading_token_mut(next),
                None => closing.as_mut(),
            };
            if let Some(next) = next {
                drop_trailing_comment(arena, next);
            }
        }
        remove_statements(arena, statements, &mut |statement| is_add_to_assertion_count(statement));
        true
    });
    true
}

/// The statements of a block the removal reaches.
fn holder<'t, 'a>(node: &'t Node<'a>) -> Option<&'t [Node<'a>]> {
    let statements = match node {
        Node::StmtStmtList(n) => &n.stmts,
        Node::StmtTry(n) => &n.stmts,
        Node::StmtCatch(n) => &n.stmts,
        Node::StmtFinally(n) => &n.stmts,
        _ => return None,
    };
    Some(statements.as_deref().unwrap_or_default())
}

fn is_add_to_assertion_count(statement: &Node<'_>) -> bool {
    matches!(statement, Node::StmtExpression(expression)
        if matches!(&expression.expr, Some(Node::ExprMethodCall(call))
            if is_this(call.var.as_ref()) && is_named(call.method.as_ref(), "addToAssertionCount")))
}

fn is_named(method: Option<&Node<'_>>, name: &str) -> bool {
    identifier_name(method).is_some_and(|own| own.eq_ignore_ascii_case(name))
}

/// Removes a comment that sits on the line of the removed statement, the
/// trivia of the token after it.
fn drop_trailing_comment<'a>(arena: &'a Arena, next: &mut &'a Token<'a>) {
    let Some(free_floating) = next.free_floating else {
        return;
    };
    let [space, comment, rest @ ..] = free_floating else {
        return;
    };
    if space.id != TokenId::T_WHITESPACE || space.bytes().contains(&b'\n') || comment.id != TokenId::T_COMMENT {
        return;
    }
    let mut kept = Vec::new();
    if comment.bytes().ends_with(b"\n") {
        kept.extend_from_slice(tokens::whitespace(arena, "\n").unwrap_or_default());
    }
    kept.extend_from_slice(rest);
    *next = tokens::with_trivia(arena, next, Some(arena.alloc_slice_copy(&kept)));
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{AddDoesNotPerformAssertionToNonAssertingTest, MethodKey, ParentCollector};
    use rustor_base::testing::{assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        assert_rule(
            &AddDoesNotPerformAssertionToNonAssertingTest::new(None),
            source,
            expected,
        );
    }

    #[test]
    fn fixture() {
        check(
            r#"<?php

class SomeClass extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $nothing = 5;
    }
}"#,
            r#"<?php

class SomeClass extends \PHPUnit\Framework\TestCase
{
    #[\PHPUnit\Framework\Attributes\DoesNotPerformAssertions]
    public function test()
    {
        $nothing = 5;
    }
}"#,
        );
    }

    #[test]
    fn marks_a_test_whose_override_drops_the_asserting_parent_hook() {
        check(
            r#"<?php

abstract class Base extends \PHPUnit\Framework\TestCase
{
    protected function setUp(): void
    {
        $this->assertTrue(true);
    }
}

final class ChildTest extends Base
{
    protected function setUp(): void
    {
        $value = 1;
    }

    public function testSomething()
    {
        $value = 1;
    }
}"#,
            r#"<?php

abstract class Base extends \PHPUnit\Framework\TestCase
{
    protected function setUp(): void
    {
        $this->assertTrue(true);
    }
}

final class ChildTest extends Base
{
    protected function setUp(): void
    {
        $value = 1;
    }

    #[\PHPUnit\Framework\Attributes\DoesNotPerformAssertions]
    public function testSomething()
    {
        $value = 1;
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_test_whose_override_calls_the_asserting_parent_hook() {
        check(
            r#"<?php

abstract class Base extends \PHPUnit\Framework\TestCase
{
    protected function setUp(): void
    {
        $this->assertTrue(true);
    }
}

final class ChildTest extends Base
{
    protected function setUp(): void
    {
        parent::setUp();
    }

    public function testSomething()
    {
        $value = 1;
    }
}"#,
            r#"<?php

abstract class Base extends \PHPUnit\Framework\TestCase
{
    protected function setUp(): void
    {
        $this->assertTrue(true);
    }
}

final class ChildTest extends Base
{
    protected function setUp(): void
    {
        parent::setUp();
    }

    public function testSomething()
    {
        $value = 1;
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_test_inheriting_an_asserting_parent_hook() {
        check(
            r#"<?php

abstract class Base extends \PHPUnit\Framework\TestCase
{
    protected function setUp(): void
    {
        $this->assertTrue(true);
    }
}

final class ChildTest extends Base
{

    public function testSomething()
    {
        $value = 1;
    }
}"#,
            r#"<?php

abstract class Base extends \PHPUnit\Framework\TestCase
{
    protected function setUp(): void
    {
        $this->assertTrue(true);
    }
}

final class ChildTest extends Base
{

    public function testSomething()
    {
        $value = 1;
    }
}"#,
        );
    }

    #[test]
    fn keep_assert_in_call() {
        check(
            r#"<?php

class KeepAssertInCall extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $this->doElsewhere(5);
    }

    private function doElsewhere($value)
    {
        $this->assertNotNull($value);
    }
}"#,
            r#"<?php

class KeepAssertInCall extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $this->doElsewhere(5);
    }

    private function doElsewhere($value)
    {
        $this->assertNotNull($value);
    }
}"#,
        );
    }

    #[test]
    fn keep_assert_in_static_call() {
        check(
            r#"<?php

class KeepAssertInStaticCall extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        self::doElsewhere(5);
    }

    private static function doElsewhere($value)
    {
        if ($value) {
            self::assertNotNull($value);
        }
    }
}"#,
            r#"<?php

class KeepAssertInStaticCall extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        self::doElsewhere(5);
    }

    private static function doElsewhere($value)
    {
        if ($value) {
            self::assertNotNull($value);
        }
    }
}"#,
        );
    }

    #[test]
    fn skip_dynamic_method_call() {
        let source = r#"<?php

class SkipDynamicMethodCall extends \PHPUnit\Framework\TestCase
{
    public function testFormatTime(?string $expectedResult, ?\DateTimeInterface $date, string $assertMethod = 'assertSame'): void
    {
        $this->{$assertMethod}($expectedResult, $date);
    }

    public function testVariableName(string $assertMethod = 'assertSame'): void
    {
        $this->$assertMethod(1, 1);
    }

    public function testStaticVariableName(string $assertMethod = 'assertSame'): void
    {
        static::$assertMethod(1, 1);
    }

    public function testSelfVariableName(string $assertMethod = 'assertSame'): void
    {
        self::{$assertMethod}(1, 1);
    }

    public function testCallUserFunc(string $assertMethod = 'assertSame'): void
    {
        call_user_func([$this, $assertMethod], 1, 1);
    }

    public function testCallUserFuncArray(string $assertMethod = 'assertSame'): void
    {
        call_user_func_array([$this, $assertMethod], [1, 1]);
    }

    public function testFirstClassCallable(string $assertMethod = 'assertSame'): void
    {
        $assert = $this->$assertMethod(...);
        $assert(1, 1);
    }
}"#;
        check(source, source);
    }

    #[test]
    fn keep_assert() {
        check(
            r#"<?php

class KeepAssert extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $nothing = 5;
        $this->assertNotNull(5);
    }

    public function testStatic()
    {
        $nothing = 5;
        self::assertNotNull(5);
    }
}"#,
            r#"<?php

class KeepAssert extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $nothing = 5;
        $this->assertNotNull(5);
    }

    public function testStatic()
    {
        $nothing = 5;
        self::assertNotNull(5);
    }
}"#,
        );
    }

    #[test]
    fn keep_non_public() {
        check(
            r#"<?php

class KeepNonPublic extends \PHPUnit\Framework\TestCase
{
    protected function testDelegated()
    {
    }
}"#,
            r#"<?php

class KeepNonPublic extends \PHPUnit\Framework\TestCase
{
    protected function testDelegated()
    {
    }
}"#,
        );
    }

    #[test]
    fn keep_non_test() {
        check(
            r#"<?php

class KeepNonTest extends \PHPUnit\Framework\TestCase
{
    public function provideData()
    {
    }
}"#,
            r#"<?php

class KeepNonTest extends \PHPUnit\Framework\TestCase
{
    public function provideData()
    {
    }
}"#,
        );
    }

    #[test]
    fn kernel_test_case_parent_set_up() {
        check(
            r#"<?php

use Symfony\Bundle\FrameworkBundle\Test\WebTestCase;

final class KernelTestCaseParentSetUp extends WebTestCase
{
    protected function setUp(): void
    {
        parent::setUp();
    }

    public function testSomething()
    {
        $value = 1;
    }
}"#,
            r#"<?php

use Symfony\Bundle\FrameworkBundle\Test\WebTestCase;

final class KernelTestCaseParentSetUp extends WebTestCase
{
    protected function setUp(): void
    {
        parent::setUp();
    }

    #[\PHPUnit\Framework\Attributes\DoesNotPerformAssertions]
    public function testSomething()
    {
        $value = 1;
    }
}"#,
        );
    }

    #[test]
    fn non_asserting_set_up() {
        check(
            r#"<?php

use PHPUnit\Framework\TestCase;

class NonAssertingSetUp extends TestCase
{
    protected function setUp(): void
    {
        $this->value = 1;
    }

    public function testSomething()
    {
        $value = 5;
    }
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

class NonAssertingSetUp extends TestCase
{
    protected function setUp(): void
    {
        $this->value = 1;
    }

    #[\PHPUnit\Framework\Attributes\DoesNotPerformAssertions]
    public function testSomething()
    {
        $value = 5;
    }
}"#,
        );
    }

    #[test]
    fn declines_parent_test_call_without_assert_the_parent_is_no_framework_test_case() {
        check(
            r#"<?php

use Rector\PHPUnit\Tests\PHPUnit60\Rector\ClassMethod\AddDoesNotPerformAssertionToNonAssertingTestRector\Source\AbstractClassWithNonAssertingMethod;

class ParentTestCallWithoutAssert extends AbstractClassWithNonAssertingMethod
{
    public function testSomething()
    {
        parent::testSomething();
    }
}"#,
            r#"<?php

use Rector\PHPUnit\Tests\PHPUnit60\Rector\ClassMethod\AddDoesNotPerformAssertionToNonAssertingTestRector\Source\AbstractClassWithNonAssertingMethod;

class ParentTestCallWithoutAssert extends AbstractClassWithNonAssertingMethod
{
    public function testSomething()
    {
        parent::testSomething();
    }
}"#,
        );
    }

    #[test]
    fn remove_add_to_assertion_count_in_try_catch() {
        check(
            r#"<?php

class RemoveAddToAssertionCountInTryCatch extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        try {
            $this->someMethodCall();
            $this->addToAssertionCount(1);
        } catch (\Throwable $throwable) {
        }
    }

    private function someMethodCall()
    {
    }
}"#,
            r#"<?php

class RemoveAddToAssertionCountInTryCatch extends \PHPUnit\Framework\TestCase
{
    #[\PHPUnit\Framework\Attributes\DoesNotPerformAssertions]
    public function test()
    {
        try {
            $this->someMethodCall();
        } catch (\Throwable $throwable) {
        }
    }

    private function someMethodCall()
    {
    }
}"#,
        );
    }

    #[test]
    fn remove_add_to_assertion_count() {
        check(
            r#"<?php

class RemoveAddToAssertionCount extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $this->someMethodCall();
        $this->addToAssertionCount(1);
    }

    private function someMethodCall()
    {
    }
}"#,
            r#"<?php

class RemoveAddToAssertionCount extends \PHPUnit\Framework\TestCase
{
    #[\PHPUnit\Framework\Attributes\DoesNotPerformAssertions]
    public function test()
    {
        $this->someMethodCall();
    }

    private function someMethodCall()
    {
    }
}"#,
        );
    }

    #[test]
    fn remove_add_to_assertion_count_with_comment() {
        check(
            r#"<?php

class RemoveAddToAssertionCountWithComment extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $this->someMethodCall();

        $this->addToAssertionCount(1); // Verify that no exception is thrown
    }

    private function someMethodCall()
    {
    }
}"#,
            r#"<?php

class RemoveAddToAssertionCountWithComment extends \PHPUnit\Framework\TestCase
{
    #[\PHPUnit\Framework\Attributes\DoesNotPerformAssertions]
    public function test()
    {
        $this->someMethodCall();
    }

    private function someMethodCall()
    {
    }
}"#,
        );
    }

    #[test]
    fn sibling_classes_with_same_helper_body() {
        check(
            r#"<?php

use PHPUnit\Framework\TestCase;

final class SiblingHelperNonAsserting extends TestCase
{
    public function testHelper()
    {
        $this->helper();
    }

    private function helper()
    {
        $value = 1;
    }
}

final class SiblingHelperAsserting extends TestCase
{
    public function testHelper()
    {
        $this->helper();
    }

    private function helper()
    {
        $this->assertTrue(true);
    }
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

final class SiblingHelperNonAsserting extends TestCase
{
    #[\PHPUnit\Framework\Attributes\DoesNotPerformAssertions]
    public function testHelper()
    {
        $this->helper();
    }

    private function helper()
    {
        $value = 1;
    }
}

final class SiblingHelperAsserting extends TestCase
{
    public function testHelper()
    {
        $this->helper();
    }

    private function helper()
    {
        $this->assertTrue(true);
    }
}"#,
        );
    }

    #[test]
    fn skip_abstract_class_test_method() {
        check(
            r#"<?php

use PHPUnit\Framework\TestCase;

abstract class SkipAbstractClassTestMethod extends TestCase
{
    // a child class can add asserting lifecycle methods
    public function testSomething()
    {
        $value = 5;
    }
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

abstract class SkipAbstractClassTestMethod extends TestCase
{
    // a child class can add asserting lifecycle methods
    public function testSomething()
    {
        $value = 5;
    }
}"#,
        );
    }

    #[test]
    fn skip_asserting_set_up() {
        check(
            r#"<?php

use PHPUnit\Framework\TestCase;

class SkipAssertingSetUp extends TestCase
{
    protected function setUp(): void
    {
        $this->assertTrue(true);
    }

    public function testSomething()
    {
        $value = 5;
    }
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

class SkipAssertingSetUp extends TestCase
{
    protected function setUp(): void
    {
        $this->assertTrue(true);
    }

    public function testSomething()
    {
        $value = 5;
    }
}"#,
        );
    }

    #[test]
    fn skip_call_on_mock() {
        check(
            r#"<?php

use PHPUnit\Framework\TestCase;
use Rector\PHPUnit\Tests\PHPUnit60\Rector\ClassMethod\AddDoesNotPerformAssertionToNonAssertingTestRector\Source\SomeUser;

final class SkipCallOnMock extends TestCase
{
    public function test()
    {
        $mockNetteUser = $this->getMockBuilder(SomeUser::class)
            ->getMock();

        $this->runSomething($mockNetteUser);
    }
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;
use Rector\PHPUnit\Tests\PHPUnit60\Rector\ClassMethod\AddDoesNotPerformAssertionToNonAssertingTestRector\Source\SomeUser;

final class SkipCallOnMock extends TestCase
{
    public function test()
    {
        $mockNetteUser = $this->getMockBuilder(SomeUser::class)
            ->getMock();

        $this->runSomething($mockNetteUser);
    }
}"#,
        );
    }

    #[test]
    fn skip_existing_annotation() {
        check(
            r#"<?php

class SkipExistingAnnotation extends \PHPUnit\Framework\TestCase
{
    /**
     * @doesNotPerformAssertions
     */
    public function testSomething(): void
    {
    }
}"#,
            r#"<?php

class SkipExistingAnnotation extends \PHPUnit\Framework\TestCase
{
    /**
     * @doesNotPerformAssertions
     */
    public function testSomething(): void
    {
    }
}"#,
        );
    }

    #[test]
    fn skip_expects() {
        check(
            r#"<?php

use PHPUnit\Framework\TestCase;

class Blah {}
class Other {}

class TestSomething extends TestCase
{
    public function test_blah()
    {
        $a = $this->createMock(Blah::class);

        $a->expects($this->once())->method('something');

        (new Other())->whatever($a);
    }
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

class Blah {}
class Other {}

class TestSomething extends TestCase
{
    public function test_blah()
    {
        $a = $this->createMock(Blah::class);

        $a->expects($this->once())->method('something');

        (new Other())->whatever($a);
    }
}"#,
        );
    }

    #[test]
    fn marks_a_test_whose_same_file_trait_hook_calls_a_non_asserting_parent() {
        check(
            r#"<?php

use PHPUnit\Framework\TestCase;

trait NonAssertingSetUp
{
    protected function setUp(): void
    {
        parent::setUp();
    }
}

final class SomeTest extends TestCase
{
    use NonAssertingSetUp;

    public function testSomething()
    {
        $value = 5;
    }
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

trait NonAssertingSetUp
{
    protected function setUp(): void
    {
        parent::setUp();
    }
}

final class SomeTest extends TestCase
{
    use NonAssertingSetUp;

    #[\PHPUnit\Framework\Attributes\DoesNotPerformAssertions]
    public function testSomething()
    {
        $value = 5;
    }
}"#,
        );
    }

    #[test]
    fn skips_a_test_whose_same_file_trait_hook_asserts() {
        check(
            r#"<?php

use PHPUnit\Framework\TestCase;

trait AssertingSetUp
{
    protected function setUp(): void
    {
        $this->assertTrue(true);
    }
}

final class SomeTest extends TestCase
{
    use AssertingSetUp;

    public function testSomething()
    {
        $value = 5;
    }
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

trait AssertingSetUp
{
    protected function setUp(): void
    {
        $this->assertTrue(true);
    }
}

final class SomeTest extends TestCase
{
    use AssertingSetUp;

    public function testSomething()
    {
        $value = 5;
    }
}"#,
        );
    }

    #[test]
    fn skip_trait() {
        check(
            r#"<?php

trait SomeNonAssertingTrait
{
    public function testSomething()
    {
        $nothing = 5;
    }
}"#,
            r#"<?php

trait SomeNonAssertingTrait
{
    public function testSomething()
    {
        $nothing = 5;
    }
}"#,
        );
    }

    #[test]
    fn test_in_annotation() {
        check(
            r#"<?php

class TestInAnnotation extends \PHPUnit\Framework\TestCase
{
    /**
     * @test
     */
    public function thisIsTest()
    {
        $nothing = 5;
    }
}"#,
            r#"<?php

class TestInAnnotation extends \PHPUnit\Framework\TestCase
{
    /**
     * @test
     */
    #[\PHPUnit\Framework\Attributes\DoesNotPerformAssertions]
    public function thisIsTest()
    {
        $nothing = 5;
    }
}"#,
        );
    }

    #[test]
    fn test_in_annotation_with_test_attribute() {
        check(
            r#"<?php

class TestInAnnotationWithTestAttribute extends \PHPUnit\Framework\TestCase
{
    #[\PHPUnit\Framework\Attributes\Test]
    public function thisIsTest()
    {
        $nothing = 5;
    }
}"#,
            r#"<?php

class TestInAnnotationWithTestAttribute extends \PHPUnit\Framework\TestCase
{
    #[\PHPUnit\Framework\Attributes\Test]
    #[\PHPUnit\Framework\Attributes\DoesNotPerformAssertions]
    public function thisIsTest()
    {
        $nothing = 5;
    }
}"#,
        );
    }

    #[test]
    fn merge_numbers_the_later_methods_after_the_earlier_ones() {
        let collect = |source: &str| {
            let mut parents = ParentCollector::new();
            with_root(source, |_, root| parents.collect(root));
            parents
        };
        let mut merged = collect("<?php\nabstract class First extends TestCase { function a() {} function b() {} }");
        merged.merge(collect(
            "<?php\nabstract class Second extends TestCase { function c() {} }",
        ));

        let keys = |name: &str| -> Vec<MethodKey> {
            merged
                .class(name)
                .map(|class| class.methods.iter().map(|method| method.key).collect())
                .unwrap_or_default()
        };
        assert!(keys("first") == [MethodKey::Project(1), MethodKey::Project(2)]);
        assert!(keys("second") == [MethodKey::Project(3)]);
        assert_eq!(merged.next_id, 3);
    }

    #[test]
    fn follows_parents_other_files_declare() {
        let mut parents = ParentCollector::new();
        with_root(
            r#"<?php
namespace App;
abstract class AbstractNonAssertingTest extends \PHPUnit\Framework\TestCase
{
    public function testParent()
    {
        $value = 1;
    }
}
abstract class AbstractAssertingTest extends \PHPUnit\Framework\TestCase
{
    protected function tearDown(): void
    {
        $this->assertTrue(true);
    }
}"#,
            |_, root| parents.collect(root),
        );
        let rule = AddDoesNotPerformAssertionToNonAssertingTest::with_parents(None, Arc::new(parents));
        assert_rule(
            &rule,
            r#"<?php
use App\AbstractAssertingTest;
use App\AbstractNonAssertingTest;
final class CallsParentTest extends AbstractNonAssertingTest
{
    public function testParent()
    {
        parent::testParent();
    }
}
final class InheritsAssertingHookTest extends AbstractAssertingTest
{
    public function testSomething()
    {
        $value = 1;
    }
}"#,
            r#"<?php
use App\AbstractAssertingTest;
use App\AbstractNonAssertingTest;
final class CallsParentTest extends AbstractNonAssertingTest
{
    #[\PHPUnit\Framework\Attributes\DoesNotPerformAssertions]
    public function testParent()
    {
        parent::testParent();
    }
}
final class InheritsAssertingHookTest extends AbstractAssertingTest
{
    public function testSomething()
    {
        $value = 1;
    }
}"#,
        );
    }

    #[test]
    fn follows_traits_other_files_declare() {
        let mut parents = ParentCollector::new();
        with_root(
            r#"<?php
namespace App;
trait AssertingSetUpTrait
{
    protected function setUp(): void
    {
        $this->assertTrue(true);
    }
}"#,
            |_, root| parents.collect(root),
        );
        let rule = AddDoesNotPerformAssertionToNonAssertingTest::with_parents(None, Arc::new(parents));
        assert_rule(
            &rule,
            r#"<?php
use App\AssertingSetUpTrait;
final class OverridesTraitSetUpTest extends \PHPUnit\Framework\TestCase
{
    use AssertingSetUpTrait;

    protected function setUp(): void
    {
        $value = 1;
    }

    public function testSomething()
    {
        $value = 5;
    }
}
final class UsesTraitSetUpTest extends \PHPUnit\Framework\TestCase
{
    use AssertingSetUpTrait;

    public function testSomething()
    {
        $value = 5;
    }
}"#,
            r#"<?php
use App\AssertingSetUpTrait;
final class OverridesTraitSetUpTest extends \PHPUnit\Framework\TestCase
{
    use AssertingSetUpTrait;

    protected function setUp(): void
    {
        $value = 1;
    }

    #[\PHPUnit\Framework\Attributes\DoesNotPerformAssertions]
    public function testSomething()
    {
        $value = 5;
    }
}
final class UsesTraitSetUpTest extends \PHPUnit\Framework\TestCase
{
    use AssertingSetUpTrait;

    public function testSomething()
    {
        $value = 5;
    }
}"#,
        );
    }

    #[test]
    fn takes_an_assert_past_the_nesting_limit_as_none() {
        check(
            r#"<?php
final class SharedHelperTest extends \PHPUnit\Framework\TestCase
{
    public function testDeepCall(): void
    {
        $this->firstStep();
    }

    public function testShallowCall(): void
    {
        $this->sharedHelper();
    }

    private function firstStep(): void
    {
        $this->secondStep();
    }

    private function secondStep(): void
    {
        $this->thirdStep();
    }

    private function thirdStep(): void
    {
        $this->sharedHelper();
    }

    private function sharedHelper(): void
    {
        $this->checkResult();
    }

    private function checkResult(): void
    {
        self::assertTrue(true);
    }
}"#,
            r#"<?php
final class SharedHelperTest extends \PHPUnit\Framework\TestCase
{
    #[\PHPUnit\Framework\Attributes\DoesNotPerformAssertions]
    public function testDeepCall(): void
    {
        $this->firstStep();
    }

    public function testShallowCall(): void
    {
        $this->sharedHelper();
    }

    private function firstStep(): void
    {
        $this->secondStep();
    }

    private function secondStep(): void
    {
        $this->thirdStep();
    }

    private function thirdStep(): void
    {
        $this->sharedHelper();
    }

    private function sharedHelper(): void
    {
        $this->checkResult();
    }

    private function checkResult(): void
    {
        self::assertTrue(true);
    }
}"#,
        );
    }
}
