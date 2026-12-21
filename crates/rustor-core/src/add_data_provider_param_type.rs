//! Types the untyped parameters of a PHPUnit test method from the rows its
//! data providers yield: when every row passes a value of one type at that
//! position, the parameter takes that type, nullable when some rows pass null.
//! Providers are linked by a `@dataProvider` tag or a `#[DataProvider]`
//! attribute and must be methods of the same class returning or yielding array
//! literals only, or yielding the value of a foreach over a local array of
//! array literals. Requires PHP 7.0+, 7.1+ for a nullable type and 8.0+ for a
//! union.
//!
//! Unlike Rector, the test class must extend PHPUnit's TestCase directly and
//! have no subclass.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Attribute, ExprArray, Node, Parameter, StmtClass, StmtClassMethod, StmtForeach, StmtReturn};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{doc_comment, method_leading_token};
use rustor_base::rule::internal::methodparam;
use rustor_base::rule::internal::methodreturn::{body_write_count, type_text};
use rustor_base::rule::internal::nativefunction::method_return_type;
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::variablescope::has_hidden_access;

const TEST_CASE_NAME: &str = "phpunit\\framework\\testcase";
const DATA_PROVIDER_NAME: &str = "phpunit\\framework\\attributes\\dataprovider";
const DATA_PROVIDER_EXTERNAL_NAME: &str = "phpunit\\framework\\attributes\\dataproviderexternal";

/// How far a value is traced through locals.
const MAX_DEPTH: usize = 8;

/// Types test method parameters from the rows of their data providers.
#[derive(Default)]
pub struct AddDataProviderParamType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl AddDataProviderParamType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddDataProviderParamType {
            php_version,
            class_registry: None,
        }
    }

    /// Reads subclasses from the registry, so a subclass declared in another
    /// file holds the test class back.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        AddDataProviderParamType {
            php_version,
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for AddDataProviderParamType {
    fn name(&self) -> &'static str {
        "add-data-provider-param-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["dataprovider"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let allows = |major, minor| {
            self.php_version
                .is_none_or(|version| !version.less(&Version::new(major, minor)))
        };
        if !allows(7, 0) {
            return false;
        }
        let local;
        let class_registry = match &self.class_registry {
            Some(class_registry) => class_registry.as_ref(),
            None => {
                let mut registry = Registry::new();
                registry.collect(root);
                local = registry;
                &local
            }
        };
        let typer = TestTyper {
            class_registry,
            nullable_allowed: allows(7, 1),
            union_allowed: allows(8, 0),
        };

        let mut decisions = HashMap::new();
        inspect(root, &mut |node| {
            if let Node::StmtClass(class) = node {
                typer.type_class(class, &mut decisions);
            }
            true
        });
        if decisions.is_empty() {
            return false;
        }

        inspect_mut(root, &mut |node| {
            if let Node::Parameter(parameter) = node
                && let Some(type_name) = decisions.get(&(std::ptr::from_ref::<Parameter<'a>>(parameter) as usize))
            {
                methodparam::add_type(context.arena, parameter, type_name);
            }
            true
        });
        true
    }
}

/// Parameter address -> the type to declare.
type Decisions = HashMap<usize, String>;

struct TestTyper<'r> {
    class_registry: &'r Registry,
    nullable_allowed: bool,
    union_allowed: bool,
}

