//! Replaces a string holding a known qualified class name with the `::class`
//! constant PHP 5.5 added, so `'App\Event\OrderPlaced'` becomes
//! `\App\Event\OrderPlaced::class`.
//!
//! A `'App\SomeClass::run'` member reference naming a known class becomes
//! `\App\SomeClass::class . '::run'`, and so does an `'App\SomeClass::'` prefix
//! on the left of a concatenation. Inside the named class itself - not a
//! trait, where self is the using class - the class is spelled `self::class`.
//! An enum declared in another file counts as known when the project's enums
//! are given.
//!
//! A known class named inside a longer string is cut out too, so `'Call
//! "App\Order::run()"'` becomes `'Call "' . \App\Order::class . '::run()"'`,
//! wherever a concatenation reads the same as the string. A text passed to
//! `__()` stays whole, as its translation is found by the literal string.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{
    Arena, ExprBinaryConcat, ExprClassConstFetch, IntoNode, NameFullyQualified, Node, ScalarString, Vec,
};
use php_parser::token::TokenId;
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;
use php_parser::visitor::walk::for_each_child;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope;
use rustor_base::rule::internal::enumcollector::EnumCollector;
use rustor_base::rule::internal::fnmatch::fnmatch;
use rustor_base::rule::internal::nodeutil::{identifier, identifier_name, node_id, text};
use rustor_base::rule::internal::nodewalk::{bracketed, inspect, replace};
use rustor_base::rule::internal::tokens::{self, Trivia};

/// Answers whether a fully qualified name is an enum the project declares,
/// with its name spelled as declared.
pub trait EnumLookup: Send + Sync {
    fn declared_name(&self, class_name: &str) -> Option<String>;
}

impl EnumLookup for EnumCollector {
    fn declared_name(&self, class_name: &str) -> Option<String> {
        EnumCollector::declared_name(self, class_name).map(str::to_string)
    }
}

/// Replaces class-name strings with the matching `::class` constant.
#[derive(Default)]
pub struct ClassStringToClassConstant {
    pub php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
    enums: Option<Arc<dyn EnumLookup>>,
    skipped_classes: std::vec::Vec<String>,
}

impl ClassStringToClassConstant {
    pub fn new(php_version: Option<Version>) -> Self {
        ClassStringToClassConstant {
            php_version,
            ..Default::default()
        }
    }

    /// Adds the project-wide class registry to the evidence, so a string
    /// naming a class declared in another file of the run is rewritten too.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        ClassStringToClassConstant {
            php_version,
            class_registry: Some(class_registry),
            ..Default::default()
        }
    }

    /// Like [`Self::with_registry`], also counting the enums the project
    /// declares as known classes.
    pub fn with_registry_and_enums(
        php_version: Option<Version>,
        class_registry: Arc<Registry>,
        enums: Arc<dyn EnumLookup>,
    ) -> Self {
        ClassStringToClassConstant {
            php_version,
            class_registry: Some(class_registry),
            enums: Some(enums),
            ..Default::default()
        }
    }

    /// Reads the class names and `*` patterns to keep as strings.
    pub fn configure(&mut self, configuration: &str) -> Result<(), String> {
        self.skipped_classes = serde_json::from_str(configuration).map_err(|error| error.to_string())?;
        Ok(())
    }

    fn is_skipped(&self, class_name: &str) -> bool {
        self.skipped_classes.iter().any(|skipped| {
            if skipped.contains('*') {
                fnmatch(skipped.as_bytes(), class_name.as_bytes())
            } else {
                skipped.eq_ignore_ascii_case(class_name)
            }
        })
    }

    /// Whether the run has evidence that a name is a class, spelled as
    /// declared: the file declares or imports it, or the project registry
    /// resolves it to exactly one declaration. A name written in another case
    /// stays a string, as Rector compares it with the declared name.
    fn is_known(&self, class_name: &str, known_names: &KnownNames) -> bool {
        let key = class_name.to_lowercase();
        let declared_name = known_names
            .declared
            .get(&key)
            .cloned()
            .or_else(|| {
                self.class_registry
                    .as_ref()
                    .and_then(|class_registry| class_registry.declared_name(class_name))
                    .map(str::to_string)
            })
            .or_else(|| self.enums.as_ref().and_then(|enums| enums.declared_name(class_name)))
            .or_else(|| known_names.imported.get(&key).cloned());
        declared_name.is_some_and(|declared_name| declared_name == class_name)
    }

    /// Plans the rewrite of each string the file has evidence is a class name.
    fn plan<'a>(
        &self,
        node: &Node<'a>,
        parent: Option<&Node<'a>>,
        facts: &Facts<'_>,
        plans: &mut HashMap<usize, Plan>,
    ) {
        if let (Node::ScalarString(string), Some(parent)) = (node, parent) {
            let key = node_id(node);
            if !facts.is_a_arguments.contains(&key) && !facts.translated_texts.contains(&key) {
                let enclosing = facts.enclosing_classes.get(&key).copied().unwrap_or_default();
                if let Some(plan) = self.member_reference(node, string, parent, enclosing, &facts.known_names) {
                    plans.insert(key, plan);
                } else if let Some(class_name) = qualified_class_name(string) {
                    if !self.is_skipped(&class_name) && self.is_known(&class_name, &facts.known_names) {
                        let class = (class_name != enclosing).then_some(class_name);
                        plans.insert(key, Plan::Class { class, member: None });
                    }
                } else if is_concatenable_slot(parent)
                    && !is_invalid_member_reference(string)
                    && let Some(pieces) = self.embedded_pieces(string, enclosing, &facts.known_names)
                {
                    plans.insert(key, Plan::Embedded(pieces));
                }
            }
        }
        for_each_child(node, &mut |child| self.plan(child, Some(node), facts, plans));
    }

    /// Plans `'App\SomeClass::run'` as `\App\SomeClass::class . '::run'`, or a
    /// `'App\SomeClass::'` left of a concatenation as `\App\SomeClass::class .
    /// '::'`, when the class named is known; the enclosing class is spelled
    /// `self::class`. Concatenation is associative, so the rewrite reads the
    /// same next to another `.`; anywhere else the operator would bind
    /// differently, so only plain value slots qualify.
    fn member_reference(
        &self,
        node: &Node<'_>,
        string: &ScalarString<'_>,
        parent: &Node<'_>,
        enclosing_class: &str,
        known_names: &KnownNames,
    ) -> Option<Plan> {
        let literal = literal_text(string)?;
        let (class_name, member) = literal.strip_prefix('\\').unwrap_or(&literal).split_once("::")?;
        if member.contains("::") || self.is_skipped(class_name) {
            return None;
        }
        let is_self = !enclosing_class.is_empty() && class_name == enclosing_class;
        if !is_self && (!is_qualified_class_name(class_name) || !self.is_known(class_name, known_names)) {
            return None;
        }
        match parent {
            Node::ExprBinaryConcat(concat) => {
                if member.is_empty() && concat.left.as_ref().map(node_id) != Some(node_id(node)) {
                    return None;
                }
            }
            Node::ExprArrayItem(_)
            | Node::StmtReturn(_)
            | Node::ExprAssign(_)
            | Node::Argument(_)
            | Node::ExprArrowFunction(_) => {
                if member.is_empty() {
                    return None;
                }
            }
            _ => return None,
        }
        if !member.is_empty() && !is_identifier(member) {
            return None;
        }
        Some(Plan::Class {
            class: (!is_self).then(|| class_name.to_string()),
            member: Some(member.to_string()),
        })
    }

    /// Cuts each known class named inside a longer literal out of it, keeping
    /// the rest as new single-quoted literals, as Rector prints them; none when the literal
    /// names no known class or holds an escape other than `\\` and `\'`.
    fn embedded_pieces(
        &self,
        string: &ScalarString<'_>,
        enclosing_class: &str,
        known_names: &KnownNames,
    ) -> Option<std::vec::Vec<Piece>> {
        if string.minus_tkn.is_some() {
            return None;
        }
        let raw = std::str::from_utf8(string.string_tkn?.bytes()).ok()?;
        let bytes = raw.as_bytes();
        if bytes.len() < 2 || bytes[0] != bytes[bytes.len() - 1] {
            return None;
        }
        let quote = bytes[0];
        let body = &raw[1..raw.len() - 1];
        let units = literal_units(body, quote)?;
        let decoded: std::vec::Vec<u8> = units.iter().map(|unit| unit.0).collect();
        let literal =
            |from: usize, to: usize| -> Option<Piece> { Some(Piece::Literal(single_quoted(&decoded[from..to])?)) };
        let mut pieces = std::vec::Vec::new();
        let mut literal_start = 0;
        let mut index = 0;
        while index < decoded.len() {
            let Some(end) = embedded_name_end(&decoded, index) else {
                index += 1;
                continue;
            };
            let class_name = std::str::from_utf8(&decoded[index..end]).ok()?;
            let is_self = !enclosing_class.is_empty() && class_name == enclosing_class;
            if !self.is_skipped(class_name) && (is_self || self.is_known(class_name, known_names)) {
                if literal_start < index {
                    pieces.push(literal(literal_start, index)?);
                }
                pieces.push(Piece::Class((!is_self).then(|| class_name.to_string())));
                literal_start = end;
            }
            index = end;
        }
        if !pieces.iter().any(|piece| matches!(piece, Piece::Class(_))) {
            return None;
        }
        if literal_start < decoded.len() {
            pieces.push(literal(literal_start, decoded.len())?);
        }
        Some(pieces)
    }
}

