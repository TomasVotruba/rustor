//! Names a `true`/`false` (or `null`) argument after the parameter it binds to, together with every positional
//! argument after it, as PHP requires once one is named. The callee's parameter names must be certain: a known
//! native function, a function declared in the same file, the constructor of a same-file class, a static call on a
//! same-file class, or a `$this`/`self`/`static` call to a method no subclass can override. Given the project's
//! class signatures, a class declared in another file counts too: its constructor, a static method called on its
//! name, and a method called on an object proven an instance of it, when the class or the method is final. A
//! callee tagged `@no-named-arguments`, a variadic parameter in the named range, an unpacked argument and a
//! first-class callable are left alone. A `null` bound to a parameter that defaults to null is not named, and such
//! a `null` in the named tail is dropped rather than named.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, Argument, ExprStaticCall, Node, StmtClass, Vec as ArenaVec};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::{Collector, LiteralKind, Method};
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::{is_constant, single_name_part};
use rustor_base::rule::internal::localcallee::is_this;
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name, text};
use rustor_base::rule::internal::nodewalk::{
    comment_text, inspect, inspect_mut, leading_token, set_leading_trivia, token_comments,
};
use rustor_base::rule::internal::scope::{Scope, walk};
use rustor_base::rule::internal::types::Types;
use rustor_base::rule::internal::{paramremove, samefile, tokens};

/// A callee parameter, its name without `$`.
#[derive(Clone)]
struct Parameter {
    name: String,
    variadic: bool,
    null_default: bool,
    /// Marks a null default the callee cannot tell from a passed null.
    droppable: bool,
}

#[derive(Clone, Copy)]
enum Mode {
    Boolean,
    Null,
}

/// Names boolean or null arguments.
pub struct AddNameToArgument {
    php_version: Option<Version>,
    mode: Mode,
    signatures: Option<Arc<Collector>>,
    registry: Option<Arc<Registry>>,
}

impl AddNameToArgument {
    /// Names `true` and `false` arguments.
    pub fn boolean(php_version: Option<Version>) -> Self {
        AddNameToArgument {
            php_version,
            mode: Mode::Boolean,
            signatures: None,
            registry: None,
        }
    }

    /// Names `null` arguments.
    pub fn null(php_version: Option<Version>) -> Self {
        AddNameToArgument {
            mode: Mode::Null,
            ..Self::boolean(php_version)
        }
    }

    /// Adds the project's class signatures, so a call to a class declared in another file is named too.
    pub fn with_signatures(mut self, signatures: Option<Arc<Collector>>, registry: Option<Arc<Registry>>) -> Self {
        self.signatures = signatures;
        self.registry = registry;
        self
    }

    fn matches(&self, expr: &Node<'_>) -> bool {
        match self.mode {
            Mode::Boolean => is_constant(expr, "true") || is_constant(expr, "false"),
            Mode::Null => is_constant(expr, "null"),
        }
    }

    fn skip_null_default(&self) -> bool {
        matches!(self.mode, Mode::Null)
    }
}