impl TestTyper<'_> {
    fn type_class(&self, class: &StmtClass<'_>, decisions: &mut Decisions) {
        if class.name.is_none() || is_abstract(class) {
            return;
        }
        let Some(extends) = &class.extends else {
            return;
        };
        let parent = resolved_name(extends).unwrap_or_default();
        if !parent
            .strip_prefix('\\')
            .unwrap_or(parent)
            .eq_ignore_ascii_case(TEST_CASE_NAME)
        {
            return;
        }
        let Some(class_fqn) = attributes_resolved_name(&class.attributes) else {
            return;
        };
        if self.class_registry.is_extended(class_fqn) {
            return;
        }

        let mut methods = HashMap::new();
        for statement in class.stmts.iter().flatten() {
            if let Node::StmtClassMethod(method) = statement
                && let Some(name) = identifier_name(method.name.as_ref())
            {
                methods.insert(name.to_lowercase(), &**method);
            }
        }

        for method in methods.values() {
            if has_modifier(method, "private")
                || has_modifier(method, "protected")
                || method.params.as_deref().unwrap_or_default().is_empty()
            {
                continue;
            }
            let Some(provider_names) = provider_names(method) else {
                continue;
            };
            if provider_names.is_empty() {
                continue;
            }

            let mut rows = Vec::new();
            for provider_name in &provider_names {
                let provider = methods.get(&provider_name.to_lowercase());
                let provider_rows = provider
                    .filter(|provider| provider.params.as_deref().unwrap_or_default().is_empty())
                    .and_then(|provider| provider.stmt.as_ref())
                    .and_then(rows_of);
                match provider_rows {
                    Some(provider_rows) => rows.extend(provider_rows),
                    None => {
                        rows.clear();
                        break;
                    }
                }
            }
            if rows.is_empty() {
                continue;
            }
            self.type_parameters(method, &rows, decisions);
        }
    }

    /// Types each untyped parameter whose position every row fills with a value
    /// of a known type: one type, nullable when some rows pass null, or from PHP
    /// 8.0 a union of the types in order of appearance.
    fn type_parameters(&self, method: &StmtClassMethod<'_>, rows: &[Row<'_, '_>], decisions: &mut Decisions) {
        for (index, parameter) in method.params.iter().flatten().enumerate() {
            let Node::Parameter(parameter) = parameter else {
                continue;
            };
            if !methodparam::is_typeable(parameter) {
                continue;
            }

            let mut members: Vec<String> = Vec::new();
            let mut seen = HashSet::new();
            let mut nullable = false;
            for row in rows {
                let Some(value_types) = row.value_types(index) else {
                    members.clear();
                    break;
                };
                for value_type in value_types {
                    if value_type == "null" {
                        nullable = true;
                        continue;
                    }
                    if seen.insert(value_type.to_lowercase()) {
                        members.push(value_type);
                    }
                }
            }
            if members.is_empty() {
                continue;
            }
            let mut type_name = members[0].clone();
            if members.len() > 1 {
                if !self.union_allowed {
                    continue;
                }
                type_name = members.join("|");
                if nullable {
                    type_name.push_str("|null");
                }
            } else if nullable {
                if !self.nullable_allowed {
                    continue;
                }
                type_name = format!("?{type_name}");
            }
            decisions.insert(std::ptr::from_ref(&**parameter) as usize, type_name);
        }
    }
}

fn is_abstract(class: &StmtClass<'_>) -> bool {
    class.modifiers.iter().flatten().any(|modifier| {
        matches!(modifier, Node::Identifier(identifier) if text(identifier.value).eq_ignore_ascii_case("abstract"))
    })
}

/// The providers of a test method, read from its `@dataProvider` tags and
/// `#[DataProvider]` attributes. None when any provider lives in another class.
fn provider_names(method: &StmtClassMethod<'_>) -> Option<Vec<String>> {
    let mut names = Vec::new();
    let leading = method_leading_token(method);
    // below PHP 8.0 an attribute parses as a `#` comment, yet PHPUnit on a newer
    // runtime still reads it; only a fully qualified one naming a single provider
    // is read from the comment text
    if let Some(leading) = leading {
        for trivia in leading.free_floating.unwrap_or_default() {
            let comment = text(trivia.value);
            if !comment.starts_with("#[") || !comment.to_lowercase().contains("dataprovider") {
                continue;
            }
            names.push(comment_attribute_provider(comment)?.to_string());
        }
    }
    if let Some((_, comment)) = doc_comment(leading) {
        for tag_value in data_provider_tag_values(comment) {
            let value = tag_value.strip_suffix("*/").unwrap_or(tag_value);
            names.push(provider_name(value)?.to_string());
        }
    }

    for group in method.attr_groups.iter().flatten() {
        let Node::AttributeGroup(group) = group else {
            return None;
        };
        for attribute in group.attrs.iter().flatten() {
            let Node::Attribute(attribute) = attribute else {
                return None;
            };
            match attribute_name(attribute.name.as_ref()?)?.as_str() {
                DATA_PROVIDER_EXTERNAL_NAME => return None,
                DATA_PROVIDER_NAME => names.push(attribute_provider_name(attribute)?),
                _ => {}
            }
        }
    }
    Some(names)
}

/// The values `@dataProvider\s+(\S+)` captures across the comment.
fn data_provider_tag_values(comment: &str) -> Vec<&str> {
    const TAG: &str = "@dataProvider";
    let mut values = Vec::new();
    let mut rest = comment;
    while let Some(index) = rest.find(TAG) {
        let after = &rest[index + TAG.len()..];
        let value_start = after.trim_start_matches(is_space);
        if value_start.len() == after.len() || value_start.is_empty() {
            rest = &rest[index + 1..];
            continue;
        }
        let end = value_start.find(is_space).unwrap_or(value_start.len());
        values.push(&value_start[..end]);
        rest = &value_start[end..];
    }
    values
}