impl Rule for ClassStringToClassConstant {
    fn name(&self) -> &'static str {
        "class-string-to-class-constant"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(5, 5)))
        {
            return false;
        }
        let plans = {
            let facts = Facts {
                known_names: collect_known_names(root),
                is_a_arguments: collect_is_a_arguments(root),
                translated_texts: collect_translated_texts(root),
                enclosing_classes: collect_enclosing_classes(root),
            };
            let mut plans = HashMap::new();
            for_each_child(root, &mut |child| self.plan(child, Some(root), &facts, &mut plans));
            plans
        };
        if plans.is_empty() {
            return false;
        }
        let arena = context.arena;
        // a concatenation right of another one keeps its own parentheses, as php-parser prints it
        let mut right_operands = HashSet::new();
        inspect(root, &mut |node| {
            if let Node::ExprBinaryConcat(parent) = node
                && let Some(right) = parent.right.as_ref()
            {
                right_operands.insert(node_id(right));
            }
            true
        });
        replace(root, &mut |node| {
            let plan = plans.get(&node_id(node))?;
            let is_right_operand = right_operands.contains(&node_id(node));
            let wrap = |concatenation: Node<'a>| match is_right_operand {
                true => bracketed(arena, concatenation),
                false => concatenation,
            };
            let Node::ScalarString(string) = node else {
                return None;
            };
            let trivia = string.string_tkn.and_then(|token| token.free_floating);
            match plan {
                Plan::Class { class, member } => {
                    let constant = class_piece(arena, class.as_deref(), trivia);
                    let Some(member) = member else {
                        return Some(constant);
                    };
                    let suffix = string_literal(arena, &format!("'::{member}'"), tokens::whitespace(arena, " "));
                    Some(wrap(concat(arena, constant, suffix)))
                }
                Plan::Embedded(pieces) => {
                    let mut nodes = pieces.iter().enumerate().map(|(position, piece)| {
                        let trivia = if position == 0 {
                            trivia
                        } else {
                            tokens::whitespace(arena, " ")
                        };
                        match piece {
                            Piece::Literal(literal) => string_literal(arena, literal, trivia),
                            Piece::Class(class) => class_piece(arena, class.as_deref(), trivia),
                        }
                    });
                    let first = nodes.next()?;
                    let Some(second) = nodes.next() else {
                        return Some(first);
                    };
                    let whole = nodes.fold(concat(arena, first, second), |left, right| concat(arena, left, right));
                    Some(wrap(whole))
                }
            }
        });
        true
    }
}

/// What the file vouches for, gathered before any rewrite.
struct Facts<'n> {
    known_names: KnownNames,
    is_a_arguments: HashSet<usize>,
    translated_texts: HashSet<usize>,
    enclosing_classes: HashMap<usize, &'n str>,
}

/// The rewrite of one string.
enum Plan {
    /// The class to name, none for `self`, and the member a reference appends.
    Class {
        class: Option<String>,
        member: Option<String>,
    },
    /// A longer literal cut around the classes it names.
    Embedded(std::vec::Vec<Piece>),
}