impl Rule for AddNameToArgument {
    fn name(&self) -> &'static str {
        match self.mode {
            Mode::Boolean => "add-name-to-boolean-argument",
            Mode::Null => "add-name-to-null-argument",
        }
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return false;
        }

        let mut decisions: HashMap<usize, Vec<Parameter>> = HashMap::new();
        {
            let declarations = Declarations::collect(root);
            let mut enclosing_classes: HashMap<usize, &Node<'a>> = HashMap::new();
            for class_node in declarations.classes.values() {
                let Node::StmtClass(class) = class_node else {
                    continue;
                };
                for statement in class.stmts.iter().flatten() {
                    if let Node::StmtClassMethod(method) = statement
                        && let Some(body) = &method.stmt
                    {
                        mark_class_scope(body, class_node, &mut enclosing_classes);
                    }
                }
            }
            let project = self.signatures.as_deref().map(|signatures| {
                ProjectCallees::new(context, root, signatures, self.registry.as_deref(), &declarations)
            });

            inspect(root, &mut |node| {
                if let Some(parameters) = project.as_ref().and_then(|project| project.parameters(node)) {
                    decisions.insert(address(node), parameters);
                    return true;
                }
                let enclosing = || enclosing_classes.get(&address(node)).copied();
                let parameters = match node {
                    Node::ExprFunctionCall(call) => function_parameters(&declarations, call.function.as_ref()),
                    Node::ExprNew(call) => unqualified_name(call.class.as_ref()).and_then(|name| {
                        let class = declarations.class(name);
                        method_parameters(class, find_method(class, "__construct"))
                    }),
                    Node::ExprMethodCall(call) => {
                        let class = enclosing();
                        let method = overridable_method(class, call.var.as_ref(), call.method.as_ref());
                        method.and_then(|method| method_parameters(class, Some(method)))
                    }
                    Node::ExprStaticCall(call) => static_call_method(&declarations, call, enclosing())
                        .and_then(|(class, method)| method_parameters(class, method)),
                    _ => None,
                };
                if let Some(parameters) = parameters {
                    decisions.insert(address(node), parameters);
                }
                true
            });
        }
        if decisions.is_empty() {
            return false;
        }

        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Some(parameters) = decisions.get(&address(node)) else {
                return true;
            };
            match node {
                Node::ExprFunctionCall(call) => {
                    changed |= self.name_arguments(
                        arena,
                        &mut call.args,
                        &mut call.separator_tkns,
                        &mut call.close_parenthesis_tkn,
                        parameters,
                    )
                }
                Node::ExprNew(call) => {
                    changed |= self.name_arguments(
                        arena,
                        &mut call.args,
                        &mut call.separator_tkns,
                        &mut call.close_parenthesis_tkn,
                        parameters,
                    )
                }
                Node::ExprMethodCall(call) => {
                    changed |= self.name_arguments(
                        arena,
                        &mut call.args,
                        &mut call.separator_tkns,
                        &mut call.close_parenthesis_tkn,
                        parameters,
                    )
                }
                Node::ExprStaticCall(call) => {
                    changed |= self.name_arguments(
                        arena,
                        &mut call.args,
                        &mut call.separator_tkns,
                        &mut call.close_parenthesis_tkn,
                        parameters,
                    )
                }
                _ => {}
            }
            true
        });
        changed
    }
}

impl AddNameToArgument {
    /// Names the positional arguments from the first matching one whose whole tail can be named, dropping a later
    /// `null` its parameter defaults to anyway.
    fn name_arguments<'a>(
        &self,
        arena: &'a Arena,
        arguments: &mut Option<ArenaVec<'a, Node<'a>>>,
        separators: &mut Option<ArenaVec<'a, &'a Token<'a>>>,
        close_token: &mut Option<&'a Token<'a>>,
        parameters: &[Parameter],
    ) -> bool {
        let Some(list) = arguments.as_mut() else {
            return false;
        };
        if list.is_empty() {
            return false;
        }
        for argument in list.iter() {
            let Node::Argument(argument) = argument else {
                return false;
            };
            if argument.variadic_tkn.is_some() || argument.placeholder_tkn.is_some() || argument.expr.is_none() {
                return false;
            }
        }

        for position in 0..list.len() {
            let Node::Argument(argument) = &list[position] else {
                continue;
            };
            if argument.name.is_some() || !argument.expr.as_ref().is_some_and(|expr| self.matches(expr)) {
                continue;
            }
            if self.skip_null_default() && parameters.get(position).is_some_and(|parameter| parameter.null_default) {
                continue;
            }
            let Some(names) = tail_names(list, parameters, position) else {
                continue;
            };
            let mut drop = Vec::new();
            for (index, name) in names.iter().enumerate() {
                let node = &mut list[position + index];
                let droppable = index > 0
                    && !name.is_empty()
                    && parameters[position + index].droppable
                    && matches!(node, Node::Argument(argument) if argument.expr.as_ref().is_some_and(|expr| is_constant(expr, "null")))
                    && comment_text(node).is_empty();
                if droppable {
                    drop.push(position + index);
                    continue;
                }
                if let Node::Argument(argument) = node {
                    add_name(arena, argument, name);
                }
            }
            paramremove::remove_items(arena, arguments, separators, close_token, &drop);
            return true;
        }
        false
    }
}

