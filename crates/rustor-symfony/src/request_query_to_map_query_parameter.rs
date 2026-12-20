//! Turns a controller action's `$page = $request->query->getInt('page', 1);` into an action parameter
//! `#[MapQueryParameter] int $page = 1` - port of Rector's RequestQueryToMapQueryParameterRector.
//!
//! getInt(), getBoolean(), getString() and getEnum() calls assigned at the top level of the action body move, when
//! the key is a string literal and the default a constant expression. The signature is then printed one parameter
//! per line, as Rector does.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Arena, ExprMethodCall, Node, StmtClassMethod, Vec};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::{positional_arguments, string_value};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::methodvoid::is_public;
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name};
use rustor_base::rule::internal::nodewalk::{
    indentation, inspect, inspect_mut, remove_statements, set_leading_trivia, token_text,
};
use rustor_base::rule::internal::phpstring;
use rustor_base::rule::internal::scope::walk;
use rustor_base::rule::internal::snippet::parse_statements;
use rustor_base::rule::internal::symfony::{REQUEST_CLASS, in_controller, is_subtype};
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::types::Types;

const MAP_QUERY_PARAMETER_ATTRIBUTE: &str = "Symfony\\Component\\HttpKernel\\Attribute\\MapQueryParameter";

/// The native type and the default a query bag getter returns.
fn scalar_getter(lower_name: &str) -> Option<(&'static str, &'static str)> {
    match lower_name {
        "getint" => Some(("int", "0")),
        "getboolean" => Some(("bool", "false")),
        "getstring" => Some(("string", "''")),
        _ => None,
    }
}

/// The parameters an action gains and the body statements they replace.
struct Plan {
    parameters: std::vec::Vec<String>,
    moved: HashSet<usize>,
    indent: String,
}

/// Moves the query reads.
#[derive(Default)]
pub struct RequestQueryToMapQueryParameter {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl RequestQueryToMapQueryParameter {
    pub fn new(php_version: Option<Version>) -> Self {
        RequestQueryToMapQueryParameter {
            php_version,
            class_registry: None,
        }
    }

    /// Proves controllers among every scanned file.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        RequestQueryToMapQueryParameter {
            php_version,
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for RequestQueryToMapQueryParameter {
    fn name(&self) -> &'static str {
        "request-query-to-map-query-parameter"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self.php_version.is_some_and(|version| version.major < 8) {
            return false;
        }
        let mut plans: HashMap<usize, Plan> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = context.object_types(tree, self.class_registry.as_deref());
            walk(tree, &mut |node, scope| {
                let Node::StmtClassMethod(method) = node else {
                    return;
                };
                if !is_public(method) || has_modifier(method, "abstract") || has_modifier(method, "static") {
                    return;
                }
                let Some(Node::StmtStmtList(body)) = method.stmt.as_ref() else {
                    return;
                };
                if !in_controller(&resolver, scope) {
                    return;
                }
                if let Some((parameters, moved)) = plan(method, body.stmts.as_deref().unwrap_or_default(), &resolver) {
                    plans.insert(
                        node_address(node),
                        Plan {
                            parameters,
                            moved,
                            indent: indentation(node),
                        },
                    );
                }
            });
        }
        if plans.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let Some(plan) = plans.get(&node_address(node)) else {
                return true;
            };
            if let Node::StmtClassMethod(method) = node {
                refactor(arena, method, plan);
            }
            true
        });
        true
    }
}