/// A part of a cut literal: its own text, quotes included, or a class, none
/// for `self`.
enum Piece {
    Literal(String),
    Class(Option<String>),
}

/// The `\Foo\Bar::class` or, for none, `self::class` node.
fn class_piece<'a>(arena: &'a Arena, class_name: Option<&str>, trivia: Trivia<'a>) -> Node<'a> {
    match class_name {
        Some(class_name) => class_const_fetch(arena, class_name, trivia),
        None => self_class_const_fetch(arena, trivia),
    }
}

/// A string node printing text, quotes included, as it is.
fn string_literal<'a>(arena: &'a Arena, text: &str, trivia: Trivia<'a>) -> Node<'a> {
    let token = tokens::with_trivia(
        arena,
        tokens::token(arena, TokenId::T_CONSTANT_ENCAPSED_STRING, text),
        trivia,
    );
    ScalarString {
        string_tkn: Some(token),
        value: token.value,
        ..Default::default()
    }
    .node(arena)
}

/// The `left . right` node.
fn concat<'a>(arena: &'a Arena, left: Node<'a>, right: Node<'a>) -> Node<'a> {
    ExprBinaryConcat {
        left: Some(left),
        op_tkn: Some(tokens::with_trivia(
            arena,
            tokens::char_token(arena, b'.'),
            tokens::whitespace(arena, " "),
        )),
        right: Some(right),
        ..Default::default()
    }
    .node(arena)
}

/// Whether a string can be replaced by a concatenation and read the same:
/// where its parent binds looser than `.` - an argument, an array item, an
/// assigned, returned, echoed or default value, a comparison, `??`, ternary or
/// match operand - or as an operand of another concatenation, which is
/// associative.
fn is_concatenable_slot(parent: &Node<'_>) -> bool {
    matches!(
        parent,
        Node::Argument(_)
            | Node::ExprBinaryConcat(_)
            | Node::ExprArrayItem(_)
            | Node::ExprAssign(_)
            | Node::ExprAssignConcat(_)
            | Node::ExprAssignCoalesce(_)
            | Node::StmtReturn(_)
            | Node::StmtEcho(_)
            | Node::ExprPrint(_)
            | Node::StmtConstant(_)
            | Node::StmtProperty(_)
            | Node::StmtStaticVar(_)
            | Node::ExprBinaryEqual(_)
            | Node::ExprBinaryNotEqual(_)
            | Node::ExprBinaryIdentical(_)
            | Node::ExprBinaryNotIdentical(_)
            | Node::ExprBinaryCoalesce(_)
            | Node::ExprTernary(_)
            | Node::MatchArm(_)
            | Node::ExprYield(_)
            | Node::ExprArrowFunction(_)
    )
}

/// The text spelled as a single-quoted literal the way php-parser prints a new
/// string: `'` escaped, `\\` doubled before `'`, `\\`, the end or after another `\\`.
fn single_quoted(text: &[u8]) -> Option<String> {
    let mut spelled = std::vec::Vec::with_capacity(text.len() + 2);
    spelled.push(b'\'');
    for (index, &byte) in text.iter().enumerate() {
        let escape = match byte {
            b'\'' => true,
            b'\\' => {
                matches!(text.get(index + 1), None | Some(b'\'' | b'\\')) || (index > 0 && text[index - 1] == b'\\')
            }
            _ => false,
        };
        if escape {
            spelled.push(b'\\');
        }
        spelled.push(byte);
    }
    spelled.push(b'\'');
    String::from_utf8(spelled).ok()
}

/// The units of a literal's body: each byte it stands for, with the span of
/// its spelling; none for a double-quoted body holding an escape other than
/// `\\` or a `$`.
fn literal_units(body: &str, quote: u8) -> Option<std::vec::Vec<(u8, usize, usize)>> {
    let bytes = body.as_bytes();
    let mut units = std::vec::Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'\\' {
            let next = bytes.get(index + 1).copied();
            let escaped = match quote {
                b'\'' => matches!(next, Some(b'\\' | b'\'')),
                _ if next == Some(b'\\') => true,
                _ => return None,
            };
            if escaped {
                units.push((next?, index, index + 2));
                index += 2;
                continue;
            }
        } else if byte == b'$' && quote == b'"' {
            return None;
        }
        units.push((byte, index, index + 1));
        index += 1;
    }
    Some(units)
}

/// The end of a qualified class name starting at index of decoded text,
/// standing on its own: not inside a longer name, a namespace prefix with a
/// trailing separator, or after a doubled separator.
fn embedded_name_end(decoded: &[u8], index: usize) -> Option<usize> {
    if !is_label_start(decoded[index]) {
        return None;
    }
    if index > 0 {
        let previous = decoded[index - 1];
        if is_label_byte(previous) {
            return None;
        }
        if previous == b'\\' && index > 1 && (is_label_byte(decoded[index - 2]) || decoded[index - 2] == b'\\') {
            return None;
        }
    }
    let mut end = index;
    let mut qualified = false;
    loop {
        while end < decoded.len() && is_label_byte(decoded[end]) {
            end += 1;
        }
        if end + 1 < decoded.len() && decoded[end] == b'\\' && is_label_start(decoded[end + 1]) {
            qualified = true;
            end += 1;
            continue;
        }
        break;
    }
    if !qualified || decoded.get(end) == Some(&b'\\') {
        return None;
    }
    Some(end)
}

fn is_label_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_' || byte >= 0x80
}

fn is_label_byte(byte: u8) -> bool {
    is_label_start(byte) || byte.is_ascii_digit()
}

/// The strings passed straight to is_a(), which Rector leaves as strings.
fn collect_is_a_arguments(root: &Node<'_>) -> HashSet<usize> {
    let mut arguments = HashSet::new();
    inspect(root, &mut |node| {
        let Node::ExprFunctionCall(call) = node else {
            return true;
        };
        if !last_name_part(call.function.as_ref()).eq_ignore_ascii_case("is_a") {
            return true;
        }
        for argument in call.args.iter().flatten() {
            if let Node::Argument(argument) = argument
                && let Some(string @ Node::ScalarString(_)) = &argument.expr
            {
                arguments.insert(node_id(string));
            }
        }
        true
    });
    arguments
}