/// Go's `\s`: tab, newline, form feed, carriage return and space.
fn is_space(character: char) -> bool {
    matches!(character, '\t' | '\n' | '\x0C' | '\r' | ' ')
}

/// The provider of `#[\PHPUnit\Framework\Attributes\DataProvider('name')]` kept
/// as a comment text.
fn comment_attribute_provider(comment: &str) -> Option<&str> {
    let rest = comment.strip_prefix("#[")?.trim_start_matches(is_space);
    let rest = rest.strip_prefix("\\PHPUnit\\Framework\\Attributes\\DataProvider(")?;
    let rest = rest.trim_start_matches(is_space).strip_prefix('\'')?;
    let end = rest.find('\'')?;
    let (name, rest) = (&rest[..end], &rest[end + 1..]);
    if !is_identifier(name) {
        return None;
    }
    let rest = rest.trim_start_matches(is_space).strip_prefix(')')?;
    let rest = rest.trim_start_matches(is_space).strip_prefix(']')?;
    rest.trim_start_matches(is_space).is_empty().then_some(name)
}

/// The name of `^([A-Za-z_][A-Za-z0-9_]*)(\(\))?$`.
fn provider_name(value: &str) -> Option<&str> {
    let name = value.strip_suffix("()").unwrap_or(value);
    is_identifier(name).then_some(name)
}

fn is_identifier(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// The lowercased fully qualified name of an attribute. None for a name that
/// does not resolve yet may be a data provider one.
fn attribute_name(name: &Node<'_>) -> Option<String> {
    if let Some(resolved) = resolved_name(name) {
        return Some(resolved.strip_prefix('\\').unwrap_or(resolved).to_lowercase());
    }
    let written = type_text(name)?;
    if matches!(name, Node::NameFullyQualified(_)) {
        return Some(written.strip_prefix('\\').unwrap_or(&written).to_lowercase());
    }
    (!written.to_lowercase().contains("dataprovider")).then(String::new)
}

fn attribute_provider_name(attribute: &Attribute<'_>) -> Option<String> {
    let [Node::Argument(argument)] = attribute.args.as_deref().unwrap_or_default() else {
        return None;
    };
    if argument.variadic_tkn.is_some() || argument.name.is_some() {
        return None;
    }
    let Some(Node::ScalarString(literal)) = &argument.expr else {
        return None;
    };
    let value = text(literal.value);
    if value.len() < 2 {
        return None;
    }
    let name = &value[1..value.len() - 1];
    provider_name(name)?;
    Some(name.to_string())
}

/// One data set a provider hands out.
struct Row<'t, 'a> {
    items: &'t [Node<'a>],
    provider: std::rc::Rc<Provider<'t, 'a>>,
}

impl Row<'_, '_> {
    /// The types of the value a row passes at a position, "null" for null. A
    /// keyed row binds by name and a spread hides positions, so neither is read.
    fn value_types(&self, index: usize) -> Option<Vec<String>> {
        for item in self.items {
            let Node::ExprArrayItem(item) = item else {
                return None;
            };
            if item.key.is_some() || item.ellipsis_tkn.is_some() || item.ampersand_tkn.is_some() {
                return None;
            }
        }
        let Some(Node::ExprArrayItem(item)) = self.items.get(index) else {
            return None;
        };
        self.provider.value_types(item.val.as_ref()?, 0)
    }
}