/// The rendered parameters and the indexes of the statements they replace, none when nothing moves.
fn plan(
    method: &StmtClassMethod<'_>,
    statements: &[Node<'_>],
    resolver: &Types<'_>,
) -> Option<(std::vec::Vec<String>, HashSet<usize>)> {
    let mut request_names: HashSet<String> = HashSet::new();
    let mut parameter_names: std::vec::Vec<String> = std::vec::Vec::new();
    for param in method.params.iter().flatten() {
        let Node::Parameter(parameter) = param else {
            return None;
        };
        if parameter.variadic_tkn.is_some() {
            return None;
        }
        let name = variable_name(parameter.var.as_ref())?;
        parameter_names.push(name.to_string());
        if parameter
            .r#type
            .as_ref()
            .and_then(resolved_name)
            .is_some_and(|type_name| is_subtype(resolver, type_name, REQUEST_CLASS))
        {
            request_names.insert(name.to_string());
        }
    }
    if request_names.is_empty() {
        return None;
    }

    let mut new_parameters = std::vec::Vec::new();
    let mut moved = HashSet::new();
    for (index, statement) in statements.iter().enumerate() {
        let Node::StmtExpression(expression) = statement else {
            continue;
        };
        let Some(Node::ExprAssign(assign)) = expression.expr.as_ref() else {
            continue;
        };
        let Some(name) = variable_name(assign.var.as_ref()) else {
            continue;
        };
        if parameter_names.iter().any(|parameter_name| parameter_name == name) {
            continue;
        }
        let Some(Node::ExprMethodCall(call)) = assign.expr.as_ref() else {
            continue;
        };
        if !is_query_call(call, &request_names) || names_variable(&statements[..index], name) {
            continue;
        }
        let Some(parameter) = parameter_source(call, &name[1..]) else {
            continue;
        };
        new_parameters.push(parameter);
        parameter_names.push(name.to_string());
        moved.insert(index);
    }
    if new_parameters.is_empty() {
        return None;
    }
    Some((new_parameters, moved))
}

/// Moves the planned reads into the signature, printed one parameter per line.
fn refactor<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>, plan: &Plan) {
    let inner_indent = format!("{}    ", plan.indent);
    let Some(parsed) = parse_parameters(arena, &plan.parameters, &inner_indent) else {
        return;
    };
    if let Some(Node::StmtStmtList(body)) = method.stmt.as_mut()
        && let Some(statements) = body.stmts.as_mut()
    {
        let mut index = 0;
        remove_statements(arena, statements, &mut |_| {
            let remove = plan.moved.contains(&index);
            index += 1;
            remove
        });
    }
    let params = method.params.get_or_insert_with(|| Vec::new_in(arena));
    for parameter in params.iter_mut() {
        set_leading_trivia(arena, parameter, line_break(arena, &inner_indent));
    }
    params.extend(parsed);
    let mut separators = Vec::new_in(arena);
    for _ in 1..params.len() {
        separators.push(tokens::char_token(arena, b','));
    }
    method.separator_tkns = Some(separators);
    if let Some(close) = method.close_parenthesis_tkn {
        method.close_parenthesis_tkn = Some(tokens::with_trivia(arena, close, line_break(arena, &plan.indent)));
    }
}

/// Whether the call is `$request->query->name(...)` on a Request parameter.
fn is_query_call(call: &ExprMethodCall<'_>, request_names: &HashSet<String>) -> bool {
    let Some(Node::ExprPropertyFetch(fetch)) = call.var.as_ref() else {
        return false;
    };
    if identifier_name(fetch.prop.as_ref()) != Some("query") {
        return false;
    }
    variable_name(fetch.var.as_ref()).is_some_and(|name| request_names.contains(name))
}

/// The parameter replacing the query read, none when the call does not map onto one.
fn parameter_source(call: &ExprMethodCall<'_>, variable: &str) -> Option<String> {
    let arguments = positional_arguments(call.args.as_deref().unwrap_or_default())?;
    let query_name = string_value(arguments.first()?.expr.as_ref()?)?;
    let method_name = identifier_name(call.method.as_ref())?;
    let argument = |index: usize| arguments[index].expr.as_ref();
    let (type_text, default_text) = if let Some((type_text, default_text)) = scalar_getter(&method_name.to_lowercase())
    {
        let mut default_text = default_text.to_string();
        if arguments.len() > 1 {
            let default = argument(1)?;
            if !is_constant_expr(default) {
                return None;
            }
            default_text = token_text(default);
        }
        (type_text.to_string(), default_text)
    } else if method_name.eq_ignore_ascii_case("getEnum") {
        if arguments.len() < 2 {
            return None;
        }
        let enum_class = class_reference(argument(1)?)?;
        let mut type_text = format!("?\\{enum_class}");
        let mut default_text = "null".to_string();
        if arguments.len() > 2 {
            let default = argument(2)?;
            if !is_constant_expr(default) {
                return None;
            }
            default_text = token_text(default);
            if !is_null(default) {
                type_text = format!("\\{enum_class}");
            }
        }
        (type_text, default_text)
    } else {
        return None;
    };
    let mut attribute = format!("#[\\{MAP_QUERY_PARAMETER_ATTRIBUTE}");
    if query_name != variable.as_bytes() {
        let encoded = phpstring::encode(&query_name, b'\'');
        attribute.push_str(&format!("(name: {})", String::from_utf8_lossy(&encoded)));
    }
    Some(format!("{attribute}]\n%s{type_text} ${variable} = {default_text}"))
}