/// The last part of a called function's name, or "" for a call through a
/// variable or a closure.
/// The strings of the text passed to `__()`, a function or a method, which must
/// stay literal, as the whole text is the key of its translation.
fn collect_translated_texts(root: &Node<'_>) -> HashSet<usize> {
    let mut texts = HashSet::new();
    inspect(root, &mut |node| {
        let (name, args) = match node {
            Node::ExprFunctionCall(call) => (last_name_part(call.function.as_ref()), &call.args),
            Node::ExprMethodCall(call) => (identifier_name(call.method.as_ref()).unwrap_or_default(), &call.args),
            Node::ExprNullsafeMethodCall(call) => {
                (identifier_name(call.method.as_ref()).unwrap_or_default(), &call.args)
            }
            Node::ExprStaticCall(call) => (identifier_name(call.call.as_ref()).unwrap_or_default(), &call.args),
            _ => return true,
        };
        if name == "__"
            && let Some(Node::Argument(argument)) = args.iter().flatten().next()
            && let Some(text) = argument.expr.as_ref()
        {
            collect_joined_strings(text, &mut texts);
        }
        true
    });
    texts
}

/// Adds the string itself, or every string of a concatenation.
fn collect_joined_strings(node: &Node<'_>, strings: &mut HashSet<usize>) {
    match node {
        Node::ScalarString(_) => {
            strings.insert(node_id(node));
        }
        Node::ExprBinaryConcat(concat) => {
            for operand in [concat.left.as_ref(), concat.right.as_ref()].into_iter().flatten() {
                collect_joined_strings(operand, strings);
            }
        }
        Node::ExprBrackets(brackets) => {
            if let Some(expr) = brackets.expr.as_ref() {
                collect_joined_strings(expr, strings);
            }
        }
        _ => {}
    }
}

fn last_name_part<'a>(node: Option<&Node<'a>>) -> &'a str {
    let parts = match node {
        Some(Node::Name(name)) => name.parts.as_deref(),
        Some(Node::NameFullyQualified(name)) => name.parts.as_deref(),
        _ => return "",
    };
    match parts.unwrap_or_default().last() {
        Some(Node::NamePart(part)) => text(part.value),
        _ => "",
    }
}

/// The fully qualified names the file itself vouches for, keyed lowercased,
/// since PHP matches class names without regard to case, each with its
/// spelling.
#[derive(Default)]
struct KnownNames {
    /// The types the file declares.
    declared: HashMap<String, String>,
    /// The classes the file imports.
    imported: HashMap<String, String>,
}

fn collect_known_names(root: &Node<'_>) -> KnownNames {
    let mut names = KnownNames::default();
    let add = |names: &mut HashMap<String, String>, name: &str| {
        let name = name.strip_prefix('\\').unwrap_or(name);
        if !name.is_empty() {
            names.entry(name.to_lowercase()).or_insert_with(|| name.to_string());
        }
    };
    inspect(root, &mut |node| {
        match node {
            // an anonymous class has no resolved name and is skipped
            Node::StmtClass(_) | Node::StmtInterface(_) | Node::StmtTrait(_) | Node::StmtEnum(_) => {
                if let Some(name) = resolved_name(node) {
                    add(&mut names.declared, name);
                }
            }
            // only a plain class import counts: `use function` and `use
            // const` name something else
            Node::StmtUseList(list) if list.r#type.is_none() => {
                for use_node in list.uses.iter().flatten() {
                    if let Node::StmtUse(declaration) = use_node
                        && declaration.r#type.is_none()
                    {
                        add(
                            &mut names.imported,
                            &declaration.r#use.as_ref().map(name_text).unwrap_or_default(),
                        );
                    }
                }
            }
            Node::StmtGroupUseList(list) if list.r#type.is_none() => {
                let prefix = list.prefix.as_ref().map(name_text).unwrap_or_default();
                for use_node in list.uses.iter().flatten() {
                    if let Node::StmtUse(declaration) = use_node
                        && declaration.r#type.is_none()
                    {
                        let name = declaration.r#use.as_ref().map(name_text).unwrap_or_default();
                        add(&mut names.imported, &format!("{prefix}\\{name}"));
                    }
                }
            }
            _ => {}
        }
        true
    });
    names
}

/// The parts of a name joined back into `Foo\Bar`, without any leading
/// separator; "" for a relative name.
fn name_text(node: &Node<'_>) -> String {
    let parts = match node {
        Node::Name(name) => name.parts.as_deref(),
        Node::NameFullyQualified(name) => name.parts.as_deref(),
        _ => return String::new(),
    };
    let mut segments = std::vec::Vec::new();
    for part in parts.unwrap_or_default() {
        let Node::NamePart(part) = part else {
            return String::new();
        };
        segments.push(text(part.value));
    }
    segments.join("\\")
}

/// The `\Foo\Bar::class` node standing for a string, its leading separator
/// taking over the string's whitespace and comments.
fn class_const_fetch<'a>(arena: &'a Arena, class_name: &str, trivia: Trivia<'a>) -> Node<'a> {
    let mut parts = Vec::new_in(arena);
    for segment in class_name.split('\\') {
        parts.push(rustor_base::rule::internal::nodeutil::name_part(arena, segment, None));
    }
    let separator = tokens::with_trivia(arena, tokens::token(arena, TokenId::T_NS_SEPARATOR, "\\"), trivia);
    let class = NameFullyQualified {
        ns_separator_tkn: Some(separator),
        parts: Some(parts),
        ..Default::default()
    }
    .node(arena);
    class_constant(arena, class)
}

/// The `self::class` node standing for a string naming its enclosing class.
fn self_class_const_fetch<'a>(arena: &'a Arena, trivia: Trivia<'a>) -> Node<'a> {
    class_constant(arena, classscope::keyword(arena, "self", trivia))
}

fn class_constant<'a>(arena: &'a Arena, class: Node<'a>) -> Node<'a> {
    ExprClassConstFetch {
        class: Some(class),
        double_colon_tkn: Some(tokens::token(arena, TokenId::T_PAAMAYIM_NEKUDOTAYIM, "::")),
        r#const: Some(identifier(arena, TokenId::T_CLASS, "class")),
        ..Default::default()
    }
    .node(arena)
}

