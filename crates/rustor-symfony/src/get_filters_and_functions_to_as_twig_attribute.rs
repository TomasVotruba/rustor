//! Turns the filters, functions and tests a Twig extension registers in getFilters(), getFunctions() and getTests()
//! into #[AsTwigFilter], #[AsTwigFunction] and #[AsTwigTest] on the methods they call, as Twig 3.21 with Symfony 7.3
//! allows.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{ExprArray, ExprVariable, IntoNode, Node, StmtClass, StmtClassMethod};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::{is_first_class_callable, positional_arguments};
use rustor_base::rule::internal::classmember::rewrite_modifiers;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::doctrineannotation::{append_groups, parse_attribute};
use rustor_base::rule::internal::localcallee::is_this;
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name};
use rustor_base::rule::internal::nodewalk::{inspect_mut, remove_statements};
use rustor_base::rule::internal::objecttype::Resolver;
use rustor_base::rule::internal::paramremove::remove_items;
use rustor_base::rule::internal::phpstring::decode;
use rustor_base::rule::internal::samefile::find_method;
use rustor_base::rule::internal::symfony::{each_class, is_name, set_leading, space};

const ABSTRACT_EXTENSION: &str = "Twig\\Extension\\AbstractExtension";
const EXTENSION_INTERFACE: &str = "Twig\\Extension\\ExtensionInterface";
const GLOBALS_INTERFACE: &str = "Twig\\Extension\\GlobalsInterface";

/// One registering method and what its items become.
struct GetMethod {
    name: &'static str,
    attribute: &'static str,
    /// The Twig options next to the common ones, each with the attribute argument it becomes.
    options: &'static [(&'static str, &'static str)],
    /// The core Twig names an item may override only while the class stays a classic extension.
    builtins: &'static [&'static str],
}

const COMMON_OPTIONS: &[(&str, &str)] = &[
    ("needs_environment", "needsEnvironment"),
    ("needs_context", "needsContext"),
    ("needs_charset", "needsCharset"),
    ("deprecation_info", "deprecationInfo"),
];

const GET_METHODS: &[GetMethod] = &[
    GetMethod {
        name: "getFilters",
        attribute: "Twig\\Attribute\\AsTwigFilter",
        options: &[
            ("is_safe", "isSafe"),
            ("is_safe_callback", "isSafeCallback"),
            ("preserves_safety", "preservesSafety"),
            ("pre_escape", "preEscape"),
        ],
        builtins: &[
            "abs",
            "batch",
            "capitalize",
            "column",
            "convert_encoding",
            "date",
            "date_modify",
            "default",
            "e",
            "escape",
            "filter",
            "first",
            "format",
            "join",
            "json_encode",
            "keys",
            "last",
            "length",
            "lower",
            "map",
            "merge",
            "nl2br",
            "number_format",
            "raw",
            "reduce",
            "replace",
            "reverse",
            "round",
            "slice",
            "sort",
            "spaceless",
            "split",
            "striptags",
            "title",
            "trim",
            "upper",
            "url_encode",
        ],
    },
    GetMethod {
        name: "getFunctions",
        attribute: "Twig\\Attribute\\AsTwigFunction",
        options: &[("is_safe", "isSafe"), ("is_safe_callback", "isSafeCallback")],
        builtins: &[
            "attribute",
            "block",
            "constant",
            "cycle",
            "date",
            "dump",
            "enum_cases",
            "include",
            "max",
            "min",
            "parent",
            "random",
            "range",
            "source",
            "template_from_string",
        ],
    },
    GetMethod {
        name: "getTests",
        attribute: "Twig\\Attribute\\AsTwigTest",
        options: &[],
        builtins: &[
            "constant",
            "defined",
            "divisible by",
            "empty",
            "even",
            "iterable",
            "mapping",
            "none",
            "null",
            "odd",
            "same as",
            "sequence",
            "true",
        ],
    },
];

/// The methods that keep a class registered as a classic extension.
const EXTENSION_METHODS: &[&str] = &[
    "getTokenParsers",
    "getNodeVisitors",
    "getFilters",
    "getTests",
    "getFunctions",
    "getOperators",
    "getGlobals",
];

impl GetMethod {
    fn option(&self, name: &str) -> Option<&'static str> {
        self.options
            .iter()
            .chain(COMMON_OPTIONS)
            .find(|(option, _)| *option == name)
            .map(|(_, argument)| *argument)
    }
}

/// Moves `new TwigFilter('name', [$this, 'method'], ['is_safe' => ['html']])` out of getFilters() onto the method as
/// `#[\Twig\Attribute\AsTwigFilter(name: 'name', isSafe: ['html'])]`, making it public, and likewise for functions and
/// tests. A registering method left empty goes, and so does `extends AbstractExtension` once all of them are empty.
///
/// Every item of every registering method must convert, else the class is left alone. Unlike Rector, an arrow
/// function converts only when it forwards its parameters unchanged, and an options argument that is not a literal
/// array stops the rule rather than being dropped.
#[derive(Default)]
pub struct GetFiltersAndFunctionsToAsTwigAttribute {
    class_registry: Option<Arc<Registry>>,
}