/// Parses the rendered parameters, each on its own line at the indent with its attribute on the line above.
fn parse_parameters<'a>(arena: &'a Arena, parameters: &[String], indent: &str) -> Option<std::vec::Vec<Node<'a>>> {
    let mut source = String::from("function reco_parameter_holder(");
    for (index, parameter) in parameters.iter().enumerate() {
        if index > 0 {
            source.push(',');
        }
        source.push('\n');
        source.push_str(indent);
        source.push_str(&parameter.replacen("%s", indent, 1));
    }
    source.push_str(") {}\n");
    let mut statements = parse_statements(arena, &source)?;
    if statements.len() != 1 {
        return None;
    }
    let Some(Node::StmtFunction(function)) = statements.pop() else {
        return None;
    };
    let parsed: std::vec::Vec<Node<'a>> = function.params.take()?.into_iter().collect();
    (parsed.len() == parameters.len()).then_some(parsed)
}

/// The class a `Name::class` fetch names.
fn class_reference(node: &Node<'_>) -> Option<String> {
    let Node::ExprClassConstFetch(fetch) = node else {
        return None;
    };
    if !identifier_name(fetch.r#const.as_ref()).is_some_and(|constant| constant.eq_ignore_ascii_case("class")) {
        return None;
    }
    let class = fetch.class.as_ref()?;
    if !matches!(class, Node::Name(_) | Node::NameFullyQualified(_)) {
        return None;
    }
    let name = resolved_name(class)?;
    let name = name.strip_prefix('\\').unwrap_or(name);
    if matches!(name.to_lowercase().as_str(), "self" | "static" | "parent") {
        return None;
    }
    Some(name.to_string())
}

/// Whether PHP accepts the default value: a scalar literal, a constant, a class constant or a negated number.
fn is_constant_expr(node: &Node<'_>) -> bool {
    match node {
        Node::ScalarString(_) | Node::ScalarLnumber(_) | Node::ScalarDnumber(_) | Node::ExprConstFetch(_) => true,
        Node::ExprClassConstFetch(fetch) => {
            matches!(fetch.r#const, Some(Node::Identifier(_)))
                && matches!(fetch.class, Some(Node::Name(_) | Node::NameFullyQualified(_)))
        }
        Node::ExprUnaryMinus(minus) => matches!(minus.expr, Some(Node::ScalarLnumber(_) | Node::ScalarDnumber(_))),
        _ => false,
    }
}

fn is_null(node: &Node<'_>) -> bool {
    let Node::ExprConstFetch(fetch) = node else {
        return false;
    };
    let Some(Node::Name(name)) = fetch.r#const.as_ref() else {
        return false;
    };
    match name.parts.as_deref() {
        Some([Node::NamePart(part)]) => part.value.unwrap_or_default().eq_ignore_ascii_case(b"null"),
        _ => false,
    }
}

/// Whether the statements name the variable anywhere.
fn names_variable(statements: &[Node<'_>], name: &str) -> bool {
    let mut found = false;
    for statement in statements {
        inspect(statement, &mut |node| {
            if variable_name(Some(node)) == Some(name) {
                found = true;
            }
            !found
        });
    }
    found
}

fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = node else {
        return None;
    };
    identifier_name(variable.name.as_ref())
}