/// The rows a provider body hands out: every item of a returned array literal,
/// every yielded array literal, or every row a yielded foreach value iterates.
/// None when any return or yield hands out something else, or a generator also
/// returns a value.
fn rows_of<'t, 'a>(body: &'t Node<'a>) -> Option<Vec<Row<'t, 'a>>> {
    let provider = std::rc::Rc::new(Provider::new(body));
    let mut rows = Vec::new();
    let mut returned: Vec<&'t StmtReturn<'a>> = Vec::new();
    let mut yields = false;
    let mut ok = true;
    let row = |items| Row {
        items: filled_items(items),
        provider: std::rc::Rc::clone(&provider),
    };
    inspect(body, &mut |node| {
        if !ok {
            return false;
        }
        match node {
            Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => {
                return false;
            }
            Node::ExprYieldFrom(_) => ok = false,
            Node::ExprYield(current) => {
                yields = true;
                if let Some(bound) = current.val.as_ref().and_then(|value| provider.bound_rows(value)) {
                    rows.extend(
                        bound
                            .iter()
                            .map(|array| row(array.items.as_deref().unwrap_or_default())),
                    );
                    return true;
                }
                let Some(Node::ExprArray(yielded)) = &current.val else {
                    ok = false;
                    return false;
                };
                rows.push(row(yielded.items.as_deref().unwrap_or_default()));
            }
            Node::StmtReturn(current) => {
                if !matches!(current.expr, Some(Node::ExprArray(_))) {
                    ok = false;
                    return false;
                }
                returned.push(current);
            }
            _ => {}
        }
        true
    });
    if !ok || (yields && !returned.is_empty()) {
        return None;
    }

    for current in returned {
        let Some(Node::ExprArray(array)) = &current.expr else {
            return None;
        };
        for item in filled_items(array.items.as_deref().unwrap_or_default()) {
            let Node::ExprArrayItem(item) = item else {
                return None;
            };
            if item.ellipsis_tkn.is_some() || item.ampersand_tkn.is_some() {
                return None;
            }
            let Some(Node::ExprArray(returned_row)) = &item.val else {
                return None;
            };
            rows.push(row(returned_row.items.as_deref().unwrap_or_default()));
        }
    }
    (!rows.is_empty()).then_some(rows)
}

/// Drops the empty item a trailing comma leaves.
fn filled_items<'t, 'a>(items: &'t [Node<'a>]) -> &'t [Node<'a>] {
    match items.split_last() {
        Some((Node::ExprArrayItem(item), rest)) if item.val.is_none() => rest,
        _ => items,
    }
}

/// A foreach value and the array literals it takes in turn.
struct Binding<'t, 'a> {
    foreach: &'t StmtForeach<'a>,
    rows: Vec<&'t ExprArray<'a>>,
}

/// A data provider body: its locals assigned once by a top-level statement, and
/// the foreach values iterating a local array of array literals.
#[derive(Default)]
struct Provider<'t, 'a> {
    assigned: HashMap<&'t str, &'t Node<'a>>,
    bindings: HashMap<&'t str, Binding<'t, 'a>>,
}

impl<'t, 'a> Provider<'t, 'a> {
    fn new(body: &'t Node<'a>) -> Self {
        let mut current = Provider::default();
        let Node::StmtStmtList(list) = body else {
            return current;
        };
        if has_hidden_access(body) {
            return current;
        }
        for statement in list.stmts.iter().flatten() {
            let Node::StmtExpression(expression) = statement else {
                continue;
            };
            let Some(Node::ExprAssign(assign)) = &expression.expr else {
                continue;
            };
            let Some(Node::ExprVariable(variable)) = &assign.var else {
                continue;
            };
            if let Some(name) = identifier_name(variable.name.as_ref())
                && body_write_count(body, name) == 1
                && !is_passed(body, name)
                && let Some(value) = &assign.expr
            {
                current.assigned.insert(name, value);
            }
        }

        let mut bindings = HashMap::new();
        inspect(body, &mut |node| {
            if let Node::StmtForeach(foreach) = node
                && let Some((name, binding)) = current.binding(body, foreach)
            {
                bindings.insert(name, binding);
            }
            true
        });
        current.bindings = bindings;
        current
    }

    fn binding(&self, body: &Node<'_>, foreach: &'t StmtForeach<'a>) -> Option<(&'t str, Binding<'t, 'a>)> {
        if foreach.key.is_some() || foreach.ampersand_tkn.is_some() {
            return None;
        }
        let Some(Node::ExprVariable(iterated)) = &foreach.expr else {
            return None;
        };
        let iterated_name = identifier_name(iterated.name.as_ref())?;
        let Some(Node::ExprArray(literal)) = self.assigned.get(iterated_name) else {
            return None;
        };
        let Some(Node::ExprVariable(value)) = &foreach.var else {
            return None;
        };
        let value_name = identifier_name(value.name.as_ref())?;
        if body_write_count(body, value_name) != 1 || is_passed(body, value_name) {
            return None;
        }
        let mut rows = Vec::new();
        for item in filled_items(literal.items.as_deref().unwrap_or_default()) {
            let Node::ExprArrayItem(item) = item else {
                return None;
            };
            if item.ellipsis_tkn.is_some() || item.ampersand_tkn.is_some() {
                return None;
            }
            let Some(Node::ExprArray(array)) = &item.val else {
                return None;
            };
            rows.push(&**array);
        }
        Some((value_name, Binding { foreach, rows }))
    }