/// The parameter name of each argument from position on, "" for one already named, or none when one binds to a
/// variadic or to nothing.
fn tail_names(arguments: &[Node<'_>], parameters: &[Parameter], position: usize) -> Option<Vec<String>> {
    let mut names = Vec::with_capacity(arguments.len() - position);
    for (index, argument) in arguments.iter().enumerate().skip(position) {
        if matches!(argument, Node::Argument(argument) if argument.name.is_some()) {
            names.push(String::new());
            continue;
        }
        let parameter = parameters.get(index).filter(|parameter| !parameter.variadic)?;
        names.push(parameter.name.clone());
    }
    Some(names)
}

fn add_name<'a>(arena: &'a Arena, argument: &mut Argument<'a>, name: &str) {
    if name.is_empty() || argument.name.is_some() {
        return;
    }
    let Some(expr) = &mut argument.expr else {
        return;
    };
    let leading = leading_token(expr).and_then(|token| token.free_floating);
    let token = tokens::with_trivia(arena, tokens::token(arena, TokenId::T_STRING, name), leading);
    argument.name = Some(php_parser::ast::IntoNode::node(
        php_parser::ast::Identifier {
            identifier_tkn: Some(token),
            value: token.value,
            ..Default::default()
        },
        arena,
    ));
    argument.colon_tkn = Some(tokens::char_token(arena, b':'));
    set_leading_trivia(arena, expr, tokens::whitespace(arena, " "));
}

/// The functions and classes declared at the top level of a file with at most one namespace, by lowercased name.
#[derive(Default)]
struct Declarations<'t, 'a> {
    functions: HashMap<String, &'t Node<'a>>,
    classes: HashMap<String, &'t Node<'a>>,
}

impl<'t, 'a> Declarations<'t, 'a> {
    fn collect(root: &'t Node<'a>) -> Self {
        let mut declarations = Declarations::default();
        let Node::Root(file) = root else {
            return declarations;
        };
        let mut statements: Vec<&'t Node<'a>> = file.stmts.iter().flatten().collect();
        let mut namespace_count = 0;
        for statement in file.stmts.iter().flatten() {
            if let Node::StmtNamespace(namespace) = statement {
                namespace_count += 1;
                statements.extend(namespace.stmts.iter().flatten());
            }
        }
        if namespace_count > 1 {
            return declarations;
        }
        for statement in statements {
            match statement {
                Node::StmtFunction(function) => {
                    if let Some(name) = identifier_name(function.name.as_ref()) {
                        declarations.functions.insert(name.to_lowercase(), statement);
                    }
                }
                Node::StmtClass(class) => {
                    if let Some(name) = identifier_name(class.name.as_ref()) {
                        declarations.classes.insert(name.to_lowercase(), statement);
                    }
                }
                _ => {}
            }
        }
        declarations
    }

    fn class(&self, name: &str) -> Option<&'t Node<'a>> {
        self.classes.get(&name.to_lowercase()).copied()
    }
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

fn as_class<'t, 'a>(node: Option<&'t Node<'a>>) -> Option<&'t StmtClass<'a>> {
    match node? {
        Node::StmtClass(class) => Some(class),
        _ => None,
    }
}

fn find_method<'t, 'a>(class: Option<&'t Node<'a>>, method_name: &str) -> Option<&'t Node<'a>> {
    let method = samefile::find_method(as_class(class), method_name)?;
    as_class(class)?
        .stmts
        .iter()
        .flatten()
        .find(|statement| matches!(statement, Node::StmtClassMethod(own) if std::ptr::eq(&**own, method)))
}

/// The single part of an unqualified name.
fn unqualified_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::Name(name)) = node else {
        return None;
    };
    match name.parts.as_deref()? {
        [Node::NamePart(part)] => Some(text(part.value)),
        _ => None,
    }
}

/// Resolves a call by name to a same-file function, or else to a known native one.
fn function_parameters(declarations: &Declarations<'_, '_>, function: Option<&Node<'_>>) -> Option<Vec<Parameter>> {
    if let Some(name) = unqualified_name(function)
        && let Some(declared) = declarations.functions.get(&name.to_lowercase())
    {
        if comment_text(declared).contains("@no-named-arguments") {
            return None;
        }
        let Node::StmtFunction(function) = declared else {
            return None;
        };
        return declared_parameters(function.params.as_deref().unwrap_or_default(), Some(declared));
    }
    let part = single_name_part(function)?;
    let names = native_parameter_names(&text(part.value).to_lowercase())?;
    Some(
        names
            .iter()
            .map(|name| Parameter {
                name: name.strip_prefix("...").unwrap_or(name).to_string(),
                variadic: name.starts_with("..."),
                null_default: false,
                droppable: false,
            })
            .collect(),
    )
}