fn line_break<'a>(arena: &'a Arena, indent: &str) -> tokens::Trivia<'a> {
    tokens::whitespace(arena, &format!("\n{indent}"))
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::RequestQueryToMapQueryParameter;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(
            &RequestQueryToMapQueryParameter::new(None),
            Version::new(8, 4),
            source,
            expected,
        );
    }

    /// get enum
    #[test]
    fn get_enum() {
        check(
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\RequestQueryToMapQueryParameterRector\Fixture;

use Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\RequestQueryToMapQueryParameterRector\Source\Status;
use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
use Symfony\Component\HttpFoundation\Request;

final class GetEnumController extends AbstractController
{
    public function list(Request $request): void
    {
        $status = $request->query->getEnum('status', Status::class);
        $fallbackStatus = $request->query->getEnum('fallback', Status::class, Status::Draft);

        var_dump($status, $fallbackStatus);
    }
}"#,
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\RequestQueryToMapQueryParameterRector\Fixture;

use Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\RequestQueryToMapQueryParameterRector\Source\Status;
use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
use Symfony\Component\HttpFoundation\Request;

final class GetEnumController extends AbstractController
{
    public function list(
        Request $request,
        #[\Symfony\Component\HttpKernel\Attribute\MapQueryParameter]
        ?\Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\RequestQueryToMapQueryParameterRector\Source\Status $status = null,
        #[\Symfony\Component\HttpKernel\Attribute\MapQueryParameter(name: 'fallback')]
        \Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\RequestQueryToMapQueryParameterRector\Source\Status $fallbackStatus = Status::Draft
    ): void
    {
        var_dump($status, $fallbackStatus);
    }
}"#,
        );
    }

    /// get string
    #[test]
    fn get_string() {
        check(
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\RequestQueryToMapQueryParameterRector\Fixture;

use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
use Symfony\Component\HttpFoundation\Request;

final class GetStringController extends AbstractController
{
    public function search(Request $request): void
    {
        $term = $request->query->getString('q');
        $sort = $request->query->getString('sort', 'date');

        echo $term . $sort;
    }
}"#,
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\RequestQueryToMapQueryParameterRector\Fixture;

use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
use Symfony\Component\HttpFoundation\Request;

final class GetStringController extends AbstractController
{
    public function search(
        Request $request,
        #[\Symfony\Component\HttpKernel\Attribute\MapQueryParameter(name: 'q')]
        string $term = '',
        #[\Symfony\Component\HttpKernel\Attribute\MapQueryParameter]
        string $sort = 'date'
    ): void
    {
        echo $term . $sort;
    }
}"#,
        );
    }

    /// some class
    #[test]
    fn some_class() {
        check(
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\RequestQueryToMapQueryParameterRector\Fixture;

use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
use Symfony\Component\HttpFoundation\Request;
use Symfony\Component\HttpFoundation\Response;

final class SomeClassController extends AbstractController
{
    public function list(Request $request): Response
    {
        $page = $request->query->getInt('page', 1);
        $isPublished = $request->query->getBoolean('published');

        return new Response($page . ($isPublished ? 'yes' : 'no'));
    }
}"#,
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\RequestQueryToMapQueryParameterRector\Fixture;

use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
use Symfony\Component\HttpFoundation\Request;
use Symfony\Component\HttpFoundation\Response;

final class SomeClassController extends AbstractController
{
    public function list(
        Request $request,
        #[\Symfony\Component\HttpKernel\Attribute\MapQueryParameter]
        int $page = 1,
        #[\Symfony\Component\HttpKernel\Attribute\MapQueryParameter(name: 'published')]
        bool $isPublished = false
    ): Response
    {
        return new Response($page . ($isPublished ? 'yes' : 'no'));
    }
}"#,
        );
    }

    /// skip dynamic name and default
    #[test]
    fn skip_dynamic_name_and_default() {
        let source = r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\RequestQueryToMapQueryParameterRector\Fixture;

use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
use Symfony\Component\HttpFoundation\Request;

final class SkipDynamicNameAndDefaultController extends AbstractController
{
    public function run(Request $request, string $name, int $defaultPage): void
    {
        $value = $request->query->getInt($name);
        $page = $request->query->getInt('page', $defaultPage);
        $other = $request->query->getInt(key: 'other');
    }
}"#;
        check(source, source);
    }

    /// skip nested and existing param
    #[test]
    fn skip_nested_and_existing_param() {
        let source = r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\RequestQueryToMapQueryParameterRector\Fixture;

use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
use Symfony\Component\HttpFoundation\Request;

final class SkipNestedAndExistingParamController extends AbstractController
{
    public function run(Request $request, int $page = 1): void
    {
        $page = $request->query->getInt('page');

        if ($request->isMethod('GET')) {
            $limit = $request->query->getInt('limit');
        }
    }

    private function helper(Request $request): void
    {
        $page = $request->query->getInt('page');
    }
}"#;
        check(source, source);
    }

    /// skip non controller
    #[test]
    fn skip_non_controller() {
        let source = r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\RequestQueryToMapQueryParameterRector\Fixture;

use Symfony\Component\HttpFoundation\Request;

final class SkipNonController
{
    public function run(Request $request): void
    {
        $page = $request->query->getInt('page');
    }
}"#;
        check(source, source);
    }

    /// skip variable used before
    #[test]
    fn skip_variable_used_before() {
        let source = r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\RequestQueryToMapQueryParameterRector\Fixture;

use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
use Symfony\Component\HttpFoundation\Request;

final class SkipVariableUsedBeforeController extends AbstractController
{
    public function run(Request $request): void
    {
        $page = 5;
        echo $page;
        $page = $request->query->getInt('page');
    }
}"#;
        check(source, source);
    }
}