    /// The array literals a foreach value read inside its loop takes.
    fn bound_rows(&self, expr: &Node<'_>) -> Option<&[&'t ExprArray<'a>]> {
        let Node::ExprVariable(variable) = expr else {
            return None;
        };
        let name = identifier_name(variable.name.as_ref())?;
        let bound = self.bindings.get(name)?;
        let position = variable.position?;
        let loop_body = bound.foreach.stmt.as_ref()?.position()?;
        if position.start_pos < loop_body.start_pos || position.end_pos > loop_body.end_pos {
            return None;
        }
        Some(&bound.rows)
    }

    /// The types a row value may hold, "null" for null.
    fn value_types(&self, expr: &Node<'_>, depth: usize) -> Option<Vec<String>> {
        if depth > MAX_DEPTH {
            return None;
        }
        if let Some(type_name) = literal_type(expr) {
            return Some(vec![type_name.to_string()]);
        }
        match expr {
            Node::ExprNew(new) => {
                let class = new.class.as_ref()?;
                if !matches!(class, Node::Name(_) | Node::NameFullyQualified(_)) {
                    return None;
                }
                let class_name = resolved_name(class)?;
                let class_name = class_name.strip_prefix('\\').unwrap_or(class_name);
                if ["self", "static", "parent"]
                    .iter()
                    .any(|keyword| class_name.eq_ignore_ascii_case(keyword))
                {
                    return None;
                }
                Some(vec![format!("\\{class_name}")])
            }
            Node::ExprVariable(variable) => {
                let name = identifier_name(variable.name.as_ref())?;
                self.value_types(self.assigned.get(name)?, depth + 1)
            }
            Node::ExprArrayDimFetch(fetch) => {
                let rows = self.bound_rows(fetch.var.as_ref()?)?;
                let Some(Node::ScalarLnumber(number)) = &fetch.dim else {
                    return None;
                };
                let position = parse_decimal(text(number.value))?;
                let mut types = Vec::new();
                for array in rows {
                    let items = filled_items(array.items.as_deref().unwrap_or_default());
                    let Some(Node::ExprArrayItem(item)) = items.get(position) else {
                        return None;
                    };
                    if item.key.is_some() || item.ellipsis_tkn.is_some() {
                        return None;
                    }
                    types.extend(self.value_types(item.val.as_ref()?, depth + 1)?);
                }
                (!types.is_empty()).then_some(types)
            }
            Node::ExprMethodCall(call) => {
                let method_name = identifier_name(call.method.as_ref())?;
                let object_types = self.value_types(call.var.as_ref()?, depth + 1)?;
                object_types
                    .iter()
                    .map(|object_type| method_return_type(object_type, method_name).map(str::to_string))
                    .collect()
            }
            _ => None,
        }
    }
}