impl GetFiltersAndFunctionsToAsTwigAttribute {
    /// Resolves parents declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        GetFiltersAndFunctionsToAsTwigAttribute {
            class_registry: Some(class_registry),
        }
    }
}

/// One item that becomes an attribute: its index in the returned array, the address of the method it reaches and the
/// attribute argument with the index in the options array of each option.
struct Conversion {
    item: usize,
    method: usize,
    options: Vec<(&'static str, usize)>,
}

/// The conversions of one registering method, found by address.
struct MethodConversions {
    definition: &'static GetMethod,
    method: usize,
    conversions: Vec<Conversion>,
}

impl Rule for GetFiltersAndFunctionsToAsTwigAttribute {
    fn name(&self) -> &'static str {
        "get-filters-and-functions-to-as-twig-attribute"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut plans: HashMap<usize, Vec<MethodConversions>> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            each_class(tree, &mut |class, class_name| {
                let class_name = class_name.strip_prefix('\\').unwrap_or(class_name);
                if is_abstract(class) || !resolver.is_subtype(class_name, ABSTRACT_EXTENSION) {
                    return;
                }
                if let Some(matched) = match_class(class) {
                    plans.insert(std::ptr::from_ref(&class.attributes) as usize, matched);
                }
            });
        }
        if plans.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let address = node_address(node);
            let Node::StmtClass(class) = node else {
                return true;
            };
            let Some(matched) = plans.remove(&address) else {
                return true;
            };
            let mut all_emptied = true;
            for found in &matched {
                all_emptied &= apply_method(arena, class, found);
            }
            if all_emptied
                && class
                    .extends
                    .as_ref()
                    .is_some_and(|extends| is_name(resolved_name(extends).unwrap_or_default(), ABSTRACT_EXTENSION))
            {
                class.extends = None;
                class.extends_tkn = None;
            }
            true
        });
        true
    }
}

fn is_abstract(class: &StmtClass<'_>) -> bool {
    class
        .modifiers
        .iter()
        .flatten()
        .any(|modifier| identifier_name(Some(modifier)).is_some_and(|name| name.eq_ignore_ascii_case("abstract")))
}

/// The conversions of every registering method of the class, none when one of them does not fully convert.
fn match_class(class: &StmtClass<'_>) -> Option<Vec<MethodConversions>> {
    let mut matched = Vec::new();
    for definition in GET_METHODS {
        let Some(method) = find_method(Some(class), definition.name) else {
            continue;
        };
        matched.push(match_method(class, method, definition)?);
    }
    if matched.is_empty() || still_requires_extension(class, &matched) {
        return None;
    }
    Some(matched)
}

fn match_method(
    class: &StmtClass<'_>,
    method: &StmtClassMethod<'_>,
    definition: &'static GetMethod,
) -> Option<MethodConversions> {
    let array = returned_array(method)?;
    let items = non_empty_items(array);
    if items.is_empty() {
        return None;
    }
    let mut found = MethodConversions {
        definition,
        method: std::ptr::from_ref(&method.attributes) as usize,
        conversions: Vec::new(),
    };
    for (index, vertex) in items.iter().enumerate() {
        let Node::ExprArrayItem(item) = vertex else {
            return None;
        };
        if item.key.is_some() || item.ellipsis_tkn.is_some() {
            return None;
        }
        let Some(Node::ExprNew(new_expr)) = item.val.as_ref() else {
            return None;
        };
        let arguments = positional_arguments(new_expr.args.as_deref().unwrap_or_default())?;
        if arguments.len() < 2 || arguments.len() > 3 {
            return None;
        }
        let twig_name = string_value(arguments[0].expr.as_ref())?;
        if definition.builtins.contains(&twig_name.as_str()) {
            continue;
        }
        let local_name = local_method_name(arguments[1].expr.as_ref()?)?;
        let local_method = find_method(Some(class), &local_name)?;
        let options = match arguments.get(2) {
            Some(argument) => option_arguments(argument.expr.as_ref()?, definition)?,
            None => Vec::new(),
        };
        found.conversions.push(Conversion {
            item: index,
            method: std::ptr::from_ref(&local_method.attributes) as usize,
            options,
        });
    }
    (!found.conversions.is_empty()).then_some(found)
}

/// The decoded value of a string literal.
fn string_value(node: Option<&Node<'_>>) -> Option<String> {
    let Some(Node::ScalarString(string)) = node else {
        return None;
    };
    let (value, _) = decode(string.value?)?;
    Some(String::from_utf8_lossy(&value).into_owned())
}

/// The items without the empty slot after a trailing comma.
fn non_empty_items<'t, 'a>(array: &'t ExprArray<'a>) -> &'t [Node<'a>] {
    let items = array.items.as_deref().unwrap_or_default();
    match items.split_last() {
        Some((Node::ExprArrayItem(last), rest)) if last.val.is_none() => rest,
        _ => items,
    }
}

/// The array of the method's single top-level return.
fn returned_array<'t, 'a>(method: &'t StmtClassMethod<'a>) -> Option<&'t ExprArray<'a>> {
    let Some(Node::StmtStmtList(body)) = method.stmt.as_ref() else {
        return None;
    };
    let mut array = None;
    for statement in body.stmts.iter().flatten() {
        let Node::StmtReturn(returned) = statement else {
            continue;
        };
        if array.is_some() {
            return None;
        }
        let Some(Node::ExprArray(returned_array)) = returned.expr.as_ref() else {
            return None;
        };
        array = Some(&**returned_array);
    }
    array
}