/// Maps each string inside a named class, interface or enum - its
/// attributes, constants, defaults and method bodies, closures included - to
/// its fully qualified name, leaving out nested functions and classes, where
/// self names something else or nothing. A trait is left out too: self inside
/// it is the class using it.
fn collect_enclosing_classes<'a>(root: &Node<'a>) -> HashMap<usize, &'a str> {
    let mut enclosing = HashMap::new();
    inspect(root, &mut |node| {
        if !matches!(node, Node::StmtClass(_) | Node::StmtInterface(_) | Node::StmtEnum(_)) {
            return true;
        }
        let Some(class_name) = resolved_name(node) else {
            return true;
        };
        let class_name = class_name.strip_prefix('\\').unwrap_or(class_name);
        let own = node_id(node);
        inspect(node, &mut |inner| {
            if node_id(inner) == own {
                return true;
            }
            match inner {
                Node::StmtClass(_)
                | Node::StmtInterface(_)
                | Node::StmtEnum(_)
                | Node::StmtTrait(_)
                | Node::StmtFunction(_) => false,
                Node::ScalarString(_) => {
                    enclosing.insert(node_id(inner), class_name);
                    true
                }
                _ => true,
            }
        });
        true
    });
    enclosing
}

/// The class name a string literal spells, without a leading separator:
/// `\Foo\Bar` and `Foo\Bar` name the same class, and the `::class` constant
/// only ever spells the name without one.
fn qualified_class_name(string: &ScalarString<'_>) -> Option<String> {
    let literal = literal_text(string)?;
    let literal = literal.strip_prefix('\\').unwrap_or(&literal);
    is_qualified_class_name(literal).then(|| literal.to_string())
}

/// Whether a literal opens with a class name and `::` but names no single method after it, like
/// `'App\Order::run::twice'`: a member reference Rector leaves whole.
fn is_invalid_member_reference(string: &ScalarString<'_>) -> bool {
    let Some(literal) = literal_text(string) else {
        return false;
    };
    let literal = literal.strip_prefix('\\').unwrap_or(&literal);
    literal.split_once("::").is_some_and(|(class_name, member)| {
        !is_identifier(member)
            && class_name
                .bytes()
                .next()
                .is_some_and(|first| first.is_ascii_alphabetic() || first == b'_' || first >= 0x80)
            && class_name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'\\' || byte >= 0x80)
    })
}

/// The text a single- or double-quoted literal holds, none for a
/// double-quoted one with escapes beyond `\\`.
fn literal_text(string: &ScalarString<'_>) -> Option<String> {
    if string.minus_tkn.is_some() {
        return None;
    }
    let raw = match string.string_tkn {
        Some(token) => token.bytes(),
        None => string.value.unwrap_or_default(),
    };
    let raw = std::str::from_utf8(raw).ok()?;
    let bytes = raw.as_bytes();
    if bytes.len() < 2 || bytes[0] != bytes[bytes.len() - 1] {
        return None;
    }
    let body = &raw[1..raw.len() - 1];
    match bytes[0] {
        b'\'' => Some(unescape_single_quoted(body)),
        b'"' => unescape_double_quoted(body),
        _ => None,
    }
}

/// Resolves the two escapes a single-quoted string has. Any other backslash
/// stands for itself, exactly as PHP reads it.
fn unescape_single_quoted(body: &str) -> String {
    let bytes = body.as_bytes();
    let mut result = std::vec::Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\\' && index + 1 < bytes.len() && matches!(bytes[index + 1], b'\\' | b'\'') {
            result.push(bytes[index + 1]);
            index += 2;
            continue;
        }
        result.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&result).into_owned()
}

/// Resolves `\\`, keeps a backslash before a label that starts no escape, as
/// in `"App\Order"`, and rejects every other escape. A name spelled with `\n`
/// or `\x5c` may still denote a class, but reading those back correctly is not
/// worth the risk of reading one of them wrong.
fn unescape_double_quoted(body: &str) -> Option<String> {
    let bytes = body.as_bytes();
    let mut result = std::vec::Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'\\' {
            result.push(bytes[index]);
            index += 1;
            continue;
        }
        match bytes.get(index + 1) {
            Some(b'\\') => index += 2,
            Some(&next)
                if (next.is_ascii_alphabetic() || next == b'_' || next >= 0x80) && !b"ntrvefxu".contains(&next) =>
            {
                index += 1;
            }
            _ => return None,
        }
        result.push(b'\\');
    }
    Some(String::from_utf8_lossy(&result).into_owned())
}

/// Whether text, carrying no leading separator, is a namespace-qualified
/// class name.
fn is_qualified_class_name(text: &str) -> bool {
    text.contains('\\') && text.split('\\').all(is_identifier)
}