/// Go's `strconv.Atoi`: an optionally signed decimal, here a non-negative index.
fn parse_decimal(value: &str) -> Option<usize> {
    let digits = value.strip_prefix('+').unwrap_or(value);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// Whether a local is handed to a call, which may take it by reference.
fn is_passed(body: &Node<'_>, name: &str) -> bool {
    let mut passed = false;
    inspect(body, &mut |node| {
        if let Node::Argument(argument) = node
            && let Some(Node::ExprVariable(variable)) = &argument.expr
            && identifier_name(variable.name.as_ref()) == Some(name)
        {
            passed = true;
        }
        !passed
    });
    passed
}

fn literal_type(expr: &Node<'_>) -> Option<&'static str> {
    match expr {
        Node::ScalarLnumber(number) => integer_type(text(number.value)),
        Node::ExprUnaryMinus(minus) => match &minus.expr {
            Some(Node::ScalarLnumber(number)) => integer_type(text(number.value)),
            _ => None,
        },
        Node::ScalarDnumber(_) => Some("float"),
        Node::ScalarString(_) | Node::ScalarEncapsed(_) | Node::ScalarHeredoc(_) => Some("string"),
        Node::ExprArray(_) => Some("array"),
        Node::ExprConstFetch(fetch) => {
            let Some(Node::Name(name)) = &fetch.r#const else {
                return None;
            };
            let [Node::NamePart(part)] = name.parts.as_deref().unwrap_or_default() else {
                return None;
            };
            match text(part.value).to_lowercase().as_str() {
                "true" | "false" => Some("bool"),
                "null" => Some("null"),
                _ => None,
            }
        }
        _ => None,
    }
}

/// int for an integer literal that fits; a larger one is a float at runtime.
fn integer_type(value: &str) -> Option<&'static str> {
    let lower = value.replace('_', "").to_ascii_lowercase();
    let (radix, digits) = if let Some(rest) = lower.strip_prefix("0x") {
        (16, rest)
    } else if let Some(rest) = lower.strip_prefix("0b") {
        (2, rest)
    } else if let Some(rest) = lower.strip_prefix("0o") {
        (8, rest)
    } else if lower.len() > 1 && lower.starts_with('0') {
        (8, &lower[1..])
    } else {
        (10, lower.as_str())
    };
    (!digits.is_empty()
        && digits.chars().all(|digit| digit.is_digit(radix))
        && i64::from_str_radix(digits, radix).is_ok())
    .then_some("int")
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::{Config, parse};

    use super::AddDataProviderParamType;
    use rustor_base::rector::{FileContext, Rule};
    use rustor_base::testing::print;

    fn test_class(body: &str) -> String {
        format!("<?php\nuse PHPUnit\\Framework\\TestCase;\nfinal class SomeTest extends TestCase\n{{\n    {body}\n}}")
    }

    /// Parses the source as parse_version, applies the rule for php_version and prints it back.
    fn apply(source: &str, parse_version: Version, php_version: Version) -> String {
        let arena = Arena::new();
        let result = parse(
            &arena,
            source.as_bytes(),
            Config {
                version: Some(parse_version),
            },
        )
        .expect("supported version");
        assert!(result.errors.is_empty(), "parse errors: {:?}", result.errors);
        let mut root = result.root.expect("root node");
        let context = FileContext::new(&arena, &mut root);
        let before = print(&root);
        let changed = AddDataProviderParamType::new(Some(php_version)).apply(&mut root, &context);
        let after = print(&root);
        assert!(changed || before == after, "changed the tree but returned false");
        after
    }

    fn check(cases: &[(&str, String, String)], php_version: Version) {
        for (name, source, expected) in cases {
            let actual = apply(source, Version::new(8, 4), php_version);
            assert_eq!(&actual, expected, "{name}");
        }
    }

    #[test]
    fn types_parameters() {
        let cases = [
            (
                "types from a yielding provider named by a tag",
                test_class("/**\n     * @dataProvider provideData()\n     */\n    public function test($name)\n    {\n    }\n\n    public function provideData(): \\Iterator\n    {\n        yield ['some'];\n    }"),
                test_class("/**\n     * @dataProvider provideData()\n     */\n    public function test(string $name)\n    {\n    }\n\n    public function provideData(): \\Iterator\n    {\n        yield ['some'];\n    }"),
            ),
            (
                "types from a returning provider named by an attribute",
                test_class("#[\\PHPUnit\\Framework\\Attributes\\DataProvider('provideData')]\n    public function test($name, $number)\n    {\n    }\n\n    public static function provideData(): array\n    {\n        return [['some', 100], ['other', 200]];\n    }"),
                test_class("#[\\PHPUnit\\Framework\\Attributes\\DataProvider('provideData')]\n    public function test(string $name, int $number)\n    {\n    }\n\n    public static function provideData(): array\n    {\n        return [['some', 100], ['other', 200]];\n    }"),
            ),
            (
                "types nullable when some rows pass null and leaves mixed types alone",
                test_class("/**\n     * @dataProvider provideData\n     */\n    public function test($one, $two, $three)\n    {\n    }\n\n    public function provideData(): array\n    {\n        return [\n            [true, null, 'a'],\n            [false, 999, 1],\n        ];\n    }"),
                test_class("/**\n     * @dataProvider provideData\n     */\n    public function test(bool $one, ?int $two, $three)\n    {\n    }\n\n    public function provideData(): array\n    {\n        return [\n            [true, null, 'a'],\n            [false, 999, 1],\n        ];\n    }"),
            ),
            (
                "reads every provider",
                test_class("/**\n     * @dataProvider first\n     * @dataProvider second\n     */\n    public function test($data)\n    {\n    }\n\n    public function first(): iterable\n    {\n        yield [1];\n    }\n\n    public function second(): iterable\n    {\n        yield ['foo'];\n    }"),
                test_class("/**\n     * @dataProvider first\n     * @dataProvider second\n     */\n    public function test($data)\n    {\n    }\n\n    public function first(): iterable\n    {\n        yield [1];\n    }\n\n    public function second(): iterable\n    {\n        yield ['foo'];\n    }"),
            ),
            (
                "ignores a closure inside the provider",
                test_class("/**\n     * @dataProvider provideData\n     */\n    public function test($name)\n    {\n    }\n\n    public function provideData()\n    {\n        function () {\n            return [['some']];\n        };\n        yield [1];\n    }"),
                test_class("/**\n     * @dataProvider provideData\n     */\n    public function test(int $name)\n    {\n    }\n\n    public function provideData()\n    {\n        function () {\n            return [['some']];\n        };\n        yield [1];\n    }"),
            ),
            (
                "leaves a row built by a call untouched",
                test_class("/**\n     * @dataProvider provideData\n     */\n    public function test($number)\n    {\n    }\n\n    public function provideData()\n    {\n        return [$this->generateData()];\n    }"),
                test_class("/**\n     * @dataProvider provideData\n     */\n    public function test($number)\n    {\n    }\n\n    public function provideData()\n    {\n        return [$this->generateData()];\n    }"),
            ),
            (
                "leaves a provider taking parameters untouched",
                test_class("/**\n     * @dataProvider provideData\n     */\n    public function test($name)\n    {\n    }\n\n    public function provideData($some)\n    {\n        yield [$some];\n    }"),
                test_class("/**\n     * @dataProvider provideData\n     */\n    public function test($name)\n    {\n    }\n\n    public function provideData($some)\n    {\n        yield [$some];\n    }"),
            ),
            (
                "leaves an external provider untouched",
                test_class("/**\n     * @dataProvider provideData\n     * @dataProvider Other::provideData\n     */\n    public function test($name)\n    {\n    }\n\n    public function provideData()\n    {\n        yield ['a'];\n    }"),
                test_class("/**\n     * @dataProvider provideData\n     * @dataProvider Other::provideData\n     */\n    public function test($name)\n    {\n    }\n\n    public function provideData()\n    {\n        yield ['a'];\n    }"),
            ),
            (
                "leaves keyed rows untouched",
                test_class("/**\n     * @dataProvider provideData\n     */\n    public function test($name)\n    {\n    }\n\n    public function provideData()\n    {\n        yield ['name' => 'a'];\n    }"),
                test_class("/**\n     * @dataProvider provideData\n     */\n    public function test($name)\n    {\n    }\n\n    public function provideData()\n    {\n        yield ['name' => 'a'];\n    }"),
            ),
            (
                "leaves a variadic parameter untouched",
                test_class("/**\n     * @dataProvider provideData\n     */\n    public function test(...$names)\n    {\n    }\n\n    public function provideData()\n    {\n        yield ['a'];\n    }"),
                test_class("/**\n     * @dataProvider provideData\n     */\n    public function test(...$names)\n    {\n    }\n\n    public function provideData()\n    {\n        yield ['a'];\n    }"),
            ),
            (
                "leaves a class that is not a direct TestCase child untouched",
                "<?php\nfinal class SomeTest extends BaseTest\n{\n    /**\n     * @dataProvider provideData\n     */\n    public function test($name)\n    {\n    }\n\n    public function provideData()\n    {\n        yield ['a'];\n    }\n}".to_string(),
                "<?php\nfinal class SomeTest extends BaseTest\n{\n    /**\n     * @dataProvider provideData\n     */\n    public function test($name)\n    {\n    }\n\n    public function provideData()\n    {\n        yield ['a'];\n    }\n}".to_string(),
            ),
            (
                "leaves a test class with a subclass untouched",
                "<?php\nuse PHPUnit\\Framework\\TestCase;\nclass SomeTest extends TestCase\n{\n    /**\n     * @dataProvider provideData\n     */\n    public function test($name)\n    {\n    }\n\n    public function provideData()\n    {\n        yield ['a'];\n    }\n}\nfinal class OtherTest extends SomeTest\n{\n}".to_string(),
                "<?php\nuse PHPUnit\\Framework\\TestCase;\nclass SomeTest extends TestCase\n{\n    /**\n     * @dataProvider provideData\n     */\n    public function test($name)\n    {\n    }\n\n    public function provideData()\n    {\n        yield ['a'];\n    }\n}\nfinal class OtherTest extends SomeTest\n{\n}".to_string(),
            ),
        ];
        check(&cases, Version::new(7, 4));
    }

    #[test]
    fn types_unions() {
        let cases = [
            (
                "types a union of the rows from PHP 8.0",
                test_class(
                    "/**\n     * @dataProvider provideData\n     */\n    public function test($value)\n    {\n    }\n\n    public function provideData()\n    {\n        yield [1];\n        yield ['a'];\n        yield [null];\n    }",
                ),
                test_class(
                    "/**\n     * @dataProvider provideData\n     */\n    public function test(int|string|null $value)\n    {\n    }\n\n    public function provideData()\n    {\n        yield [1];\n        yield ['a'];\n        yield [null];\n    }",
                ),
            ),
            (
                "types the rows a yielded foreach value iterates",
                test_class(
                    "/**\n     * @dataProvider provideData\n     */\n    public function test($flag, $date)\n    {\n    }\n\n    public function provideData()\n    {\n        $date = new \\DateTimeImmutable();\n        $cases = [[true, $date], [false, $date]];\n        foreach ($cases as $case) {\n            yield $case;\n            yield [$case[0], $case[1]->format('Y-m-d')];\n        }\n    }",
                ),
                test_class(
                    "/**\n     * @dataProvider provideData\n     */\n    public function test(bool $flag, \\DateTimeImmutable|string $date)\n    {\n    }\n\n    public function provideData()\n    {\n        $date = new \\DateTimeImmutable();\n        $cases = [[true, $date], [false, $date]];\n        foreach ($cases as $case) {\n            yield $case;\n            yield [$case[0], $case[1]->format('Y-m-d')];\n        }\n    }",
                ),
            ),
            (
                "leaves a foreach value written in the loop",
                test_class(
                    "/**\n     * @dataProvider provideData\n     */\n    public function test($flag)\n    {\n    }\n\n    public function provideData()\n    {\n        $cases = [[true], [false]];\n        foreach ($cases as $case) {\n            $case = [1];\n            yield $case;\n        }\n    }",
                ),
                test_class(
                    "/**\n     * @dataProvider provideData\n     */\n    public function test($flag)\n    {\n    }\n\n    public function provideData()\n    {\n        $cases = [[true], [false]];\n        foreach ($cases as $case) {\n            $case = [1];\n            yield $case;\n        }\n    }",
                ),
            ),
        ];
        check(&cases, Version::new(8, 0));
    }

    #[test]
    fn skips_nullable_below_php_71() {
        let source = test_class(
            "/**\n     * @dataProvider provideData\n     */\n    public function test($name, $number)\n    {\n    }\n\n    public function provideData()\n    {\n        yield ['a', null];\n        yield ['b', 1];\n    }",
        );
        let expected = test_class(
            "/**\n     * @dataProvider provideData\n     */\n    public function test(string $name, $number)\n    {\n    }\n\n    public function provideData()\n    {\n        yield ['a', null];\n        yield ['b', 1];\n    }",
        );
        assert_eq!(apply(&source, Version::new(8, 4), Version::new(7, 0)), expected);
    }

    #[test]
    fn skips_attribute_parsed_as_comment() {
        let source = test_class(
            "/**\n     * @dataProvider provideData\n     */\n    #[\\PHPUnit\\Framework\\Attributes\\DataProvider('other')]\n    public function test($name)\n    {\n    }\n\n    public function provideData()\n    {\n        yield ['a'];\n    }",
        );
        assert_eq!(apply(&source, Version::new(7, 4), Version::new(7, 4)), source);
    }

    #[test]
    fn reads_attribute_parsed_as_comment() {
        let source = test_class(
            "#[\\PHPUnit\\Framework\\Attributes\\DataProvider('first')]\n    #[\\PHPUnit\\Framework\\Attributes\\DataProvider('second')]\n    public function test($name, $number)\n    {\n    }\n\n    public function first()\n    {\n        yield ['a', 1];\n    }\n\n    public function second()\n    {\n        yield ['b', 'c'];\n    }",
        );
        let expected = test_class(
            "#[\\PHPUnit\\Framework\\Attributes\\DataProvider('first')]\n    #[\\PHPUnit\\Framework\\Attributes\\DataProvider('second')]\n    public function test(string $name, $number)\n    {\n    }\n\n    public function first()\n    {\n        yield ['a', 1];\n    }\n\n    public function second()\n    {\n        yield ['b', 'c'];\n    }",
        );
        assert_eq!(apply(&source, Version::new(7, 4), Version::new(7, 4)), expected);
    }
}