fn method_parameters(class: Option<&Node<'_>>, method: Option<&Node<'_>>) -> Option<Vec<Parameter>> {
    let (Some(class), Some(method_node @ Node::StmtClassMethod(method))) = (class, method) else {
        return None;
    };
    if comment_text(method_node).contains("@no-named-arguments")
        || token_comments(leading_token(class)).contains("@no-named-arguments")
    {
        return None;
    }
    declared_parameters(method.params.as_deref().unwrap_or_default(), method.stmt.as_ref())
}

fn declared_parameters(params: &[Node<'_>], body: Option<&Node<'_>>) -> Option<Vec<Parameter>> {
    let reads_scope = body.is_some_and(paramremove::reads_scope_indirectly);
    let mut parameters = Vec::with_capacity(params.len());
    for param in params {
        let Node::Parameter(param) = param else {
            return None;
        };
        let Some(Node::ExprVariable(variable)) = &param.var else {
            return None;
        };
        let name = identifier_name(variable.name.as_ref())?;
        let null_default = param
            .default_value
            .as_ref()
            .is_some_and(|default| is_constant(default, "null"));
        parameters.push(Parameter {
            name: name.strip_prefix('$').unwrap_or(name).to_string(),
            variadic: param.variadic_tkn.is_some(),
            null_default,
            droppable: null_default && param.ampersand_tkn.is_none() && !reads_scope,
        });
    }
    Some(parameters)
}

/// Records the calls a method body makes with the class as their `$this` and `self`. A closure may be rebound,
/// and a nested class or function has its own scope, so the walk stops at them.
fn mark_class_scope<'t, 'a>(
    body: &Node<'a>,
    class: &'t Node<'a>,
    enclosing_classes: &mut HashMap<usize, &'t Node<'a>>,
) {
    inspect(body, &mut |node| match node {
        Node::ExprClosure(_)
        | Node::ExprArrowFunction(_)
        | Node::StmtFunction(_)
        | Node::StmtClass(_)
        | Node::StmtTrait(_)
        | Node::StmtInterface(_)
        | Node::StmtEnum(_) => false,
        Node::ExprMethodCall(_) | Node::ExprStaticCall(_) => {
            enclosing_classes.insert(address(node), class);
            true
        }
        _ => true,
    });
}

/// Resolves `$this->method()` to the enclosing class's method, only when no subclass can override it with renamed
/// parameters.
fn overridable_method<'t, 'a>(
    class: Option<&'t Node<'a>>,
    variable: Option<&Node<'_>>,
    method_name: Option<&Node<'_>>,
) -> Option<&'t Node<'a>> {
    if class.is_none() || !is_this(variable) {
        return None;
    }
    let method = find_method(class, identifier_name(method_name)?)?;
    cannot_be_overridden(class, method).then_some(method)
}

/// Resolves a static call: `self::` and a class name call that exact class's method, `static::` reaches an
/// override unless none can exist.
fn static_call_method<'t, 'a>(
    declarations: &Declarations<'t, 'a>,
    call: &ExprStaticCall<'_>,
    enclosing: Option<&'t Node<'a>>,
) -> Option<(Option<&'t Node<'a>>, Option<&'t Node<'a>>)> {
    let method_name = identifier_name(call.call.as_ref())?;
    if let Some(Node::Identifier(identifier)) = &call.class {
        if enclosing.is_none() || !text(identifier.value).eq_ignore_ascii_case("static") {
            return None;
        }
        let method = find_method(enclosing, method_name)?;
        return cannot_be_overridden(enclosing, method).then_some((enclosing, Some(method)));
    }
    let name = unqualified_name(call.class.as_ref())?;
    match name.to_lowercase().as_str() {
        "self" => Some((enclosing, find_method(enclosing, method_name))),
        "parent" | "static" => None,
        _ => {
            let class = declarations.class(name);
            Some((class, find_method(class, method_name)))
        }
    }
}

fn cannot_be_overridden(class: Option<&Node<'_>>, method: &Node<'_>) -> bool {
    let Node::StmtClassMethod(method) = method else {
        return false;
    };
    if has_modifier(method, "private") || has_modifier(method, "final") {
        return true;
    }
    as_class(class).is_some_and(|class| {
        class
            .modifiers
            .iter()
            .flatten()
            .any(|modifier| identifier_name(Some(modifier)).is_some_and(|name| name.eq_ignore_ascii_case("final")))
    })
}

/// Resolves the calls reaching a class declared in another file, read from the project's class signatures.
struct ProjectCallees<'p, 't, 'a> {
    signatures: &'p Collector,
    resolver: Types<'p>,
    scopes: HashMap<usize, Scope<'t, 'a>>,
    declarations: &'p Declarations<'t, 'a>,
}