/// Like [`returned_array`], for the array to change.
fn returned_array_mut<'t, 'a>(method: &'t mut StmtClassMethod<'a>) -> Option<&'t mut ExprArray<'a>> {
    let Some(Node::StmtStmtList(body)) = method.stmt.as_mut() else {
        return None;
    };
    body.stmts.iter_mut().flatten().find_map(|statement| match statement {
        Node::StmtReturn(returned) => match returned.expr.as_mut() {
            Some(Node::ExprArray(array)) => Some(&mut **array),
            _ => None,
        },
        _ => None,
    })
}

/// The method of `$this` a callable reaches: `$this->name(...)`, `[$this, 'name']`, or an arrow function forwarding
/// its parameters to `$this->name()`.
fn local_method_name(callable: &Node<'_>) -> Option<String> {
    match callable {
        Node::ExprMethodCall(call) => {
            if !is_this(call.var.as_ref()) || !is_first_class_callable(call.args.as_deref().unwrap_or_default()) {
                return None;
            }
            identifier_name(call.method.as_ref()).map(str::to_string)
        }
        Node::ExprArray(array) => {
            let items = non_empty_items(array);
            if items.len() != 2 {
                return None;
            }
            let Node::ExprArrayItem(receiver) = &items[0] else {
                return None;
            };
            if receiver.key.is_some() || !is_this(receiver.val.as_ref()) {
                return None;
            }
            let Node::ExprArrayItem(method_item) = &items[1] else {
                return None;
            };
            if method_item.key.is_some() {
                return None;
            }
            string_value(method_item.val.as_ref())
        }
        Node::ExprArrowFunction(arrow) => {
            let Some(Node::ExprMethodCall(call)) = arrow.expr.as_ref() else {
                return None;
            };
            if !is_this(call.var.as_ref())
                || !forwards_parameters(
                    arrow.params.as_deref().unwrap_or_default(),
                    call.args.as_deref().unwrap_or_default(),
                )
            {
                return None;
            }
            identifier_name(call.method.as_ref()).map(str::to_string)
        }
        _ => None,
    }
}

fn forwards_parameters(parameters: &[Node<'_>], arguments: &[Node<'_>]) -> bool {
    if parameters.len() != arguments.len() {
        return false;
    }
    let Some(arguments) = positional_arguments(arguments) else {
        return false;
    };
    parameters.iter().zip(arguments).all(|(vertex, argument)| {
        let Node::Parameter(parameter) = vertex else {
            return false;
        };
        if parameter.variadic_tkn.is_some() || parameter.ampersand_tkn.is_some() {
            return false;
        }
        let name = variable_name(parameter.var.as_ref());
        !name.is_empty() && name == variable_name(argument.expr.as_ref())
    })
}

fn variable_name<'a>(node: Option<&Node<'a>>) -> &'a str {
    match node {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()).unwrap_or_default(),
        _ => "",
    }
}

/// Maps the literal options array onto attribute arguments, failing on any option the attribute cannot take.
fn option_arguments(expr: &Node<'_>, definition: &GetMethod) -> Option<Vec<(&'static str, usize)>> {
    let Node::ExprArray(array) = expr else {
        return None;
    };
    let mut options = Vec::new();
    for (index, vertex) in non_empty_items(array).iter().enumerate() {
        let Node::ExprArrayItem(item) = vertex else {
            return None;
        };
        let name = string_value(item.key.as_ref())?;
        let argument = definition.option(&name)?;
        if argument == "isSafeCallback"
            && let Some(Node::ExprMethodCall(call)) = item.val.as_ref()
            && is_first_class_callable(call.args.as_deref().unwrap_or_default())
        {
            return None;
        }
        options.push((argument, index));
    }
    Some(options)
}

fn still_requires_extension(class: &StmtClass<'_>, matched: &[MethodConversions]) -> bool {
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        let name = identifier_name(method.name.as_ref()).unwrap_or_default();
        let address = std::ptr::from_ref(&method.attributes) as usize;
        let converted = matched.iter().any(|found| found.method == address);
        if !converted && EXTENSION_METHODS.contains(&name) {
            return true;
        }
    }
    class.implements.iter().flatten().any(|implemented| {
        let resolved = resolved_name(implemented).unwrap_or_default();
        is_name(resolved, GLOBALS_INTERFACE) || is_name(resolved, EXTENSION_INTERFACE)
    })
}