/// Whether a segment is a PHP label: a letter, underscore or high byte, then
/// any number of those or digits.
fn is_identifier(segment: &str) -> bool {
    !segment.is_empty()
        && segment.bytes().enumerate().all(|(index, character)| {
            character.is_ascii_alphabetic()
                || character == b'_'
                || character >= 0x80
                || (index > 0 && character.is_ascii_digit())
        })
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::sync::Arc;

    use php_parser::ast::Node;
    use php_parser::version::Version;
    use php_parser::visitor::nsresolver::resolved_name;

    use super::{ClassStringToClassConstant, EnumLookup};
    use rustor_base::classresolver::Registry;
    use rustor_base::classsignature::Collector;
    use rustor_base::rule::internal::nodewalk::inspect;
    use rustor_base::testing::{apply_and_print, assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        assert_rule(&ClassStringToClassConstant::default(), source, expected);
    }

    #[test]
    fn rewrites_a_name_imported_by_use() {
        check(
            "<?php use App\\Order; $class = 'App\\Order';",
            "<?php use App\\Order; $class = \\App\\Order::class;",
        );
    }

    #[test]
    fn keeps_configured_classes() {
        let mut rule = ClassStringToClassConstant::default();
        rule.configure(r#"["App\\Order", "Legacy\\*"]"#).expect("configuration");
        assert_rule(
            &rule,
            "<?php use App\\{Order, Item}; use Legacy\\Old; return ['App\\Order', 'App\\Order::run', 'Legacy\\Old', 'App\\Item'];",
            "<?php use App\\{Order, Item}; use Legacy\\Old; return ['App\\Order', 'App\\Order::run', 'Legacy\\Old', \\App\\Item::class];",
        );
    }

    #[test]
    fn rewrites_a_name_imported_under_an_alias() {
        check(
            "<?php use App\\Order as Purchase; $class = 'App\\Order';",
            "<?php use App\\Order as Purchase; $class = \\App\\Order::class;",
        );
    }

    #[test]
    fn rewrites_a_name_imported_by_a_grouped_use() {
        check(
            "<?php use App\\{Order, Basket}; $class = 'App\\Basket';",
            "<?php use App\\{Order, Basket}; $class = \\App\\Basket::class;",
        );
    }

    #[test]
    fn rewrites_a_class_declared_in_the_same_namespace() {
        check(
            "<?php namespace App; class Order {} $class = 'App\\Order';",
            "<?php namespace App; class Order {} $class = \\App\\Order::class;",
        );
    }

    #[test]
    fn rewrites_an_interface_declared_in_the_file() {
        check(
            "<?php namespace App; interface Payable {} $class = 'App\\Payable';",
            "<?php namespace App; interface Payable {} $class = \\App\\Payable::class;",
        );
    }

    #[test]
    fn rewrites_a_method_reference_to_the_enclosing_class() {
        check(
            "<?php namespace App; class Order { function run() { return 'App\\Order::index'; } }",
            "<?php namespace App; class Order { function run() { return self::class . '::index'; } }",
        );
    }

    #[test]
    fn spells_the_enclosing_class_as_self() {
        check(
            "<?php namespace App; #[Tag('App\\Order')] class Order { const NAME = 'App\\Order'; function run($value = 'App\\Order') { return '\\App\\Order'; } }",
            "<?php namespace App; #[Tag(self::class)] class Order { const NAME = self::class; function run($value = self::class) { return self::class; } }",
        );
    }

    #[test]
    fn keeps_the_trait_name_inside_the_trait() {
        check(
            "<?php namespace App; trait Loggable { function run() { return 'App\\Loggable'; } }",
            "<?php namespace App; trait Loggable { function run() { return \\App\\Loggable::class; } }",
        );
    }

    #[test]
    fn rewrites_a_method_prefix_left_of_a_concatenation() {
        check(
            "<?php namespace App; class Order { function run($name) { return 'App\\Order::' . $name; } }",
            "<?php namespace App; class Order { function run($name) { return self::class . '::' . $name; } }",
        );
    }

    #[test]
    fn rewrites_a_method_reference_inside_an_arrow_function() {
        check(
            "<?php namespace App; class Order { function run() { return fn () => 'App\\Order::index'; } }",
            "<?php namespace App; class Order { function run() { return fn () => self::class . '::index'; } }",
        );
    }

    #[test]
    fn rewrites_a_method_reference_to_another_known_class() {
        check(
            "<?php namespace App; use App\\Basket; class Order { function run($name) { return ['App\\Basket::index', 'App\\Basket::' . $name]; } }",
            "<?php namespace App; use App\\Basket; class Order { function run($name) { return [\\App\\Basket::class . '::index', \\App\\Basket::class . '::' . $name]; } }",
        );
    }

    #[test]
    fn leaves_a_member_reference_it_cannot_rewrite() {
        let source = "<?php namespace App; class Order { function run($name) { return ['App\\Order::', 'App\\Order::run::twice', 'App\\Order::$property', 'App\\Order::run::' . $name, $name . 'App\\Order::']; } }";
        check(source, source);
    }

    #[test]
    fn spells_the_outer_class_in_full_inside_an_anonymous_class() {
        check(
            "<?php namespace App; class Order { function run() { return new class { function run() { return 'App\\Order::index'; } }; } }",
            "<?php namespace App; class Order { function run() { return new class { function run() { return \\App\\Order::class . '::index'; } }; } }",
        );
    }

    #[test]
    fn leaves_a_method_reference_to_an_unknown_class() {
        let source = "<?php namespace App; class Order { function run() { return 'Vendor\\Basket::index'; } }";
        check(source, source);
    }

    #[test]
    fn cuts_a_method_reference_compared_with_another_operator() {
        check(
            "<?php namespace App; class Order { function run($name) { return 'App\\Order::index' === $name; } }",
            "<?php namespace App; class Order { function run($name) { return self::class . '::index' === $name; } }",
        );
    }

    #[test]
    fn cuts_a_class_out_of_an_expected_exception_message() {
        check(
            r#"<?php use App\Crud; class CrudTest { function test() { $this->expectExceptionMessage('The "App\\Crud::setFormat()" method fails.'); } }"#,
            r#"<?php use App\Crud; class CrudTest { function test() { $this->expectExceptionMessage('The "' . \App\Crud::class . '::setFormat()" method fails.'); } }"#,
        );
    }

    #[test]
    fn cuts_every_known_class_out_of_a_deprecation_message() {
        check(
            r#"<?php use App\Resolver; use App\Filter; class FilterTest { function test() { $this->expectUserDeprecationMessage('Not passing "App\\Resolver" to "App\\Filter::__construct()" is deprecated.'); } }"#,
            r#"<?php use App\Resolver; use App\Filter; class FilterTest { function test() { $this->expectUserDeprecationMessage('Not passing "' . \App\Resolver::class . '" to "' . \App\Filter::class . '::__construct()" is deprecated.'); } }"#,
        );
    }

    #[test]
    fn cuts_a_class_at_the_edges_of_a_message() {
        check(
            r#"<?php use App\Order; class OrderTest { function test() { self::expectExceptionMessage('App\Order fails in App\Order'); } }"#,
            r#"<?php use App\Order; class OrderTest { function test() { self::expectExceptionMessage(\App\Order::class . ' fails in ' . \App\Order::class); } }"#,
        );
    }

    #[test]
    fn keeps_a_separator_before_the_class_in_the_literal() {
        check(
            r#"<?php use App\Order; class OrderTest { function test() { $this->expectExceptionMessage('Class "\App\Order" fails'); } }"#,
            r#"<?php use App\Order; class OrderTest { function test() { $this->expectExceptionMessage('Class "\\' . \App\Order::class . '" fails'); } }"#,
        );
    }

    #[test]
    fn cuts_a_class_out_of_a_double_quoted_message() {
        check(
            r#"<?php use App\Order; class OrderTest { function test() { $this->expectExceptionMessage("Class 'App\\Order' fails"); } }"#,
            r#"<?php use App\Order; class OrderTest { function test() { $this->expectExceptionMessage('Class \'' . \App\Order::class . '\' fails'); } }"#,
        );
    }

    #[test]
    fn prints_the_cut_parts_single_quoted() {
        check(
            r#"<?php use App\Order; echo "In App\\Order"; echo 'a\\b App\Order c\d';"#,
            r#"<?php use App\Order; echo 'In ' . \App\Order::class; echo 'a\b ' . \App\Order::class . ' c\d';"#,
        );
    }

    #[test]
    fn cuts_classes_out_of_test_with_values() {
        check(
            r#"<?php use App\Order; use PHPUnit\Framework\Attributes\TestWith; class OrderTest { #[TestWith(['x', 'App\Order fails'])] function test($value, $message) {} }"#,
            r#"<?php use App\Order; use PHPUnit\Framework\Attributes\TestWith; class OrderTest { #[TestWith(['x', \App\Order::class . ' fails'])] function test($value, $message) {} }"#,
        );
    }

    #[test]
    fn cuts_classes_out_of_data_provider_values() {
        check(
            r#"<?php use App\Order; use PHPUnit\Framework\Attributes\DataProvider; class OrderTest { #[DataProvider('provide')] function test($message) {} static function provide() { yield ['App\Order fails']; return ['first' => ['Is App\Order']]; } }"#,
            r#"<?php use App\Order; use PHPUnit\Framework\Attributes\DataProvider; class OrderTest { #[DataProvider('provide')] function test($message) {} static function provide() { yield [\App\Order::class . ' fails']; return ['first' => ['Is ' . \App\Order::class]]; } }"#,
        );
    }

    #[test]
    fn cuts_the_enclosing_class_as_self() {
        check(
            r#"<?php namespace App; class Order { function test() { $this->expectExceptionMessage('App\Order fails'); } }"#,
            r#"<?php namespace App; class Order { function test() { $this->expectExceptionMessage(self::class . ' fails'); } }"#,
        );
    }

    #[test]
    fn cuts_classes_out_of_any_string() {
        check(
            r#"<?php use App\Order; class Logger { const NOTE = 'Uses App\Order'; function log($logger, $message) { $logger->info('App\Order fails'); $text = 'Is App\Order'; echo 'In App\Order'; if ($message === 'App\Order fails') {} return ['App\Order fails']; } }"#,
            r#"<?php use App\Order; class Logger { const NOTE = 'Uses ' . \App\Order::class; function log($logger, $message) { $logger->info(\App\Order::class . ' fails'); $text = 'Is ' . \App\Order::class; echo 'In ' . \App\Order::class; if ($message === \App\Order::class . ' fails') {} return [\App\Order::class . ' fails']; } }"#,
        );
    }

    #[test]
    fn keeps_a_cut_literal_right_of_a_concatenation_in_parentheses() {
        check(
            r"<?php use App\Order; $a = $x . ' is App\Order here' . $x; $b = ' is App\Order here' . $x; $c = $x . 'App\Order::index'; $d = $x . 'App\Order';",
            r"<?php use App\Order; $a = $x . (' is ' . \App\Order::class . ' here') . $x; $b = ' is ' . \App\Order::class . ' here' . $x; $c = $x . (\App\Order::class . '::index'); $d = $x . \App\Order::class;",
        );
    }

    #[test]
    fn leaves_unknown_classes_patterns_and_tight_operators() {
        let source = r#"<?php use App\Order; class OrderTest { function test($count) { $this->expectExceptionMessageMatches('#App\\\\Order#'); $this->expectExceptionMessage('Unknown App\Basket fails'); $first = 'App\Order fails'[0]; $sum = $count + 'App\Order fails'; } }"#;
        check(source, source);
    }

    #[test]
    fn leaves_namespaces_longer_names_and_other_escapes() {
        let source = r#"<?php use App\Order; class OrderTest { function test() { $this->expectExceptionMessage('In App\Order\ or App\OrderLine or My\App\Order'); $this->expectExceptionMessage("App\\Order\n"); $this->expectExceptionMessage("App\\Order {$x}"); } }"#;
        check(source, source);
    }

    #[test]
    fn rewrites_a_double_quoted_name() {
        check(
            "<?php use App\\Order; $class = \"App\\\\Order\";",
            "<?php use App\\Order; $class = \\App\\Order::class;",
        );
    }

    #[test]
    fn rewrites_a_double_quoted_name_with_single_separators() {
        check(
            r#"<?php use App\Tests\Order; $class = "App\Tests\Order";"#,
            r#"<?php use App\Tests\Order; $class = \App\Tests\Order::class;"#,
        );
    }

    #[test]
    fn leaves_a_double_quoted_name_with_an_escape() {
        let source = r#"<?php use App\tests\Order; $class = "App\tests\Order";"#;
        check(source, source);
    }

    #[test]
    fn rewrites_inside_an_array_literal() {
        check(
            "<?php use App\\Order; $map = ['order' => 'App\\Order'];",
            "<?php use App\\Order; $map = ['order' => \\App\\Order::class];",
        );
    }

    #[test]
    fn rewrites_an_argument() {
        check(
            "<?php use App\\Order; $container->get('App\\Order');",
            "<?php use App\\Order; $container->get(\\App\\Order::class);",
        );
    }

    #[test]
    fn keeps_a_name_spelled_in_another_case_than_imported() {
        let source = "<?php use App\\Order; $class = 'app\\order';";
        check(source, source);
    }

    #[test]
    fn leaves_an_unqualified_name() {
        let source = "<?php class Order {} $class = 'Order';";
        check(source, source);
    }

    #[test]
    fn leaves_a_name_the_file_knows_nothing_about() {
        let source = "<?php $class = 'App\\Order';";
        check(source, source);
    }

    #[test]
    fn rewrites_a_name_written_with_a_leading_separator() {
        check(
            "<?php use App\\Order; $class = '\\App\\Order';",
            "<?php use App\\Order; $class = \\App\\Order::class;",
        );
    }

    #[test]
    fn rewrites_a_double_quoted_name_with_a_leading_separator() {
        check(
            "<?php use App\\Order; $class = \"\\\\App\\\\Order\";",
            "<?php use App\\Order; $class = \\App\\Order::class;",
        );
    }

    #[test]
    fn leaves_a_function_import() {
        let source = "<?php use function App\\order; $name = 'App\\order';";
        check(source, source);
    }

    #[test]
    fn leaves_a_double_quoted_string_holding_another_escape() {
        let source = "<?php use App\\Order; $text = \"App\\\\Order\\n\";";
        check(source, source);
    }

    #[test]
    fn cuts_a_class_out_of_a_string_that_is_not_a_name() {
        check(
            "<?php use App\\Order; $path = 'App\\Order file';",
            "<?php use App\\Order; $path = \\App\\Order::class . ' file';",
        );
    }

    #[test]
    fn leaves_an_is_a_argument_as_rector_does() {
        let source = "<?php use App\\Order; $isOrder = is_a($value, 'App\\Order', true);";
        check(source, source);
    }

    /// MahoCommerce/maho `Mage/Core/Model/Config/Data.php`: the translation is found by the whole text.
    #[test]
    fn leaves_a_translated_text() {
        let source = r#"<?php use App\Order; __('Not an App\Order'); $this->__('Not an "\App\Order".'); $this?->__('App\Order'); Mage::helper('core')->__('Not ' . ('an ' . 'App\Order::run')); Helper::__('App\Order::' . $name);"#;
        check(source, source);
    }

    #[test]
    fn cuts_a_class_out_of_a_value_put_into_a_translated_text() {
        check(
            r#"<?php use App\Order; $this->__('Missing %s', 'the App\Order', $this->get('App\Order'));"#,
            r#"<?php use App\Order; $this->__('Missing %s', 'the ' . \App\Order::class, $this->get(\App\Order::class));"#,
        );
    }

    #[test]
    fn leaves_the_use_statement_itself() {
        let source = "<?php use App\\Order;";
        check(source, source);
    }

    #[test]
    fn rewrites_with_registry() {
        let mut registry = Registry::new();
        with_root("<?php namespace App; class Order {}", |_, root| registry.collect(root));
        let rule = ClassStringToClassConstant::with_registry(Some(Version::new(8, 0)), Arc::new(registry));
        assert_rule(
            &rule,
            "<?php $class = 'App\\Order';",
            "<?php $class = \\App\\Order::class;",
        );
    }

    #[test]
    fn keeps_a_class_name_written_in_another_case() {
        let mut registry = Registry::new();
        with_root("<?php namespace App; class Order {}", |_, root| registry.collect(root));
        let rule = ClassStringToClassConstant::with_registry(Some(Version::new(8, 0)), Arc::new(registry));
        let source = "<?php return ['App\\order', 'App\\ORDER::run', 'Unknown App\\order'];";
        assert_rule(&rule, source, source);
        check(
            "<?php namespace App; class Order {} return ['App\\order', 'App\\Order'];",
            "<?php namespace App; class Order {} return ['App\\order', \\App\\Order::class];",
        );
    }

    #[test]
    fn rewrites_a_class_only_the_signatures_know_as_a_vendor_one() {
        let mut signatures = Collector::new();
        with_root("<?php namespace Vendor\\Queue; class Job {}", |_, root| {
            signatures.collect(root)
        });
        let mut registry = Registry::new();
        registry.set_signatures(Arc::new(signatures));
        let rule = ClassStringToClassConstant::with_registry(Some(Version::new(8, 2)), Arc::new(registry));
        assert_rule(
            &rule,
            r#"<?php return ['O:16:"Vendor\\Queue\\Job', 'Vendor\Queue\job', 'Vendor\Queue\Missing'];"#,
            r#"<?php return ['O:16:"' . \Vendor\Queue\Job::class, 'Vendor\Queue\job', 'Vendor\Queue\Missing'];"#,
        );
    }

    /// craftcms/cms `src/translations/el/app.php`: the key names the class with single separators, the value with
    /// doubled ones, `\\craft\\services\\Images`, which is no class name and stays as written.
    #[test]
    fn keeps_a_name_with_doubled_separators_in_the_value() {
        let mut registry = Registry::new();
        with_root("<?php namespace craft\\services; class Images {}", |_, root| {
            registry.collect(root)
        });
        let rule = ClassStringToClassConstant::with_registry(Some(Version::new(8, 2)), Arc::new(registry));
        assert_rule(
            &rule,
            r"<?php return ['See \\craft\\services\\Images::loadImage()' => 'Δείτε \\\\craft\\\\services\\\\Images::loadImage()'];",
            r"<?php return ['See \\' . \craft\services\Images::class . '::loadImage()' => 'Δείτε \\\\craft\\\\services\\\\Images::loadImage()'];",
        );
    }

    #[test]
    fn keeps_a_double_quoted_name_with_doubled_separators() {
        let mut registry = Registry::new();
        with_root("<?php namespace craft\\services; class Images {}", |_, root| {
            registry.collect(root)
        });
        let rule = ClassStringToClassConstant::with_registry(Some(Version::new(8, 2)), Arc::new(registry));
        let source = r#"<?php return "See \\\\craft\\\\services\\\\Images::loadImage()";"#;
        assert_rule(&rule, source, source);
    }

    /// Stands in for the downgrade package's enum collector: the enums a file
    /// declares, by fully qualified name.
    struct DeclaredEnums(HashSet<String>);

    impl EnumLookup for DeclaredEnums {
        fn declared_name(&self, class_name: &str) -> Option<String> {
            let class_name = class_name.strip_prefix('\\').unwrap_or(class_name);
            self.0
                .iter()
                .find(|name| name.eq_ignore_ascii_case(class_name))
                .cloned()
        }
    }

    #[test]
    fn rewrites_with_enums() {
        let mut enums = HashSet::new();
        with_root("<?php namespace App; enum Status {}", |_, root| {
            inspect(root, &mut |node| {
                if let Node::StmtEnum(_) = node
                    && let Some(name) = resolved_name(node)
                {
                    enums.insert(name.strip_prefix('\\').unwrap_or(name).to_string());
                }
                true
            });
        });
        let rule = ClassStringToClassConstant::with_registry_and_enums(
            Some(Version::new(8, 0)),
            Arc::new(Registry::new()),
            Arc::new(DeclaredEnums(enums)),
        );
        assert_rule(
            &rule,
            "<?php $class = 'App\\Status';",
            "<?php $class = \\App\\Status::class;",
        );
    }

    #[test]
    fn skips_before_php_55() {
        let source = "<?php use App\\Order; $class = 'App\\Order';";
        let rule = ClassStringToClassConstant::new(Some(Version::new(5, 4)));
        assert_eq!(apply_and_print(&rule, source), source);
    }
}