impl<'p, 't, 'a> ProjectCallees<'p, 't, 'a> {
    fn new(
        context: &FileContext<'_>,
        root: &'t Node<'a>,
        signatures: &'p Collector,
        registry: Option<&'p Registry>,
        declarations: &'p Declarations<'t, 'a>,
    ) -> Self {
        let mut scopes = HashMap::new();
        walk(root, &mut |node, scope| {
            if matches!(node, Node::ExprMethodCall(_)) {
                scopes.insert(address(node), scope.clone());
            }
        });
        ProjectCallees {
            signatures,
            resolver: context.object_types(root, registry),
            scopes,
            declarations,
        }
    }

    /// The parameters of the method a call reaches in a class the file does not declare.
    fn parameters(&self, node: &Node<'_>) -> Option<Vec<Parameter>> {
        match node {
            Node::ExprNew(call) => {
                let class_name = self.class_name(call.class.as_ref())?;
                signature_parameters(self.signatures.declared_method(&class_name, "__construct")?)
            }
            Node::ExprStaticCall(call) => {
                let class_name = self.class_name(call.class.as_ref())?;
                let method_name = identifier_name(call.call.as_ref())?;
                let method = self.signatures.declared_method(&class_name, method_name)?;
                if !method.is_static {
                    return None;
                }
                signature_parameters(method)
            }
            Node::ExprMethodCall(call) => {
                if is_this(call.var.as_ref()) {
                    return None;
                }
                let scope = self.scopes.get(&address(node))?;
                let types = self.resolver.object_types(call.var.as_ref()?, scope)?;
                let [class_name] = types.as_slice() else {
                    return None;
                };
                let class_name = class_name.strip_prefix('\\').unwrap_or(class_name);
                if self.declares(class_name) {
                    return None;
                }
                let method_name = identifier_name(call.method.as_ref())?;
                let method = self.signatures.declared_method(class_name, method_name)?;
                // a subclass could override the method with renamed parameters
                if method.is_static || (!method.is_final && !self.signatures.is_final_class(class_name)) {
                    return None;
                }
                signature_parameters(method)
            }
            _ => None,
        }
    }

    /// Resolves a class name node to a class the file does not declare; `self`, `parent` and `static` are left to
    /// the same-file lookup.
    fn class_name(&self, name_node: Option<&Node<'_>>) -> Option<String> {
        let name_node = name_node?;
        if !matches!(
            name_node,
            Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)
        ) {
            return None;
        }
        let resolved = resolved_name(name_node)?;
        let class_name = resolved.strip_prefix('\\').unwrap_or(resolved);
        if matches!(class_name.to_lowercase().as_str(), "self" | "parent" | "static") || self.declares(class_name) {
            return None;
        }
        Some(class_name.to_string())
    }

    /// Whether the file itself declares the class, by its short name, which the same-file lookup already handles.
    fn declares(&self, class_name: &str) -> bool {
        let short_name = class_name.rsplit('\\').next().unwrap_or(class_name);
        self.declarations.classes.contains_key(&short_name.to_lowercase())
    }
}

/// Reads the parameters of a method signature. A passed null is never dropped: the body is not at hand to prove
/// it cannot tell.
fn signature_parameters(method: &Method) -> Option<Vec<Parameter>> {
    if method.no_named_arguments {
        return None;
    }
    Some(
        method
            .params
            .iter()
            .map(|declared| Parameter {
                name: declared.name.clone(),
                variadic: declared.variadic,
                null_default: declared.has_default && declared.default.kind == LiteralKind::Null,
                droppable: false,
            })
            .collect(),
    )
}