/// Moves the conversions of one registering method onto their methods, dropping the registering method once empty.
/// Reports whether it was emptied.
fn apply_method<'a>(arena: &'a php_parser::ast::Arena, class: &mut StmtClass<'a>, found: &MethodConversions) -> bool {
    let Some(statements) = class.stmts.as_mut() else {
        return false;
    };
    let Some(Node::StmtClassMethod(method)) = statements
        .iter_mut()
        .find(|statement| node_address(statement) == found.method)
    else {
        return false;
    };
    let Some(array) = returned_array_mut(method) else {
        return false;
    };
    let mut groups = Vec::new();
    let mut drop = Vec::new();
    for converted in &found.conversions {
        let Some(group) = attribute_group(arena, array, found.definition.attribute, converted) else {
            continue;
        };
        groups.push((converted.method, group));
        drop.push(converted.item);
    }
    remove_items(
        arena,
        &mut array.items,
        &mut array.separator_tkns,
        &mut array.close_bracket_tkn,
        &drop,
    );
    let emptied = non_empty_items(array).is_empty();
    for (target, group) in groups {
        let Some(statement) = statements
            .iter_mut()
            .find(|statement| node_address(statement) == target)
        else {
            continue;
        };
        if let Node::StmtClassMethod(local) = statement {
            make_public(arena, local);
        }
        append_groups(arena, statement, vec![group]);
    }
    if emptied {
        remove_statements(arena, statements, &mut |statement| {
            node_address(statement) == found.method
        });
    }
    emptied
}

/// Builds `#[\Attribute(name: 'name', option: value)]` around the name and option values moved out of the item.
fn attribute_group<'a>(
    arena: &'a php_parser::ast::Arena,
    array: &mut ExprArray<'a>,
    attribute: &str,
    converted: &Conversion,
) -> Option<Node<'a>> {
    let mut placeholders = vec!["name: null".to_string()];
    for (name, _) in &converted.options {
        placeholders.push(format!("{name}: null"));
    }
    let mut group = parse_attribute(arena, &format!("\\{attribute}({})", placeholders.join(", ")))?;

    let Some(Node::ExprArrayItem(item)) = array.items.as_mut().and_then(|items| items.get_mut(converted.item)) else {
        return None;
    };
    let Some(Node::ExprNew(new_expr)) = item.val.as_mut() else {
        return None;
    };
    let new_arguments = new_expr.args.as_mut()?;
    let mut values = Vec::new();
    if let Some(Node::Argument(argument)) = new_arguments.get_mut(0) {
        values.push(take(arena, &mut argument.expr));
    }
    if let Some(Node::Argument(argument)) = new_arguments.get_mut(2)
        && let Some(Node::ExprArray(options)) = argument.expr.as_mut()
    {
        for (_, index) in &converted.options {
            if let Some(Node::ExprArrayItem(option)) = options.items.as_mut().and_then(|items| items.get_mut(*index)) {
                values.push(take(arena, &mut option.val));
            }
        }
    }

    let Node::AttributeGroup(typed) = &mut group else {
        return None;
    };
    let Some(Node::Attribute(attribute)) = typed.attrs.as_mut().and_then(|attrs| attrs.first_mut()) else {
        return None;
    };
    let arguments = attribute.args.as_mut()?;
    for (slot, mut value) in arguments.iter_mut().zip(values) {
        set_leading(arena, &mut value, space(arena));
        if let Node::Argument(argument) = slot {
            argument.expr = Some(value);
        }
    }
    Some(group)
}

/// Moves a node out of its slot, leaving a placeholder in the item that is about to go.
fn take<'a>(arena: &'a php_parser::ast::Arena, slot: &mut Option<Node<'a>>) -> Node<'a> {
    slot.replace(ExprVariable::default().node(arena))
        .unwrap_or_else(|| ExprVariable::default().node(arena))
}

fn make_public<'a>(arena: &'a php_parser::ast::Arena, method: &mut StmtClassMethod<'a>) {
    if has_modifier(method, "public") {
        return;
    }
    rewrite_modifiers(arena, method, |modifiers| {
        modifiers.remove("private");
        modifiers.remove("protected");
        modifiers.insert("public".to_string());
    });
}