/// The PHP 8 parameter names, in declaration order, of native functions often called with a `true`, `false` or
/// `null` argument; a variadic one is prefixed with `...`. Functions with alternate signatures are left out.
fn native_parameter_names(name: &str) -> Option<&'static [&'static str]> {
    Some(match name {
        "array_chunk" => &["array", "length", "preserve_keys"],
        "array_column" => &["array", "column_key", "index_key"],
        "array_filter" => &["array", "callback", "mode"],
        "array_keys" => &["array", "filter_value", "strict"],
        "array_map" => &["callback", "array", "...arrays"],
        "array_reverse" => &["array", "preserve_keys"],
        "array_search" => &["needle", "haystack", "strict"],
        "array_slice" => &["array", "offset", "length", "preserve_keys"],
        "array_splice" => &["array", "offset", "length", "replacement"],
        "base64_decode" => &["string", "strict"],
        "class_exists" => &["class", "autoload"],
        "class_implements" => &["object_or_class", "autoload"],
        "class_parents" => &["object_or_class", "autoload"],
        "class_uses" => &["object_or_class", "autoload"],
        "date" => &["format", "timestamp"],
        "date_create" => &["datetime", "timezone"],
        "enum_exists" => &["enum", "autoload"],
        "fgets" => &["stream", "length"],
        "file_get_contents" => &["filename", "use_include_path", "context", "offset", "length"],
        "fopen" => &["filename", "mode", "use_include_path", "context"],
        "getenv" => &["name", "local_only"],
        "gmdate" => &["format", "timestamp"],
        "hash" => &["algo", "data", "binary", "options"],
        "hash_file" => &["algo", "filename", "binary", "options"],
        "hash_hmac" => &["algo", "data", "key", "binary"],
        "header" => &["header", "replace", "response_code"],
        "highlight_file" => &["filename", "return"],
        "highlight_string" => &["string", "return"],
        "hrtime" => &["as_number"],
        "html_entity_decode" => &["string", "flags", "encoding"],
        "htmlentities" => &["string", "flags", "encoding", "double_encode"],
        "htmlspecialchars" => &["string", "flags", "encoding", "double_encode"],
        "ignore_user_abort" => &["enable"],
        "in_array" => &["needle", "haystack", "strict"],
        "interface_exists" => &["interface", "autoload"],
        "is_a" => &["object_or_class", "class", "allow_string"],
        "is_callable" => &["value", "syntax_only", "callable_name"],
        "is_subclass_of" => &["object_or_class", "class", "allow_string"],
        "iterator_to_array" => &["iterator", "preserve_keys"],
        "json_decode" => &["json", "associative", "depth", "flags"],
        "libxml_use_internal_errors" => &["use_errors"],
        "mb_convert_encoding" => &["string", "to_encoding", "from_encoding"],
        "mb_strlen" => &["string", "encoding"],
        "mb_strpos" => &["haystack", "needle", "offset", "encoding"],
        "mb_strtolower" => &["string", "encoding"],
        "mb_strtoupper" => &["string", "encoding"],
        "mb_substr" => &["string", "start", "length", "encoding"],
        "md5" => &["string", "binary"],
        "md5_file" => &["filename", "binary"],
        "microtime" => &["as_float"],
        "mkdir" => &["directory", "permissions", "recursive", "context"],
        "nl2br" => &["string", "use_xhtml"],
        "ob_start" => &["callback", "chunk_size", "flags"],
        "parse_ini_file" => &["filename", "process_sections", "scanner_mode"],
        "parse_ini_string" => &["ini_string", "process_sections", "scanner_mode"],
        "preg_quote" => &["str", "delimiter"],
        "print_r" => &["value", "return"],
        "set_error_handler" => &["callback", "error_levels"],
        "set_exception_handler" => &["callback"],
        "sha1" => &["string", "binary"],
        "sha1_file" => &["filename", "binary"],
        "spl_autoload_register" => &["callback", "throw", "prepend"],
        "stream_get_contents" => &["stream", "length", "offset"],
        "stream_set_blocking" => &["stream", "enable"],
        "strip_tags" => &["string", "allowed_tags"],
        "strtotime" => &["datetime", "baseTimestamp"],
        "substr" => &["string", "offset", "length"],
        "touch" => &["filename", "mtime", "atime"],
        "trait_exists" => &["trait", "autoload"],
        "uniqid" => &["prefix", "more_entropy"],
        "var_export" => &["value", "return"],
        "version_compare" => &["version1", "version2", "operator"],
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, with_root};

    fn boolean() -> AddNameToArgument {
        AddNameToArgument::boolean(Some(Version::new(8, 0)))
    }

    fn null() -> AddNameToArgument {
        AddNameToArgument::null(Some(Version::new(8, 0)))
    }

    const SIGNATURE_SOURCE: &str = r"<?php
namespace App;

final class Service
{
    public function __construct(string $value, bool $strict) {}
    public function configure(string $value, bool $strict): void {}
    public static function create(string $value, bool $strict): self {}
}

class OpenService
{
    public function configure(string $value, bool $strict): void {}
}

/**
 * @no-named-arguments
 */
final class NoNamedService
{
    public function configure(string $value, bool $strict): void {}
}";

    fn with_signatures() -> AddNameToArgument {
        let mut signatures = Collector::new();
        with_root(SIGNATURE_SOURCE, |_, root| signatures.collect(root));
        boolean().with_signatures(Some(Arc::new(signatures)), None)
    }

    #[test]
    fn boolean_names_a_boolean_argument_of_a_native_function() {
        assert_rule(
            &boolean(),
            r#"<?php
in_array($value, $array, true);"#,
            r#"<?php
in_array($value, $array, strict: true);"#,
        );
    }

    #[test]
    fn boolean_names_the_arguments_following_the_boolean() {
        assert_rule(
            &boolean(),
            r#"<?php
json_decode($json, true, 512, JSON_THROW_ON_ERROR);"#,
            r#"<?php
json_decode($json, associative: true, depth: 512, flags: JSON_THROW_ON_ERROR);"#,
        );
    }

    #[test]
    fn boolean_names_a_root_qualified_native_call() {
        assert_rule(
            &boolean(),
            r#"<?php
namespace App;
\in_array($value, $array, false);"#,
            r#"<?php
namespace App;
\in_array($value, $array, strict: false);"#,
        );
    }

    #[test]
    fn boolean_names_a_same_file_function_argument() {
        assert_rule(
            &boolean(),
            r#"<?php
function run($value, $strict) {}
run($value, true);"#,
            r#"<?php
function run($value, $strict) {}
run($value, strict: true);"#,
        );
    }

    #[test]
    fn boolean_names_a_same_file_constructor_argument() {
        assert_rule(
            &boolean(),
            r#"<?php
class Foo { public function __construct($a, $strict) {} }
new Foo(1, true);"#,
            r#"<?php
class Foo { public function __construct($a, $strict) {} }
new Foo(1, strict: true);"#,
        );
    }

    #[test]
    fn boolean_names_a_private_this_call() {
        assert_rule(
            &boolean(),
            r#"<?php
class Foo { private function go($a, $strict) {} public function run() { $this->go(1, true); } }"#,
            r#"<?php
class Foo { private function go($a, $strict) {} public function run() { $this->go(1, strict: true); } }"#,
        );
    }

    #[test]
    fn boolean_names_a_static_call_on_a_same_file_class() {
        assert_rule(
            &boolean(),
            r#"<?php
class Foo { public static function go($a, $strict) {} }
Foo::go(1, true);"#,
            r#"<?php
class Foo { public static function go($a, $strict) {} }
Foo::go(1, strict: true);"#,
        );
    }

    #[test]
    fn boolean_keeps_a_public_this_call_an_override_may_rename() {
        let source = r#"<?php
class Foo { public function go($a, $strict) {} public function run() { $this->go(1, true); } }"#;
        assert_rule(&boolean(), source, source);
    }

    #[test]
    fn boolean_keeps_an_unknown_callee() {
        let source = r#"<?php
$service->configure($value, true);
unknown($value, true);"#;
        assert_rule(&boolean(), source, source);
    }

    #[test]
    fn boolean_keeps_an_already_named_argument() {
        let source = r#"<?php
in_array($value, $array, strict: true);"#;
        assert_rule(&boolean(), source, source);
    }

    #[test]
    fn boolean_keeps_a_first_class_callable() {
        let source = r#"<?php
in_array(...);"#;
        assert_rule(&boolean(), source, source);
    }

    #[test]
    fn boolean_keeps_a_call_with_an_unpacked_argument() {
        let source = r#"<?php
function run($a, $b, ...$rest) {}
run('value', true, ...$rest);"#;
        assert_rule(&boolean(), source, source);
    }

    #[test]
    fn boolean_keeps_a_boolean_binding_to_a_variadic() {
        let source = r#"<?php
function run($a, ...$flags) {}
run('value', true);"#;
        assert_rule(&boolean(), source, source);
    }

    #[test]
    fn boolean_keeps_a_callee_tagged_no_named_arguments() {
        let source = r#"<?php
/** @no-named-arguments */
function run($value, $strict) {}
run($value, true);"#;
        assert_rule(&boolean(), source, source);
    }

    #[test]
    fn boolean_keeps_a_native_function_with_alternate_signatures() {
        let source = r#"<?php
session_set_save_handler(new \SessionHandler(), true);"#;
        assert_rule(&boolean(), source, source);
    }

    #[test]
    fn boolean_keeps_a_call_passing_more_arguments_than_parameters() {
        let source = r#"<?php
function run($value) {}
run(true, 1);"#;
        assert_rule(&boolean(), source, source);
    }

    #[test]
    fn boolean_drops_a_following_null_whose_parameter_defaults_to_null() {
        assert_rule(
            &boolean(),
            r#"<?php
class Foo { private function go($a, $strict, $type = null, $next = true) {} public function run() { $this->go(1, true, null, false); } }"#,
            r#"<?php
class Foo { private function go($a, $strict, $type = null, $next = true) {} public function run() { $this->go(1, strict: true, next: false); } }"#,
        );
    }

    #[test]
    fn boolean_drops_a_trailing_null_whose_parameter_defaults_to_null() {
        assert_rule(
            &boolean(),
            r#"<?php
function run($value, $strict, $type = null) {}
run($value, true, null);"#,
            r#"<?php
function run($value, $strict, $type = null) {}
run($value, strict: true);"#,
        );
    }

    #[test]
    fn boolean_names_a_following_null_when_the_callee_reads_its_arguments() {
        assert_rule(
            &boolean(),
            r#"<?php
function run($value, $strict, $type = null) { return func_get_args(); }
run($value, true, null);"#,
            r#"<?php
function run($value, $strict, $type = null) { return func_get_args(); }
run($value, strict: true, type: null);"#,
        );
    }

    #[test]
    fn boolean_names_a_following_null_whose_parameter_has_another_default() {
        assert_rule(
            &boolean(),
            r#"<?php
function run($value, $strict, $type = 'a') {}
run($value, true, null);"#,
            r#"<?php
function run($value, $strict, $type = 'a') {}
run($value, strict: true, type: null);"#,
        );
    }

    #[test]
    fn null_names_a_null_argument() {
        assert_rule(
            &null(),
            r#"<?php
array_column($rows, null, 'id');"#,
            r#"<?php
array_column($rows, column_key: null, index_key: 'id');"#,
        );
    }

    #[test]
    fn null_names_a_null_argument_of_a_same_file_function() {
        assert_rule(
            &null(),
            r#"<?php
function some_function($value, $default = 1) {}
some_function($value, null);"#,
            r#"<?php
function some_function($value, $default = 1) {}
some_function($value, default: null);"#,
        );
    }

    #[test]
    fn null_keeps_a_null_argument_whose_parameter_defaults_to_null() {
        let source = r#"<?php
function some_function($value, $default = null, $flag = 1) {}
some_function($value, null, 2);"#;
        assert_rule(&null(), source, source);
    }

    #[test]
    fn null_drops_a_later_null_whose_parameter_defaults_to_null() {
        assert_rule(
            &null(),
            r#"<?php
function some_function($value, $first = 1, $second = null, $third = 2) {}
some_function($value, null, null, 3);"#,
            r#"<?php
function some_function($value, $first = 1, $second = null, $third = 2) {}
some_function($value, first: null, third: 3);"#,
        );
    }

    #[test]
    fn null_keeps_a_boolean() {
        let source = r#"<?php
in_array($value, $array, true);"#;
        assert_rule(&null(), source, source);
    }

    #[test]
    fn signatures_names_arguments_to_a_final_class_declared_in_another_file() {
        assert_rule(
            &with_signatures(),
            r#"<?php
use App\Service;
function run(Service $service) { $service->configure($value, true); Service::create($value, true); new Service($value, true); }"#,
            r#"<?php
use App\Service;
function run(Service $service) { $service->configure($value, strict: true); Service::create($value, strict: true); new Service($value, strict: true); }"#,
        );
    }

    #[test]
    fn signatures_keeps_a_method_a_subclass_may_override() {
        let source = r#"<?php
use App\OpenService;
function run(OpenService $service) { $service->configure($value, true); }"#;
        assert_rule(&with_signatures(), source, source);
    }

    #[test]
    fn signatures_keeps_a_class_tagged_no_named_arguments() {
        let source = r#"<?php
use App\NoNamedService;
function run(NoNamedService $service) { $service->configure($value, true); }"#;
        assert_rule(&with_signatures(), source, source);
    }

    #[test]
    fn skips_below_php_80() {
        let source = "<?php\nin_array($value, $array, true);";
        assert_rule(&AddNameToArgument::boolean(Some(Version::new(7, 4))), source, source);
    }
}