#[cfg(test)]
mod tests {
    use super::GetFiltersAndFunctionsToAsTwigAttribute;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&GetFiltersAndFunctionsToAsTwigAttribute::default(), source, expected);
    }

    #[test]
    fn filter_with_options_argument() {
        check(
            r#"<?php
use Twig\DeprecatedCallableInfo;
use Twig\Environment;
use Twig\Node\Node;
use Twig\Extension\AbstractExtension;
final class WithOptionsParameter extends AbstractExtension
{
    public function getFilters(): array
    {
        return [
            new \Twig\TwigFilter('with_environment', $this->withEnvironment(...), ['needs_environment' => true]),
            new \Twig\TwigFilter('with_context', [$this, 'withContext'], ['needs_context' => true]),
            new \Twig\TwigFilter('with_charset', [$this, 'withCharset'], ['needs_charset' => true]),
            new \Twig\TwigFilter('with_pre_escape', [$this, 'withPreEscape'], ['pre_escape' => 'html']),
            new \Twig\TwigFilter('with_preserves_safety', [$this, 'withPreservesSafety'], ['preserves_safety' => ['html']]),
            new \Twig\TwigFilter('with_safe_callback', [$this, 'withSafeCallback'], ['is_safe_callback' => [self::class, 'checkSafeCallback']]),
            new \Twig\TwigFilter('with_deprecation_info', [$this, 'withDeprecationInfo'], ['deprecation_info' => new DeprecatedCallableInfo('package', 'version')]),
            new \Twig\TwigFilter('with_everything', [$this, 'withEverything'], ['is_safe' => ['html'], 'needs_context' => true, 'needs_charset' => true, 'needs_environment' => true, 'pre_escape' => 'html', 'preserves_safety' => ['html']],),
        ];
    }
    public function withEnvironment(Environment $env, $value)
    {
        return $value;
    }
    public function withContext(array $context, $value)
    {
        return $value;
    }
    public function withCharset(string $charset, $value)
    {
        return $value;
    }
    public function withPreEscape($value)
    {
        return $value;
    }
    public function withPreservesSafety($value)
    {
        return $value;
    }
    public function withSafeCallback($value)
    {
        return $value;
    }
    public function withDeprecationInfo($value)
    {
        return $value;
    }
    public function withEverything(string $charset, Environment $env, array $context, $value)
    {
        return $value;
    }
    public function checkSafeCallback(Node $argsNode): array
    {
        return [];
    }
}"#,
            r#"<?php
use Twig\DeprecatedCallableInfo;
use Twig\Environment;
use Twig\Node\Node;
use Twig\Extension\AbstractExtension;
final class WithOptionsParameter
{
    #[\Twig\Attribute\AsTwigFilter(name: 'with_environment', needsEnvironment: true)]
    public function withEnvironment(Environment $env, $value)
    {
        return $value;
    }
    #[\Twig\Attribute\AsTwigFilter(name: 'with_context', needsContext: true)]
    public function withContext(array $context, $value)
    {
        return $value;
    }
    #[\Twig\Attribute\AsTwigFilter(name: 'with_charset', needsCharset: true)]
    public function withCharset(string $charset, $value)
    {
        return $value;
    }
    #[\Twig\Attribute\AsTwigFilter(name: 'with_pre_escape', preEscape: 'html')]
    public function withPreEscape($value)
    {
        return $value;
    }
    #[\Twig\Attribute\AsTwigFilter(name: 'with_preserves_safety', preservesSafety: ['html'])]
    public function withPreservesSafety($value)
    {
        return $value;
    }
    #[\Twig\Attribute\AsTwigFilter(name: 'with_safe_callback', isSafeCallback: [self::class, 'checkSafeCallback'])]
    public function withSafeCallback($value)
    {
        return $value;
    }
    #[\Twig\Attribute\AsTwigFilter(name: 'with_deprecation_info', deprecationInfo: new DeprecatedCallableInfo('package', 'version'))]
    public function withDeprecationInfo($value)
    {
        return $value;
    }
    #[\Twig\Attribute\AsTwigFilter(name: 'with_everything', isSafe: ['html'], needsContext: true, needsCharset: true, needsEnvironment: true, preEscape: 'html', preservesSafety: ['html'])]
    public function withEverything(string $charset, Environment $env, array $context, $value)
    {
        return $value;
    }
    public function checkSafeCallback(Node $argsNode): array
    {
        return [];
    }
}"#,
        );
    }

    #[test]
    fn filter_without_return_type_and_function() {
        check(
            r#"<?php
use Twig\Extension\AbstractExtension;
final class SomeGetFilterAndFunction extends AbstractExtension
{
    public function getFilters()
    {
        return [
            new \Twig\TwigFilter('some_filter', [$this, 'someFilter']),
        ];
    }
    public function getFunctions(): array
    {
        return [
            new \Twig\TwigFunction('some_function', [$this, 'someFunction']),
        ];
    }
    public function someFilter($value)
    {
        return $value;
    }
    public function someFunction($value)
    {
        return $value;
    }
}"#,
            r#"<?php
use Twig\Extension\AbstractExtension;
final class SomeGetFilterAndFunction
{
    #[\Twig\Attribute\AsTwigFilter(name: 'some_filter')]
    public function someFilter($value)
    {
        return $value;
    }
    #[\Twig\Attribute\AsTwigFunction(name: 'some_function')]
    public function someFunction($value)
    {
        return $value;
    }
}"#,
        );
    }

    #[test]
    fn function_with_options_argument() {
        check(
            r#"<?php
use Twig\DeprecatedCallableInfo;
use Twig\Environment;
use Twig\Node\Node;
use Twig\Extension\AbstractExtension;
final class WithOptionsParameter extends AbstractExtension
{
    public function getFunctions(): array
    {
        return [
            new \Twig\TwigFunction('with_environment', $this->withEnvironment(...), ['needs_environment' => true]),
            new \Twig\TwigFunction('with_context', [$this, 'withContext'], ['needs_context' => true]),
            new \Twig\TwigFunction('with_charset', [$this, 'withCharset'], ['needs_charset' => true]),
            new \Twig\TwigFunction('with_safe_callback', [$this, 'withSafeCallback'], ['is_safe_callback' => [self::class, 'checkSafeCallback']]),
            new \Twig\TwigFunction('with_deprecation_info', [$this, 'withDeprecationInfo'], ['deprecation_info' => new DeprecatedCallableInfo('package', 'version')]),
            new \Twig\TwigFunction('with_everything', [$this, 'withEverything'], ['is_safe' => ['html'], 'needs_context' => true, 'needs_charset' => true, 'needs_environment' => true]),
        ];
    }
    public function withEnvironment(Environment $env, $value)
    {
        return $value;
    }
    public function withContext(array $context, $value)
    {
        return $value;
    }
    public function withCharset(string $charset, $value)
    {
        return $value;
    }
    public function withSafeCallback($value)
    {
        return $value;
    }
    public function withDeprecationInfo($value)
    {
        return $value;
    }
    public function withEverything(string $charset, Environment $env, array $context, $value)
    {
        return $value;
    }
    public function checkSafeCallback(Node $argsNode): array
    {
        return [];
    }
}"#,
            r#"<?php
use Twig\DeprecatedCallableInfo;
use Twig\Environment;
use Twig\Node\Node;
use Twig\Extension\AbstractExtension;
final class WithOptionsParameter
{
    #[\Twig\Attribute\AsTwigFunction(name: 'with_environment', needsEnvironment: true)]
    public function withEnvironment(Environment $env, $value)
    {
        return $value;
    }
    #[\Twig\Attribute\AsTwigFunction(name: 'with_context', needsContext: true)]
    public function withContext(array $context, $value)
    {
        return $value;
    }
    #[\Twig\Attribute\AsTwigFunction(name: 'with_charset', needsCharset: true)]
    public function withCharset(string $charset, $value)
    {
        return $value;
    }
    #[\Twig\Attribute\AsTwigFunction(name: 'with_safe_callback', isSafeCallback: [self::class, 'checkSafeCallback'])]
    public function withSafeCallback($value)
    {
        return $value;
    }
    #[\Twig\Attribute\AsTwigFunction(name: 'with_deprecation_info', deprecationInfo: new DeprecatedCallableInfo('package', 'version'))]
    public function withDeprecationInfo($value)
    {
        return $value;
    }
    #[\Twig\Attribute\AsTwigFunction(name: 'with_everything', isSafe: ['html'], needsContext: true, needsCharset: true, needsEnvironment: true)]
    public function withEverything(string $charset, Environment $env, array $context, $value)
    {
        return $value;
    }
    public function checkSafeCallback(Node $argsNode): array
    {
        return [];
    }
}"#,
        );
    }

    #[test]
    fn get_filters_and_tests() {
        check(
            r#"<?php
use Twig\Extension\AbstractExtension;
final class GetFiltersAndTests extends AbstractExtension
{
    public function getFilters(): array
    {
        return [
            new \Twig\TwigFilter('some_filter', [$this, 'someFilter']),
        ];
    }
    public function getTests(): array
    {
        return [
            new \Twig\TwigTest('some_test', [$this, 'someTest']),
        ];
    }
    public function someFilter($value)
    {
        return $value;
    }
    public function someTest($value)
    {
        return $value;
    }
}"#,
            r#"<?php
use Twig\Extension\AbstractExtension;
final class GetFiltersAndTests
{
    #[\Twig\Attribute\AsTwigFilter(name: 'some_filter')]
    public function someFilter($value)
    {
        return $value;
    }
    #[\Twig\Attribute\AsTwigTest(name: 'some_test')]
    public function someTest($value)
    {
        return $value;
    }
}"#,
        );
    }

    #[test]
    fn get_functions_and_filters() {
        check(
            r#"<?php
use Twig\Extension\AbstractExtension;
final class GetFunctionsAndFilters extends AbstractExtension
{
    public function getFunctions(): array
    {
        return [
            new \Twig\TwigFunction('some_function', [$this, 'someFunction']),
        ];
    }
    public function getFilters(): array
    {
        return [
            new \Twig\TwigFilter('some_filter', [$this, 'someFilter']),
        ];
    }
    public function someFunction($value)
    {
        return $value;
    }
    public function someFilter($value)
    {
        return $value;
    }
}"#,
            r#"<?php
use Twig\Extension\AbstractExtension;
final class GetFunctionsAndFilters
{
    #[\Twig\Attribute\AsTwigFunction(name: 'some_function')]
    public function someFunction($value)
    {
        return $value;
    }
    #[\Twig\Attribute\AsTwigFilter(name: 'some_filter')]
    public function someFilter($value)
    {
        return $value;
    }
}"#,
        );
    }

    #[test]
    fn is_safe() {
        check(
            r#"<?php
use Twig\Extension\AbstractExtension;
final class IsSafe extends AbstractExtension
{
    public function getFilters()
    {
        return [
            new \Twig\TwigFilter('some_filter', [$this, 'someFilter'], [
                'is_safe' => ['html'],
            ]),
        ];
    }
    public function someFilter($value)
    {
        return $value;
    }
}"#,
            r#"<?php
use Twig\Extension\AbstractExtension;
final class IsSafe
{
    #[\Twig\Attribute\AsTwigFilter(name: 'some_filter', isSafe: ['html'])]
    public function someFilter($value)
    {
        return $value;
    }
}"#,
        );
    }

    #[test]
    fn keep_builtin_convert_custom() {
        check(
            r#"<?php
use Twig\Environment;
use Twig\Extension\AbstractExtension;
use Twig\TwigFunction;
final class KeepBuiltinConvertCustom extends AbstractExtension
{
    public function getFunctions(): array
    {
        return [
            new TwigFunction('include', $this->includeWithEvent(...), ['needs_environment' => true]),
            new TwigFunction('custom_function', [$this, 'customFunction']),
        ];
    }
    public function includeWithEvent(Environment $env, $template)
    {
        return $template;
    }
    public function customFunction($value)
    {
        return $value;
    }
}"#,
            r#"<?php
use Twig\Environment;
use Twig\Extension\AbstractExtension;
use Twig\TwigFunction;
final class KeepBuiltinConvertCustom extends AbstractExtension
{
    public function getFunctions(): array
    {
        return [
            new TwigFunction('include', $this->includeWithEvent(...), ['needs_environment' => true]),
        ];
    }
    public function includeWithEvent(Environment $env, $template)
    {
        return $template;
    }
    #[\Twig\Attribute\AsTwigFunction(name: 'custom_function')]
    public function customFunction($value)
    {
        return $value;
    }
}"#,
        );
    }

    #[test]
    fn replace_arrow_function_to_attribute() {
        check(
            r#"<?php
use Twig\Extension\AbstractExtension;
final class CommandExtension extends AbstractExtension
{
    public function getFilters(): array
    {
        return [
            new Twig\TwigFilter('commandStatus', fn(?array $cronData): string => $this->commandStatus($cronData)),
        ];
    }
    public function commandStatus(?array $cronData): string
    {
        return 'table-danger';
    }
}"#,
            r#"<?php
use Twig\Extension\AbstractExtension;
final class CommandExtension
{
    #[\Twig\Attribute\AsTwigFilter(name: 'commandStatus')]
    public function commandStatus(?array $cronData): string
    {
        return 'table-danger';
    }
}"#,
        );
    }

    #[test]
    fn shared_method_filter_and_function() {
        check(
            r#"<?php
use Twig\Extension\AbstractExtension;
use Twig\TwigFilter;
use Twig\TwigFunction;
final class SharedMethodFilterAndFunction extends AbstractExtension
{
    public function getFilters(): array
    {
        return [
            new TwigFilter('simple_array_to_html', $this->simpleArrayToHtml(...), ['is_safe' => ['html']]),
        ];
    }
    public function getFunctions(): array
    {
        return [
            new TwigFunction('normalize_string_value', $this->normalizeStringValue(...)),
            new TwigFunction('simple_array_to_html', $this->simpleArrayToHtml(...), ['is_safe' => ['html']]),
        ];
    }
    public function normalizeStringValue(string $value): string
    {
        return $value;
    }
    public function simpleArrayToHtml(array $values): string
    {
        return implode('<br />', $values);
    }
}"#,
            r#"<?php
use Twig\Extension\AbstractExtension;
use Twig\TwigFilter;
use Twig\TwigFunction;
final class SharedMethodFilterAndFunction
{
    #[\Twig\Attribute\AsTwigFunction(name: 'normalize_string_value')]
    public function normalizeStringValue(string $value): string
    {
        return $value;
    }
    #[\Twig\Attribute\AsTwigFilter(name: 'simple_array_to_html', isSafe: ['html'])]
    #[\Twig\Attribute\AsTwigFunction(name: 'simple_array_to_html', isSafe: ['html'])]
    public function simpleArrayToHtml(array $values): string
    {
        return implode('<br />', $values);
    }
}"#,
        );
    }

    #[test]
    fn skip_builtin_function_override() {
        let source = r#"<?php
use Twig\Extension\AbstractExtension;
use Twig\TwigFunction;
final class SkipBuiltinFunctionOverride extends AbstractExtension
{
    public function getFunctions(): array
    {
        return [
            // Override the built-in include function with higher priority
            new TwigFunction('include', $this->includeWithEvent(...), [
                'needs_environment' => true,
                'needs_context'     => true,
                'is_safe'           => ['html'],
            ]),
        ];
    }
    public function includeWithEvent(\Twig\Environment $env, array $context, $template)
    {
        return $template;
    }
}"#;
        check(source, source);
    }

    #[test]
    fn skip_difference_class() {
        let source = r#"<?php
use Twig\Extension\AbstractExtension;
final class SkipDifferentClass extends AbstractExtension
{
    public function getFunctions(): array
    {
        return [
            new \Twig\TwigFunction('some_function', [DifferentClass::class, 'someFunction']),
            new \Twig\TwigFunction('some_function', $this->someFunction(...)),
        ];
    }
    public function someFunction($value)
    {
        return $value;
    }
}"#;
        check(source, source);
    }

    #[test]
    fn skip_different_object() {
        let source = r#"<?php
use Twig\Extension\AbstractExtension;
final class SkipDifferentObject extends AbstractExtension
{
    public function getFunctions(): array
    {
        return [
            new \Twig\TwigFunction('some_function', [$differentObject, 'someFunction']),
            new \Twig\TwigFunction('some_function', $differentObject->someFunction(...)),
        ];
    }
    public function someFunction($value)
    {
        return $value;
    }
}"#;
        check(source, source);
    }

    #[test]
    fn skip_globals_interface() {
        let source = r#"<?php
use Twig\Extension\AbstractExtension;
use Twig\Extension\GlobalsInterface;
final class SkipGlobalsInterface extends AbstractExtension implements GlobalsInterface
{
    public function getFunctions(): array
    {
        return [
            new \Twig\TwigFunction('some_function', [$this, 'someFunction']),
        ];
    }
    public function getGlobals(): array
    {
        return [];
    }
    public function someFunction($value)
    {
        return $value;
    }
}"#;
        check(source, source);
    }

    #[test]
    fn skip_injected_service_callable() {
        let source = r#"<?php
use Twig\Extension\AbstractExtension;
final class SkipInjectedServiceCallable extends AbstractExtension
{
    public function __construct(
        private SomeInjectedService $myInjectedService
    ) {
    }
    public function getFunctions(): array
    {
        return [
            new \Twig\TwigFunction('some_function', [$this, 'someFunction']),
            new \Twig\TwigFunction('function_name', [$this->myInjectedService, 'serviceFunction']),
        ];
    }
    public function someFunction($value)
    {
        return $value;
    }
}"#;
        check(source, source);
    }

    #[test]
    fn skip_magic_closure_name() {
        let source = r#"<?php
use Twig\Extension\AbstractExtension;
final class SkipMagicClosureName extends AbstractExtension
{
    public function getFunctions(): array
    {
        $magic = 'anything';
        return [
            new \Twig\TwigFunction('another_function', $this->{$magic}(...)),
        ];
    }
    public function someFunction($value)
    {
        return $value;
    }
    public function anotherFunction($value)
    {
        return $value;
    }
}"#;
        check(source, source);
    }

    #[test]
    fn skip_null_callable() {
        let source = r#"<?php
use Twig\Extension\AbstractExtension;
final class SkipNullCallable extends AbstractExtension
{
    public function getFunctions(): array
    {
        return [
            new \Twig\TwigFunction('some_function', [$this, 'someFunction']),
            new \Twig\TwigFunction('my_form_function', null, ['is_safe' => ['html']]),
        ];
    }
    public function someFunction($value)
    {
        return $value;
    }
}"#;
        check(source, source);
    }

    #[test]
    fn skip_unconvertible_get_filters() {
        let source = r#"<?php
use Twig\Extension\AbstractExtension;
final class SkipUnconvertibleGetFilters extends AbstractExtension
{
    public function getFunctions(): array
    {
        return [
            new \Twig\TwigFunction('some_function', [$this, 'someFunction']),
        ];
    }
    public function getFilters(): array
    {
        return [
            new \Twig\TwigFilter('some_filter', fn ($value) => $value),
        ];
    }
    public function someFunction($value)
    {
        return $value;
    }
}"#;
        check(source, source);
    }

    #[test]
    fn some_get_filters() {
        check(
            r#"<?php
use Twig\Extension\AbstractExtension;
final class SomeGetFilter extends AbstractExtension
{
    public function getFilters()
    {
        return [
            new \Twig\TwigFilter('some_filter', [$this, 'someFilter']),
        ];
    }
    public function someFilter($value)
    {
        return $value;
    }
}"#,
            r#"<?php
use Twig\Extension\AbstractExtension;
final class SomeGetFilter
{
    #[\Twig\Attribute\AsTwigFilter(name: 'some_filter')]
    public function someFilter($value)
    {
        return $value;
    }
}"#,
        );
    }

    #[test]
    fn some_get_functions() {
        check(
            r#"<?php
use Twig\Extension\AbstractExtension;
final class SomeGetFunctions extends AbstractExtension
{
    public function getFunctions(): array
    {
        return [
            new \Twig\TwigFunction('some_function', [$this, 'someFunction']),
            new \Twig\TwigFunction('another_function', $this->anotherFunction(...)),
            new \Twig\TwigFunction('third_function', $this->thirdFunction(...)),
        ];
    }
    public function someFunction($value)
    {
        return $value;
    }
    protected function anotherFunction($value)
    {
        return $value;
    }
    private function thirdFunction($value)
    {
        return $value;
    }
}"#,
            r#"<?php
use Twig\Extension\AbstractExtension;
final class SomeGetFunctions
{
    #[\Twig\Attribute\AsTwigFunction(name: 'some_function')]
    public function someFunction($value)
    {
        return $value;
    }
    #[\Twig\Attribute\AsTwigFunction(name: 'another_function')]
    public function anotherFunction($value)
    {
        return $value;
    }
    #[\Twig\Attribute\AsTwigFunction(name: 'third_function')]
    public function thirdFunction($value)
    {
        return $value;
    }
}"#,
        );
    }

    #[test]
    fn with_first_class_callable_filter() {
        check(
            r#"<?php
use Twig\Extension\AbstractExtension;
final class WithFirstClassCallableFilter extends AbstractExtension
{
    public function getFilters()
    {
        return [
            new \Twig\TwigFilter('some_filter', $this->someFilter(...)),
            new \Twig\TwigFilter('another_filter', $this->anotherFilter(...)),
            new \Twig\TwigFilter('third_filter', $this->thirdFilter(...)),
        ];
    }
    public function someFilter($value)
    {
        return $value;
    }
    protected function anotherFilter($value)
    {
        return $value;
    }
    private function thirdFilter($value)
    {
        return $value;
    }
}"#,
            r#"<?php
use Twig\Extension\AbstractExtension;
final class WithFirstClassCallableFilter
{
    #[\Twig\Attribute\AsTwigFilter(name: 'some_filter')]
    public function someFilter($value)
    {
        return $value;
    }
    #[\Twig\Attribute\AsTwigFilter(name: 'another_filter')]
    public function anotherFilter($value)
    {
        return $value;
    }
    #[\Twig\Attribute\AsTwigFilter(name: 'third_filter')]
    public function thirdFilter($value)
    {
        return $value;
    }
}"#,
        );
    }
}
