//! Adds a return type to a private method that delegates to other methods of
//! the same class, copying their declared native return types. A call to a
//! function, or to a static method of another class, declared in the same file
//! counts too when its type is made of builtin members only, and on PHP 8.0+ so
//! does a call to a native function whose signature is known. A return may
//! also yield a literal or a `self::` constant with a literal value, as long as
//! one return delegates. Returns of different types are joined into a union on
//! PHP 8.0+. Requires PHP 7.0+.
//!
//! With the project-wide signatures, a call to a static method of a named
//! class, or to a method of a parameter typed with one class and never
//! reassigned, takes the type that method declares, and a call to a function
//! of the project the type that function declares, its name resolved as PHP
//! resolves it. On PHP 8.0+ a method of a parameter typed with a known native
//! class takes its declared type too.
//!
//! [`AddPrivateMethodCallReturnType::function`] types functions instead, and
//! [`AddPrivateMethodCallReturnType::public_protected`] public and protected
//! methods no override or unknown ancestor blocks.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass, StmtClassConstList, StmtClassMethod, StmtFunction};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::is_first_class_callable;
use rustor_base::rule::internal::docblock::{self, doc_comment, function_leading_token, property_leading_token};
use rustor_base::rule::internal::funccall::single_name_part;
use rustor_base::rule::internal::infer;
use rustor_base::rule::internal::methodreturn::{
    add_types, always_returns, collect_returns, contains_yield, declared_return_type, expression_type, file_registry,
    is_written, merge_types, parameter_class, public_protected_gate, returns_untyped_this, scalar_parameter_types,
    type_identifier, type_text,
};
use rustor_base::rule::internal::nativefunction;
use rustor_base::rule::internal::nodeutil::{has_modifier, has_return_annotation, identifier_name, node_id, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::samefile::find_method;

#[derive(Default, Clone, Copy, PartialEq)]
enum Mode {
    #[default]
    Private,
    PublicProtected,
    Function,
}

/// Types methods, or functions, delegating to calls of a known return type.
#[derive(Default)]
pub struct AddPrivateMethodCallReturnType {
    php_version: Option<Version>,
    mode: Mode,
    class_registry: Option<Arc<Registry>>,
    signatures: Option<Arc<Collector>>,
}

impl AddPrivateMethodCallReturnType {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Option<Version>) -> Self {
        AddPrivateMethodCallReturnType {
            php_version,
            ..Self::default()
        }
    }

    /// Reads the methods of other classes from the project-wide signatures.
    pub fn with_collector(php_version: Option<Version>, signatures: Arc<Collector>) -> Self {
        AddPrivateMethodCallReturnType {
            php_version,
            signatures: Some(signatures),
            ..Self::default()
        }
    }

    /// Types public and protected methods, resolving the hierarchy against the
    /// registry so a parent declared in another file is read.
    /// Without a registry only same-file classes are visible.
    pub fn public_protected(
        php_version: Option<Version>,
        class_registry: Option<Arc<Registry>>,
        signatures: Option<Arc<Collector>>,
    ) -> Self {
        AddPrivateMethodCallReturnType {
            php_version,
            mode: Mode::PublicProtected,
            class_registry,
            signatures,
        }
    }

    /// Types functions instead of methods; a function cannot be overridden.
    pub fn function(php_version: Option<Version>, signatures: Option<Arc<Collector>>) -> Self {
        AddPrivateMethodCallReturnType {
            php_version,
            mode: Mode::Function,
            signatures,
            ..Self::default()
        }
    }

    fn below(&self, major: u64) -> bool {
        self.php_version
            .is_some_and(|version| version.less(&Version::new(major, 0)))
    }
}

impl Rule for AddPrivateMethodCallReturnType {
    fn name(&self) -> &'static str {
        match self.mode {
            Mode::Function => "add-function-call-return-type",
            Mode::PublicProtected => "add-public-protected-method-call-return-type",
            Mode::Private => "add-private-method-call-return-type",
        }
    }

    fn needles(&self) -> &'static [&'static str] {
        match self.mode {
            Mode::Private => &["private"],
            Mode::Function | Mode::PublicProtected => &[],
        }
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self.below(7) {
            return false;
        }
        if self.mode == Mode::Function {
            return self.type_functions(root, context);
        }

        let types = {
            let declarations = Declarations::collect(root);
            let own_registry;
            let accept: Box<dyn Fn(&StmtClassMethod<'a>) -> bool + '_> = match self.mode {
                Mode::PublicProtected => {
                    let class_registry = match &self.class_registry {
                        Some(class_registry) => class_registry.as_ref(),
                        None => {
                            own_registry = file_registry(root);
                            &own_registry
                        }
                    };
                    Box::new(public_protected_gate(root, class_registry))
                }
                _ => Box::new(|method: &StmtClassMethod<'a>| has_modifier(method, "private")),
            };

            let lazy = [OnceCell::new(), OnceCell::new()];
            let tree: &Node<'a> = root;
            let inferred = |documented: bool| {
                Rc::clone(lazy[usize::from(documented)].get_or_init(|| {
                    let infer = match documented {
                        true => infer::returned_members_documented,
                        false => infer::returned_members,
                    };
                    Rc::new(infer(
                        tree,
                        context,
                        self.class_registry.as_deref(),
                        self.signatures.as_deref(),
                    ))
                }))
            };
            let mut types = HashMap::new();
            inspect(root, &mut |node| {
                let (statements, in_trait) = match node {
                    Node::StmtClass(class) => (class.stmts.as_deref().unwrap_or_default(), false),
                    Node::StmtTrait(declaration) => (declaration.stmts.as_deref().unwrap_or_default(), true),
                    _ => return true,
                };
                let mut class_info = ClassInfo::collect(statements);
                if !in_trait {
                    class_info.fqn = resolved_name(node).map(str::to_string);
                }
                for statement in statements {
                    if let Node::StmtClassMethod(method) = statement
                        && method.return_type.is_none()
                        && !(in_trait && returns_untyped_this(method))
                        && accept(method)
                        && let Some(type_name) = self.method_type(method, &class_info, &declarations, &inferred)
                    {
                        types.insert(node_id(statement), type_name);
                    }
                }
                true
            });
            types
        };
        if types.is_empty() {
            return false;
        }
        add_types(context.arena, root, &types);
        true
    }
}

impl AddPrivateMethodCallReturnType {
    /// The type of a method whose every return is accounted for and one
    /// delegates; a method returning only literals is left to the literal
    /// rules.
    fn method_type(
        &self,
        method: &StmtClassMethod<'_>,
        class: &ClassInfo,
        declarations: &Declarations<'_, '_>,
        inferred: &dyn Fn(bool) -> Rc<HashMap<usize, infer::Members>>,
    ) -> Option<String> {
        let body = method.stmt.as_ref()?;
        let returns = collect_returns(body);
        // a generator's runtime return type is Generator, not what it returns
        if returns.is_empty() || contains_yield(body) {
            return None;
        }

        let mut type_names = Vec::with_capacity(returns.len());
        let mut delegates = false;
        let mut documented = false;
        let mut returns_bool_literal = false;
        for return_node in &returns {
            let expr = return_node.expr.as_ref()?;
            if let Some(method_name) = self_call_method_name(expr) {
                if let Some(type_name) = class.method_return_types.get(method_name) {
                    type_names.push(type_name.clone());
                    delegates = true;
                    continue;
                }
                // an inherited method is left to the inference below
                if class.declared_methods.contains(&method_name.to_lowercase()) {
                    return None;
                }
                if let Some(type_name) = self.inherited_static_type(class, method_name) {
                    type_names.push(type_name);
                    delegates = true;
                    continue;
                }
            }
            let delegated = declarations
                .external_call_type(expr)
                .or_else(|| self.function_call_type(expr))
                .or_else(|| self.signature_call_type(expr, Some(method)))
                .or_else(|| self.native_call_type(expr, Some(method)))
                .or_else(|| self.call_user_func_type(expr, method, class))
                .or_else(|| self.inferred_call_type(expr, &|| inferred(false)))
                .or_else(|| {
                    let type_name = self.inferred_call_type(expr, &|| inferred(true))?;
                    documented = true;
                    Some(type_name)
                });
            if let Some(type_name) = delegated {
                type_names.push(type_name);
                delegates = true;
                continue;
            }
            match bool_literal(expr) {
                Some(literal) => {
                    returns_bool_literal = true;
                    type_names.push(literal);
                }
                None => type_names.push(class.literal_type(expr)?),
            }
        }
        // Rector's rule takes no `true` or `false`; with a receiver typed natively the bool rule types it
        if !delegates || (documented && returns_bool_literal) {
            return None;
        }
        if returns_bool_literal {
            type_names = self.fold_bool_literals(type_names);
        }
        let merged = merge_normalized(&type_names, self.php_version.as_ref())?;
        always_returns(body).then_some(merged)
    }

    /// One of `true` and `false` stays itself next to another type, as Rector's union rule types it; both join
    /// into `bool` where the last of them stood, as PHPStan joins them.
    fn fold_bool_literals(&self, type_names: Vec<String>) -> Vec<String> {
        let is_literal = |part: &str| part == "true" || part == "false";
        let parts: Vec<String> = type_names
            .iter()
            .flat_map(|type_name| type_name.split('|'))
            .map(str::to_string)
            .collect();
        let has = |name: &str| parts.iter().any(|part| part == name);
        let other = parts.iter().any(|part| !is_literal(part) && part != "bool");
        let true_allowed = !self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 2)));
        if !other || has("bool") || (has("true") && !has("false") && !true_allowed) {
            let widen = |name: String| if is_literal(&name) { "bool".to_string() } else { name };
            return type_names.into_iter().map(widen).collect();
        }
        if !(has("true") && has("false")) {
            return type_names;
        }
        let last = parts.iter().rposition(|part| is_literal(part));
        let mut folded = Vec::new();
        for (position, part) in parts.into_iter().enumerate() {
            if Some(position) == last {
                folded.push("bool".to_string());
            } else if !is_literal(&part) {
                folded.push(part);
            }
        }
        folded
    }

    /// The class declaring an inherited method that returns `static` or `self`: Rector reads the type where the
    /// method is declared, not on the class calling it.
    fn inherited_static_type(&self, class: &ClassInfo, method_name: &str) -> Option<String> {
        if self.below(8) {
            return None;
        }
        let (owner, declared) = self
            .signatures
            .as_ref()?
            .inherited_method(class.fqn.as_deref()?, method_name)?;
        let returned = &declared.return_type.source;
        (!declared.by_reference_return
            && ["static", "self"]
                .iter()
                .any(|name| returned.eq_ignore_ascii_case(name)))
        .then(|| format!("\\{}", owner.trim_start_matches('\\')))
    }

    /// Types every untyped function whose returns all delegate to a call of a
    /// known return type.
    fn type_functions<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut types: HashMap<usize, String> = HashMap::new();
        {
            let declarations = Declarations::collect(root);
            inspect(root, &mut |node| {
                if let Node::StmtFunction(function) = node
                    && let Some(type_name) = self.function_type(function, &declarations)
                {
                    types.insert(node_id(node), type_name);
                }
                true
            });
        }
        if types.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            let node_address = node_id(node);
            if let Node::StmtFunction(function) = node
                && let Some(type_name) = types.get(&node_address)
            {
                function.return_type = Some(type_identifier(context.arena, type_name));
            }
            true
        });
        true
    }

    fn function_type(&self, function: &StmtFunction<'_>, declarations: &Declarations<'_, '_>) -> Option<String> {
        if function.return_type.is_some()
            || function.ampersand_tkn.is_some()
            || has_return_annotation(function_leading_token(function))
        {
            return None;
        }
        let statements = function.stmts.as_deref().unwrap_or_default();
        let returns: Vec<_> = statements.iter().flat_map(collect_returns).collect();
        if returns.is_empty() || !statements.last().is_some_and(always_returns) || statements.iter().any(contains_yield)
        {
            return None;
        }
        let mut type_names = Vec::with_capacity(returns.len());
        for return_node in &returns {
            let expr = return_node.expr.as_ref()?;
            let type_name = declarations
                .external_call_type(expr)
                .or_else(|| self.function_call_type(expr))
                .or_else(|| self.signature_call_type(expr, None))
                .or_else(|| self.native_call_type(expr, None))?;
            type_names.push(type_name);
        }
        merge_normalized(&type_names, self.php_version.as_ref())
    }

    /// Types a call whose receiver [`infer`] resolves, from the return type its method declares.
    fn inferred_call_type(
        &self,
        expr: &Node<'_>,
        inferred: &dyn Fn() -> Rc<HashMap<usize, infer::Members>>,
    ) -> Option<String> {
        if !matches!(expr, Node::ExprMethodCall(_) | Node::ExprStaticCall(_)) || self.below(8) {
            return None;
        }
        infer::type_text(inferred().get(&std::ptr::from_ref(expr).addr())?)
    }

    /// `mixed` for `call_user_func()` or `call_user_func_array()` of a property or a parameter, as PHPStan reads
    /// its callable; a docblock naming what the callable returns is left alone, Rector would read it.
    fn call_user_func_type(&self, expr: &Node<'_>, method: &StmtClassMethod<'_>, class: &ClassInfo) -> Option<String> {
        let Node::ExprFunctionCall(call) = expr else {
            return None;
        };
        let name = text(single_name_part(call.function.as_ref())?.value).to_lowercase();
        if self.below(8) || !["call_user_func", "call_user_func_array"].contains(&name.as_str()) {
            return None;
        }
        let Some(Node::Argument(argument)) = call.args.as_deref().and_then(<[_]>::first) else {
            return None;
        };
        if argument.name.is_some() || argument.variadic_tkn.is_some() {
            return None;
        }
        let mut callable = argument.expr.as_ref()?;
        if let Node::ExprArrayDimFetch(fetch) = callable {
            callable = fetch.var.as_ref()?;
        }
        let doc_line = match callable {
            Node::ExprPropertyFetch(fetch) if fetch.var.as_ref().is_some_and(is_this_variable) => {
                let property = identifier_name(fetch.prop.as_ref())?;
                let doc = class.property_docs.get(property)?;
                doc.lines().find(|line| line.contains("@var")).unwrap_or("").to_string()
            }
            Node::ExprVariable(variable) => {
                let name = identifier_name(variable.name.as_ref())?;
                if !method_parameter_names(method).contains(&name) {
                    return None;
                }
                let doc = doc_comment(docblock::leading_token(method)).map_or("", |(_, doc)| doc);
                doc.lines()
                    .find(|line| line.contains("@param") && line.contains(name))
                    .unwrap_or("")
                    .to_string()
            }
            _ => return None,
        };
        (!declares_callable_return(&doc_line)).then(|| "mixed".to_string())
    }

    /// Types a call to a native function from its PHP 8.0+ signature; below
    /// PHP 8.0 native functions may return null on bad input instead. The signature is read, not the type of the
    /// call: `pathinfo()` with a flag is the union, as in Rector.
    fn native_call_type(&self, expr: &Node<'_>, method: Option<&StmtClassMethod<'_>>) -> Option<String> {
        if self.below(8) {
            return None;
        }
        abs_of_number_parameter(expr, method)
            .or_else(|| nativefunction::union_return_type(expr).map(str::to_string))
            .or_else(|| nativefunction::return_type(expr).map(str::to_string))
    }

    /// Types a call to a function of another scanned file from the return type
    /// the project-wide signatures declare for it, resolved as PHP resolves the
    /// name; a class member of the union another one extends is left out.
    fn function_call_type(&self, expr: &Node<'_>) -> Option<String> {
        let signatures = self.signatures.as_ref()?;
        let Node::ExprFunctionCall(call) = expr else {
            return None;
        };
        if is_first_class_callable(call.args.as_deref().unwrap_or_default()) {
            return None;
        }
        let declared = signatures.called_function(call.function.as_ref()?)?;
        if declared.by_reference_return {
            return None;
        }
        let type_name = &declared.return_type.source;
        let blocked = type_name.is_empty()
            || type_name
                .strip_prefix('?')
                .unwrap_or(type_name)
                .split('|')
                .any(|member| matches!(member.to_lowercase().as_str(), "static" | "void" | "never"));
        (!blocked).then(|| signatures.absorb_subtypes(type_name))
    }

    /// Types a call to a static method of a named class, or to a method of a
    /// parameter typed with one class and never reassigned, from the return
    /// type the project-wide signatures declare for it.
    fn signature_call_type(&self, expr: &Node<'_>, method: Option<&StmtClassMethod<'_>>) -> Option<String> {
        let signatures = self.signatures.as_ref()?;
        let (class_name, method_name, is_static) = match expr {
            Node::ExprStaticCall(call) => {
                let class = call.class.as_ref()?;
                if !matches!(
                    class,
                    Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)
                ) || is_self_or_static(class)
                    || is_parent(class)
                    || is_first_class_callable(call.args.as_deref().unwrap_or_default())
                {
                    return None;
                }
                let class_name = resolved_name(class)?.to_string();
                (class_name, identifier_value(call.call.as_ref())?, true)
            }
            Node::ExprMethodCall(call) => {
                let method = method?;
                if is_first_class_callable(call.args.as_deref().unwrap_or_default()) {
                    return None;
                }
                let class_name = parameter_class(method, call.var.as_ref()?)?.to_string();
                (class_name, identifier_value(call.method.as_ref())?, false)
            }
            _ => return None,
        };

        let Some(declared) = signatures.declared_method(&class_name, method_name) else {
            if !is_static && !self.below(8) {
                return nativefunction::method_return_type(&class_name, method_name).map(str::to_string);
            }
            return None;
        };
        if declared.by_reference_return {
            return None;
        }
        if is_static && declared.is_static && declared.return_type.source.eq_ignore_ascii_case("static") {
            return Some(format!("\\{}", class_name.strip_prefix('\\').unwrap_or(&class_name)));
        }
        let type_name = &declared.return_type.source;
        if type_name.is_empty() {
            return None;
        }
        let blocked = type_name
            .strip_prefix('?')
            .unwrap_or(type_name)
            .split('|')
            .any(|member| matches!(member.to_lowercase().as_str(), "static" | "void" | "never"));
        (!blocked).then(|| type_name.clone())
    }
}

/// Merges types as PHPStan normalizes their union: `bool` absorbs `false` and
/// `null` goes last.
fn merge_normalized(type_names: &[String], php_version: Option<&Version>) -> Option<String> {
    let is_member = |type_name: &str, member: &str| {
        type_name
            .trim_start_matches('?')
            .split('|')
            .any(|part| part.eq_ignore_ascii_case(member))
    };
    let type_names: Vec<String> = if type_names.iter().any(|type_name| is_member(type_name, "bool")) {
        type_names
            .iter()
            .map(|type_name| {
                let parts: Vec<&str> = type_name
                    .split('|')
                    .filter(|part| !part.eq_ignore_ascii_case("false"))
                    .collect();
                parts.join("|")
            })
            .filter(|type_name| !type_name.is_empty())
            .collect()
    } else {
        type_names.to_vec()
    };
    let merged = merge_types(&type_names, php_version)?;
    if !merged.contains('|') {
        return Some(merged);
    }
    let (nulls, mut members): (Vec<&str>, Vec<&str>) =
        merged.split('|').partition(|part| part.eq_ignore_ascii_case("null"));
    members.extend(nulls);
    Some(members.join("|"))
}

/// Types `abs($parameter)` of a parameter declared `int` or `float` and never
/// reassigned as that type, as PHPStan narrows abs() by its argument.
fn abs_of_number_parameter(expr: &Node<'_>, method: Option<&StmtClassMethod<'_>>) -> Option<String> {
    let (Node::ExprFunctionCall(call), Some(method)) = (expr, method) else {
        return None;
    };
    let [Node::Argument(argument)] = call.args.as_deref().unwrap_or_default() else {
        return None;
    };
    if !single_name_part(call.function.as_ref()).is_some_and(|part| text(part.value).eq_ignore_ascii_case("abs")) {
        return None;
    }
    if argument.variadic_tkn.is_some() || argument.placeholder_tkn.is_some() {
        return None;
    }
    let Some(Node::ExprVariable(variable)) = &argument.expr else {
        return None;
    };
    let name = identifier_name(variable.name.as_ref())?;
    if method.stmt.as_ref().is_some_and(|body| is_written(body, name)) {
        return None;
    }
    let type_name = scalar_parameter_types(method.params.as_deref()).remove(name)?;
    (type_name == "int" || type_name == "float").then_some(type_name)
}

/// `true` or `false`, lowercased, when the expression is one of them.
fn bool_literal(expr: &Node<'_>) -> Option<String> {
    let Node::ExprConstFetch(fetch) = expr else {
        return None;
    };
    let name = text(single_name_part(fetch.r#const.as_ref())?.value).to_ascii_lowercase();
    ["true", "false"].contains(&name.as_str()).then_some(name)
}

fn is_parent(node: &Node<'_>) -> bool {
    trailing_name(node).is_some_and(|name| name.eq_ignore_ascii_case("parent"))
}

/// The functions and classes declared unconditionally at the top level of the
/// file, by lowercased fully qualified name, so a call naming one is known to
/// reach it.
struct Declarations<'t, 'a> {
    functions: HashMap<String, &'t StmtFunction<'a>>,
    classes: HashMap<String, &'t StmtClass<'a>>,
}

impl<'t, 'a> Declarations<'t, 'a> {
    fn collect(root: &'t Node<'a>) -> Self {
        let mut declarations = Declarations {
            functions: HashMap::new(),
            classes: HashMap::new(),
        };
        let Node::Root(file) = root else {
            return declarations;
        };
        let top_level = file.stmts.as_deref().unwrap_or_default();
        let namespaced = top_level.iter().flat_map(|statement| match statement {
            Node::StmtNamespace(namespace) => namespace.stmts.as_deref().unwrap_or_default(),
            _ => &[],
        });
        for statement in top_level.iter().chain(namespaced) {
            match statement {
                Node::StmtFunction(function) => {
                    if let Some(name) = resolved_name(statement) {
                        declarations.functions.insert(name.to_lowercase(), function);
                    }
                }
                Node::StmtClass(class) => {
                    if let Some(name) = resolved_name(statement) {
                        declarations.classes.insert(name.to_lowercase(), class);
                    }
                }
                _ => {}
            }
        }
        declarations
    }

    /// Types a call to a function, or to a static method of a named class,
    /// declared in this file, from its declared return type. Only a type made
    /// of builtin members is copied: a class name in it would be written
    /// relative to the callee's namespace and imports, not the caller's.
    fn external_call_type(&self, expr: &Node<'_>) -> Option<String> {
        let return_type = match expr {
            Node::ExprFunctionCall(call) => {
                let name = resolved_name(call.function.as_ref()?)?;
                if is_first_class_callable(call.args.as_deref().unwrap_or_default()) {
                    return None;
                }
                declared_return_type(self.functions.get(&name.to_lowercase())?.return_type.as_ref())?
            }
            Node::ExprStaticCall(call) => {
                let class = call.class.as_ref()?;
                let class_name = resolved_name(class)?;
                if is_self_or_static(class) || is_first_class_callable(call.args.as_deref().unwrap_or_default()) {
                    return None;
                }
                let method_name = identifier_value(call.call.as_ref())?;
                let class = self.classes.get(&class_name.to_lowercase()).copied();
                let method = find_method(class, method_name)?;
                if !has_modifier(method, "static") {
                    return None;
                }
                declared_return_type(method.return_type.as_ref())?
            }
            _ => return None,
        };
        let type_name = type_text(return_type)?;
        is_builtin_type(&type_name).then_some(type_name)
    }
}

/// Whether every member of a type text is a builtin type a returned value can
/// have.
fn is_builtin_type(type_name: &str) -> bool {
    type_name
        .strip_prefix('?')
        .unwrap_or(type_name)
        .split('|')
        .all(|member| {
            matches!(
                member.to_lowercase().as_str(),
                "int"
                    | "float"
                    | "string"
                    | "bool"
                    | "false"
                    | "true"
                    | "array"
                    | "null"
                    | "mixed"
                    | "iterable"
                    | "object"
            )
        })
}

/// One class declaration with the native return type of each of its methods,
/// keyed by method name, and the literal type of each of its constants.
struct ClassInfo {
    /// The fully qualified name of a named class, none for a trait.
    fqn: Option<String>,
    method_return_types: HashMap<String, String>,
    /// Every method the class declares, lowercased.
    declared_methods: HashSet<String>,
    constant_types: HashMap<String, String>,
    /// The doc comment of each property, by name without `$`.
    property_docs: HashMap<String, String>,
}

impl ClassInfo {
    fn collect(statements: &[Node<'_>]) -> Self {
        let mut info = ClassInfo {
            fqn: None,
            method_return_types: HashMap::new(),
            declared_methods: HashSet::new(),
            constant_types: HashMap::new(),
            property_docs: HashMap::new(),
        };
        for statement in statements {
            match statement {
                Node::StmtClassConstList(constants) => add_constant_types(constants, &mut info.constant_types),
                Node::StmtPropertyList(list) => {
                    let doc = doc_comment(property_leading_token(list)).map_or("", |(_, doc)| doc);
                    for property in list.props.iter().flatten() {
                        if let Node::StmtProperty(property) = property
                            && let Some(Node::ExprVariable(variable)) = &property.var
                            && let Some(name) = identifier_name(variable.name.as_ref())
                        {
                            info.property_docs
                                .insert(name.trim_start_matches('$').to_string(), doc.to_string());
                        }
                    }
                }
                Node::StmtClassMethod(method) => {
                    if let Some(name) = identifier_value(method.name.as_ref()) {
                        info.declared_methods.insert(name.to_lowercase());
                    }
                    let (Some(return_type), Some(name)) = (
                        declared_return_type(method.return_type.as_ref()),
                        identifier_value(method.name.as_ref()),
                    ) else {
                        continue;
                    };
                    // void and never cannot be the type of a returned expression
                    let Some(type_name) = type_text(return_type) else {
                        continue;
                    };
                    if type_name.eq_ignore_ascii_case("void") || type_name.eq_ignore_ascii_case("never") {
                        continue;
                    }
                    info.method_return_types.insert(name.to_string(), type_name);
                }
                _ => {}
            }
        }
        info
    }

    /// Types a returned literal - an int, float, string, bool or array - or a
    /// `self::` constant this class declares with such a value.
    fn literal_type(&self, expr: &Node<'_>) -> Option<String> {
        if let Node::ExprClassConstFetch(fetch) = expr {
            let constant_name = identifier_value(fetch.r#const.as_ref())?;
            if !fetch.class.as_ref().is_some_and(is_self) {
                return None;
            }
            return self.constant_types.get(constant_name).cloned();
        }
        // Rector reads a literal on its own, an expression like `!$a` is no literal
        if !matches!(
            expr,
            Node::ScalarString(_) | Node::ScalarLnumber(_) | Node::ScalarDnumber(_) | Node::ExprArray(_)
        ) {
            return None;
        }
        scalar_literal_type(expr)
    }
}

fn scalar_literal_type(expr: &Node<'_>) -> Option<String> {
    let type_name = expression_type(expr)?;
    matches!(type_name, "int" | "float" | "string" | "bool" | "array").then(|| type_name.to_string())
}

/// Records the literal type of each constant's value.
fn add_constant_types(constants: &StmtClassConstList<'_>, constant_types: &mut HashMap<String, String>) {
    for constant in constants.consts.iter().flatten() {
        let Node::StmtConstant(constant) = constant else {
            continue;
        };
        let Some(name) = identifier_value(constant.name.as_ref()) else {
            continue;
        };
        if let Some(type_name) = constant.expr.as_ref().and_then(scalar_literal_type) {
            constant_types.insert(name.to_string(), type_name);
        }
    }
}

/// The method name of a same-object or same-class call - `$this->name()`,
/// `self::name()` or `static::name()` - the only calls that resolve to a
/// method of the enclosing class.
fn self_call_method_name<'a>(expr: &Node<'a>) -> Option<&'a str> {
    match expr {
        Node::ExprMethodCall(call) => {
            if !call.var.as_ref().is_some_and(is_this_variable) {
                return None;
            }
            identifier_value(call.method.as_ref())
        }
        Node::ExprStaticCall(call) => {
            if !call.class.as_ref().is_some_and(is_self_or_static) {
                return None;
            }
            identifier_value(call.call.as_ref())
        }
        _ => None,
    }
}

/// The names of the method's parameters, with `$`.
fn method_parameter_names<'a>(method: &StmtClassMethod<'a>) -> Vec<&'a str> {
    method
        .params
        .iter()
        .flatten()
        .filter_map(|parameter| match parameter {
            Node::Parameter(parameter) => match &parameter.var {
                Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// Whether a doc line types a callable or a Closure with what it returns, besides `mixed`.
fn declares_callable_return(line: &str) -> bool {
    let lowered = line.to_lowercase();
    ["callable(", "closure("].iter().any(|signature| {
        lowered.match_indices(signature).any(|(index, _)| {
            let rest = &lowered[index + signature.len()..];
            let Some(close) = rest.find(')') else {
                return false;
            };
            let after = rest[close + 1..].trim_start();
            after
                .strip_prefix(':')
                .is_some_and(|returned| !returned.trim_start().starts_with("mixed"))
        })
    })
}

fn is_this_variable(node: &Node<'_>) -> bool {
    let Node::ExprVariable(variable) = node else {
        return false;
    };
    identifier_value(variable.name.as_ref()) == Some("$this")
}

/// Whether a class reference is `self`, which unlike `static` always names the
/// class the code is written in.
fn is_self(node: &Node<'_>) -> bool {
    let Node::Name(name) = node else {
        return false;
    };
    matches!(name.parts.as_deref(), Some([Node::NamePart(part)]) if text(part.value).eq_ignore_ascii_case("self"))
}

fn is_self_or_static(node: &Node<'_>) -> bool {
    // `self` parses as a Name, `static` as an Identifier
    if let Some(name) = identifier_value(Some(node)) {
        return name == "self" || name == "static";
    }
    trailing_name(node).is_some_and(|name| name == "self" || name == "static")
}

fn identifier_value<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    identifier_name(node)
}

fn trailing_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    let Node::Name(name) = node else {
        return None;
    };
    match name.parts.as_deref()?.last()? {
        Node::NamePart(part) => Some(text(part.value)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::version::Version;

    use super::AddPrivateMethodCallReturnType;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::{assert_rule, with_root};

    /// A class where handle() delegates and build() carries build_type.
    fn handle(body: &str, build_type: &str) -> String {
        handle_typed(body, build_type, "")
    }

    /// handle plus an expected return type on handle().
    fn handle_typed(body: &str, build_type: &str, handle_type: &str) -> String {
        format!(
            "<?php\nclass Repository\n{{\n    private function handle($x){handle_type}\n    {{\n        {body}\n    }}\n\n    private function build($x){build_type}\n    {{\n        return [];\n    }}\n}}"
        )
    }

    fn check(source: &str, expected: &str) {
        assert_rule(&AddPrivateMethodCallReturnType::new(), source, expected);
    }

    #[test]
    fn types_from_a_delegated_this_call() {
        check(
            &handle("return $this->build($x);", ": array"),
            &handle_typed("return $this->build($x);", ": array", ": array"),
        );
    }

    #[test]
    fn types_from_a_self_call() {
        check(
            &handle("return self::build($x);", ": array"),
            &handle_typed("return self::build($x);", ": array", ": array"),
        );
    }

    #[test]
    fn keeps_false_next_to_a_call_type() {
        let body = "if ($x) { return false; }\n        return $this->build($x);";
        check(
            &handle(body, ": string"),
            &handle_typed(body, ": string", ": false|string"),
        );
        let body = "if ($x) { return false; }\n        return $this->build($x);";
        check(&handle(body, ": bool"), &handle_typed(body, ": bool", ": bool"));
        let body =
            "if ($x) { return false; }\n        if ($x === 1) { return true; }\n        return $this->build($x);";
        check(
            &handle(body, ": string"),
            &handle_typed(body, ": string", ": bool|string"),
        );
    }

    #[test]
    fn joins_true_and_false_into_bool_where_the_last_stood() {
        let body = "if ($x) { return true; }\n        return $this->build($x);";
        check(
            &handle(body, ": int|false"),
            &handle_typed(body, ": int|false", ": int|bool"),
        );
    }

    #[test]
    fn types_from_a_static_call() {
        check(
            &handle("return static::build($x);", ": array"),
            &handle_typed("return static::build($x);", ": array", ": array"),
        );
    }

    #[test]
    fn copies_a_class_return_type() {
        check(
            &handle("return $this->build($x);", ": Money"),
            &handle_typed("return $this->build($x);", ": Money", ": Money"),
        );
    }

    #[test]
    fn leaves_untouched_when_target_has_no_return_type() {
        let source = handle("return $this->build($x);", "");
        check(&source, &source);
    }

    #[test]
    fn leaves_an_external_object_call_untouched() {
        let source = handle("return $this->service->build($x);", ": array");
        check(&source, &source);
    }

    #[test]
    fn leaves_a_scalar_return_untouched() {
        let source = handle("return 5;", ": array");
        check(&source, &source);
    }

    #[test]
    fn leaves_a_negation_next_to_a_call_untouched() {
        let source = handle(
            "if ($x) {\n            return ! $this->build($x);\n        }\n        return $this->build($x);",
            ": bool",
        );
        check(&source, &source);
    }

    #[test]
    fn skips_a_void_target() {
        let source = handle("return $this->build($x);", ": void");
        check(&source, &source);
    }

    #[test]
    fn leaves_untyped_when_a_path_falls_through() {
        let source = handle("if ($x) { return $this->build($x); }", ": array");
        check(&source, &source);
    }

    /// Rector's skip_never_type fixture: a never-returning call has no value to return.
    const NEVER_CALLS: &str = "<?php\nfinal class SkipNeverType\n{\n    public function run()\n    {\n        return $this->deny();\n    }\n\n    public function withCondition(bool $isAdmin)\n    {\n        if ($isAdmin) {\n            return $this->deny();\n        }\n\n        return self::denyStatically();\n    }\n\n    private function deny(): never\n    {\n        throw new \\RuntimeException();\n    }\n\n    private static function denyStatically(): never\n    {\n        throw new \\RuntimeException();\n    }\n}";

    #[test]
    fn skips_a_never_returning_call() {
        check_public_protected(NEVER_CALLS, NEVER_CALLS);
        let private = NEVER_CALLS.replace("public function", "private function");
        check(&private, &private);
        let source = handle("return $this->build($x);", ": never");
        check(&source, &source);
    }

    /// A class whose given method delegates to build(), followed by any other
    /// declarations.
    fn public_handle(method: &str, others: &str) -> String {
        format!(
            "<?php\nclass Repository\n{{\n    {method}\n    {{\n        return $this->build();\n    }}\n\n    private function build(): array\n    {{\n        return [];\n    }}\n}}\n{others}"
        )
    }

    fn check_public_protected(source: &str, expected: &str) {
        assert_rule(
            &AddPrivateMethodCallReturnType::public_protected(None, None, None),
            source,
            expected,
        );
    }

    #[test]
    fn public_protected_types_a_public_method() {
        check_public_protected(
            &public_handle("public function handle()", ""),
            &public_handle("public function handle(): array", ""),
        );
    }

    #[test]
    fn public_protected_types_a_protected_method() {
        check_public_protected(
            &public_handle("protected function handle()", ""),
            &public_handle("protected function handle(): array", ""),
        );
    }

    #[test]
    fn public_protected_leaves_a_private_method_to_the_private_rule() {
        let source = public_handle("private function handle()", "");
        check_public_protected(&source, &source);
    }

    #[test]
    fn public_protected_types_a_method_a_subclass_overrides() {
        let child = "class Child extends Repository { public function handle() { return 1; } }";
        check_public_protected(
            &public_handle("public function handle()", child),
            &public_handle("public function handle(): array", child),
        );
    }

    #[test]
    fn public_protected_leaves_a_magic_method_untouched() {
        let source = public_handle("public function __get($name)", "");
        check_public_protected(&source, &source);
    }

    #[test]
    fn public_protected_types_invoke_which_may_declare_any_return_type() {
        check_public_protected(
            &public_handle("public function __invoke()", ""),
            &public_handle("public function __invoke(): array", ""),
        );
    }

    #[test]
    fn public_protected_leaves_a_method_of_a_class_with_an_unknown_parent_untouched() {
        let source = public_handle("public function handle()", "").replacen(
            "class Repository",
            "class Repository extends \\Acme\\Missing",
            1,
        );
        check_public_protected(&source, &source);
    }

    #[test]
    fn public_protected_types_a_test_method_of_a_phpunit_test_case_which_test_case_does_not_declare() {
        let extend = |source: String| {
            source.replacen(
                "class Repository",
                "class Repository extends \\PHPUnit\\Framework\\TestCase",
                1,
            )
        };
        check_public_protected(
            &extend(public_handle("public function testHandle()", "")),
            &extend(public_handle("public function testHandle(): array", "")),
        );
    }

    #[test]
    fn public_protected_types_a_method_no_native_ancestor_declares() {
        for class in [
            "class Repository extends \\ArrayObject",
            "class Repository implements \\Countable",
        ] {
            let source = public_handle("public function handle()", "").replacen("class Repository", class, 1);
            let expected = public_handle("public function handle(): array", "").replacen("class Repository", class, 1);
            check_public_protected(&source, &expected);
        }
    }

    #[test]
    fn public_protected_leaves_a_method_of_an_abstract_class_or_a_native_parent_untouched() {
        let sources = [
            public_handle("public function handle()", "").replacen("class Repository", "abstract class Repository", 1),
            public_handle("public function getArrayCopy()", "").replacen(
                "class Repository",
                "class Repository extends \\ArrayObject",
                1,
            ),
        ];
        for source in sources {
            check_public_protected(&source, &source);
        }
    }

    /// A class whose handle() returns per body, beside a constant and two typed
    /// methods to delegate to.
    fn delegating(body: &str, build_type: &str, name_type: &str, handle_type: &str) -> String {
        format!(
            "<?php\nclass Repository\n{{\n    const NUMBER = 0;\n\n    private function handle($x){handle_type}\n    {{\n        {body}\n    }}\n\n    private function build(): {build_type}\n    {{\n    }}\n\n    private function name(): {name_type}\n    {{\n    }}\n}}"
        )
    }

    fn check_merge(php_version: Option<Version>, body: &str, build_type: &str, name_type: &str, handle_type: &str) {
        assert_rule(
            &AddPrivateMethodCallReturnType::with_version(php_version),
            &delegating(body, build_type, name_type, ""),
            &delegating(body, build_type, name_type, handle_type),
        );
    }

    /// Name, PHP version, body, build() type, name() type, expected handle() type.
    type MergeCase = (
        &'static str,
        Option<Version>,
        &'static str,
        &'static str,
        &'static str,
        &'static str,
    );

    const TWO_CALLS: &str = "if ($x) { return $this->build(); } return $this->name();";

    #[test]
    fn merges_return_types() {
        let php74 = Some(Version::new(7, 4));
        let cases: [MergeCase; 16] = [
            (
                "joins different types into a union",
                None,
                TWO_CALLS,
                "array",
                "string",
                ": array|string",
            ),
            (
                "flattens nullable types in order",
                None,
                TWO_CALLS,
                "?int",
                "?string",
                ": int|string|null",
            ),
            (
                "merges overlapping unions",
                None,
                TWO_CALLS,
                "int|string",
                "float|string",
                ": int|string|float",
            ),
            (
                "copies one nullable type as written",
                None,
                "if ($x) { return $this->build(); } return self::build();",
                "?int",
                "string",
                ": ?int",
            ),
            (
                "types a literal returned beside a call",
                None,
                "if ($x) { return 0; } return $this->build();",
                "int",
                "string",
                ": int",
            ),
            (
                "types a self constant returned beside a call",
                None,
                "if ($x) { return self::NUMBER; } return $this->build();",
                "int",
                "string",
                ": int",
            ),
            (
                "joins a literal and a call of different types",
                None,
                "if ($x) { return 'none'; } return $this->build();",
                "int",
                "string",
                ": string|int",
            ),
            (
                "leaves different types below PHP 8.0 untouched",
                php74,
                TWO_CALLS,
                "array",
                "string",
                "",
            ),
            (
                "lets bool absorb false",
                None,
                TWO_CALLS,
                "bool",
                "int|false",
                ": bool|int",
            ),
            (
                "lets bool absorb false listed before it",
                None,
                TWO_CALLS,
                "string|false",
                "bool",
                ": string|bool",
            ),
            (
                "leaves two class names untouched",
                None,
                TWO_CALLS,
                "Money",
                "\\App\\Money",
                "",
            ),
            (
                "leaves mixed beside another type untouched",
                None,
                TWO_CALLS,
                "mixed",
                "string",
                "",
            ),
            (
                "leaves an intersection beside another type untouched",
                None,
                TWO_CALLS,
                "Countable&Traversable",
                "array",
                "",
            ),
            (
                "leaves a static constant untouched",
                None,
                "if ($x) { return static::NUMBER; } return $this->build();",
                "int",
                "string",
                "",
            ),
            (
                "leaves a null literal untouched",
                None,
                "if ($x) { return null; } return $this->build();",
                "int",
                "string",
                "",
            ),
            (
                "leaves only literals to the literal rules",
                None,
                "if ($x) { return 0; } return self::NUMBER;",
                "int",
                "string",
                "",
            ),
        ];
        for (_, php_version, body, build_type, name_type, handle_type) in cases {
            check_merge(php_version, body, build_type, name_type, handle_type);
        }
    }

    /// A namespaced class whose handle() returns per body, followed by the
    /// other declarations of the file.
    fn calling_out(body: &str, others: &str, handle_type: &str) -> String {
        format!(
            "<?php\nnamespace App;\n\nclass Repository\n{{\n    private function handle(){handle_type}\n    {{\n        {body}\n    }}\n}}\n\n{others}"
        )
    }

    #[test]
    fn types_calls_to_declarations_of_the_file() {
        let cases: [(&str, &str, &str, &str); 7] = [
            (
                "types a call to a function of the file",
                "return isReady();",
                "function isReady(): bool { return true; }",
                ": bool",
            ),
            (
                "types a static call to another class of the file",
                "return Numbers::first();",
                "class Numbers { public static function first(): ?int { return 1; } }",
                ": ?int",
            ),
            (
                "leaves a function returning a class name untouched",
                "return build();",
                "function build(): Money { return new Money(); }",
                "",
            ),
            (
                "leaves a non-static method called statically untouched",
                "return Numbers::first();",
                "class Numbers { public function first(): int { return 1; } }",
                "",
            ),
            (
                "leaves a function the file does not declare untouched",
                "return isReady();",
                "",
                "",
            ),
            (
                "leaves a conditionally declared function untouched",
                "return isReady();",
                "if (true) { function isReady(): bool { return true; } }",
                "",
            ),
            (
                "leaves a first-class callable untouched",
                "return isReady(...);",
                "function isReady(): bool { return true; }",
                "",
            ),
        ];
        for (_, body, others, handle_type) in cases {
            check(&calling_out(body, others, ""), &calling_out(body, others, handle_type));
        }
    }

    #[test]
    fn types_native_function_calls() {
        let php74 = Some(Version::new(7, 4));
        let cases: [(&str, Option<Version>, &str, &str); 7] = [
            (
                "types a native function declaring one type",
                None,
                "return strlen('value');",
                ": int",
            ),
            (
                "types a native function declaring a union",
                None,
                "return strpos('file.php', '.');",
                ": int|false",
            ),
            (
                "types pathinfo() with a flag from its signature",
                None,
                "return pathinfo('file.php', PATHINFO_EXTENSION);",
                ": array|string",
            ),
            (
                "joins a native call with a typed method call",
                None,
                "if ($x) { return ob_get_clean(); } return $this->build();",
                ": string|false|int",
            ),
            (
                "leaves a native call below PHP 8.0 untouched",
                php74,
                "return strlen('value');",
                "",
            ),
            (
                "leaves a namespaced function untouched",
                None,
                "return \\Other\\strlen('value');",
                "",
            ),
            (
                "leaves a first-class callable untouched",
                None,
                "return strlen(...);",
                "",
            ),
        ];
        for (_, php_version, body, handle_type) in cases {
            check_merge(php_version, body, "int", "string", handle_type);
        }
    }

    const OTHER: &str = r"<?php
namespace Lib;

class Caller
{
    public function getName(): string
    {
        return 'name';
    }

    public static function count(): int
    {
        return 1;
    }

    public static function create(): static
    {
        return new static();
    }

    public function fresh(): static
    {
        return new static();
    }
}";

    #[test]
    fn types_the_array_a_built_in_method_returns_as_array() {
        let source = |return_type: &str| {
            format!(
                "<?php\nfinal class Parameters\n{{\n    private function all($class, $method){return_type}\n    {{\n        if (! method_exists($class, $method)) {{\n            return [];\n        }}\n\n        return (new \\ReflectionMethod($class, $method))->getParameters();\n    }}\n}}"
            )
        };
        let rule = AddPrivateMethodCallReturnType::with_collector(Some(Version::new(8, 2)), Arc::new(Collector::new()));
        assert_rule(&rule, &source(""), &source(": array"));
    }

    #[test]
    fn types_a_call_of_a_method_a_built_in_parent_declares() {
        let source = |return_type: &str| {
            format!(
                "<?php\nfinal class Items extends \\ArrayObject\n{{\n    private function all(){return_type}\n    {{\n        return $this->getArrayCopy();\n    }}\n}}"
            )
        };
        let mut signatures = Collector::new();
        with_root(&source(""), |_, root| signatures.collect(root));
        let rule = AddPrivateMethodCallReturnType::with_collector(Some(Version::new(8, 2)), Arc::new(signatures));
        assert_rule(&rule, &source(""), &source(": array"));
    }

    #[test]
    fn types_an_inherited_call_returning_static_by_the_declaring_class() {
        let source = |fluent: &str, own: &str| {
            format!(
                "<?php\nnamespace App;\n\nclass Response\n{{\n    public function setStatus($status): static\n    {{\n        return $this;\n    }}\n}}\n\nfinal class JsonResponse extends Response\n{{\n    private function withStatus($status){fluent}\n    {{\n        return $this->setStatus($status);\n    }}\n\n    private function withOwn(){own}\n    {{\n        return $this->own();\n    }}\n\n    public function own(): static\n    {{\n        return $this;\n    }}\n}}"
            )
        };
        let mut signatures = Collector::new();
        with_root(&source("", ""), |_, root| signatures.collect(root));
        let rule = AddPrivateMethodCallReturnType::with_collector(Some(Version::new(8, 2)), Arc::new(signatures));
        assert_rule(&rule, &source("", ""), &source(": \\App\\Response", ": static"));
    }

    #[test]
    fn types_a_call_of_a_built_in_method_on_a_typed_parameter() {
        let source = |return_type: &str| {
            format!(
                "<?php\nfinal class Reader\n{{\n    private function name(\\ReflectionProperty $property){return_type}\n    {{\n        return $property->getName();\n    }}\n}}"
            )
        };
        let rule = AddPrivateMethodCallReturnType::with_collector(Some(Version::new(8, 2)), Arc::new(Collector::new()));
        assert_rule(&rule, &source(""), &source(": string"));
    }

    #[test]
    fn types_a_call_of_a_method_an_extended_interface_declares() {
        let source = |return_type: &str| {
            format!(
                "<?php\ninterface Reader\n{{\n    public function has(string $path): bool;\n}}\n\ninterface Operator extends Reader\n{{\n}}\n\nfinal class Disk\n{{\n    /**\n     * @var Operator\n     */\n    private $driver;\n\n    private function exists(Operator $operator){return_type}\n    {{\n        return $operator->has('a');\n    }}\n\n    private function cached(){return_type}\n    {{\n        return $this->driver->has('a');\n    }}\n}}"
            )
        };
        let mut signatures = Collector::new();
        with_root(&source(""), |_, root| signatures.collect(root));
        let rule = AddPrivateMethodCallReturnType::with_collector(Some(Version::new(8, 2)), Arc::new(signatures));
        assert_rule(&rule, &source(""), &source(": bool"));
    }

    #[test]
    fn leaves_a_call_extended_interfaces_declare_with_other_types_untouched() {
        let source = "<?php\ninterface Reader\n{\n    public function get(): string;\n}\n\ninterface Writer\n{\n    public function get(): int;\n}\n\ninterface Operator extends Reader, Writer\n{\n}\n\nfinal class Disk\n{\n    private function read(Operator $operator)\n    {\n        return $operator->get();\n    }\n}";
        let mut signatures = Collector::new();
        with_root(source, |_, root| signatures.collect(root));
        let rule = AddPrivateMethodCallReturnType::with_collector(Some(Version::new(8, 2)), Arc::new(signatures));
        assert_rule(&rule, source, source);
    }

    #[test]
    fn types_a_call_on_a_property_by_its_var_tag() {
        let source = |name: &str, release: &str| {
            format!(
                "<?php
final class Lock
{{
    /**
     * @var \\Memcached
     */
    private $memcached;

    private function name(){name}
    {{
        return $this->memcached->getResultMessage();
    }}

    private function release($owned){release}
    {{
        if ($owned) {{
            return $this->memcached->delete('lock');
        }}

        return false;
    }}
}}"
            )
        };
        let mut signatures = Collector::new();
        with_root(&source("", ""), |_, root| signatures.collect(root));
        let rule = AddPrivateMethodCallReturnType::with_collector(Some(Version::new(8, 2)), Arc::new(signatures));
        // Rector's rule takes no `false`, and the bool rule reads the native type, which the `@var` is not
        assert_rule(&rule, &source("", ""), &source(": string", ""));
    }

    #[test]
    fn types_a_call_on_a_documented_call_or_through_a_mixin() {
        let source = |types: [&str; 5]| {
            format!(
                "<?php
namespace App;

interface Repo {{ public function get(string $key): mixed; }}

/**
 * @mixin \\Redis
 */
abstract class Connection
{{
    public function command($method) {{ return 1; }}
}}

final class Lock
{{
    /** @var Connection */
    private $redis;
    /** @var Repo */
    private $cache;

    private function owner(){}
    {{
        return $this->redis->get('x');
    }}

    private function size(){}
    {{
        return $this->connection()->llen('q');
    }}

    private function cached(){}
    {{
        return $this->resolveCache()->get('x');
    }}

    private function nullable(){}
    {{
        return $this->maybe()->get('x');
    }}

    private function own(){}
    {{
        return $this->redis->command('x');
    }}

    /** @return Connection */
    private function connection()
    {{
        return $this->redis;
    }}

    /** @return Repo */
    private function resolveCache()
    {{
        return $this->cache;
    }}

    /** @return Repo|null */
    private function maybe()
    {{
        return $this->cache;
    }}
}}",
                types[0], types[1], types[2], types[3], types[4]
            )
        };
        let mut signatures = Collector::new();
        with_root(&source([""; 5]), |_, root| signatures.collect(root));
        let rule = AddPrivateMethodCallReturnType::with_collector(Some(Version::new(8, 3)), Arc::new(signatures));
        // as PHPStan, through the `@return` of the call and the `@mixin` of the class; not on what may be null
        let expected = source([": mixed", ": \\Redis|int|false", ": mixed", "", ""]);
        assert_rule(&rule, &source([""; 5]), &expected);
    }

    #[test]
    fn types_call_user_func_of_a_property_or_a_parameter_as_mixed() {
        let source = |resolve: &str, handle: &str, run: &str| {
            format!(
                "<?php
final class Runner
{{
    /**
     * @var callable
     */
    private $resolver;

    /**
     * @var \\Closure(): bool
     */
    private $check;

    private $handlers = [];

    private function resolve(){resolve}
    {{
        return call_user_func($this->resolver);
    }}

    private function check()
    {{
        return call_user_func($this->check);
    }}

    private function handle($name, $value){handle}
    {{
        return call_user_func($this->handlers[$name], $value);
    }}

    private function run(callable $callback, array $arguments){run}
    {{
        return call_user_func_array($callback, $arguments);
    }}
}}"
            )
        };
        let rule = AddPrivateMethodCallReturnType::with_collector(Some(Version::new(8, 2)), Arc::new(Collector::new()));
        assert_rule(&rule, &source("", "", ""), &source(": mixed", ": mixed", ": mixed"));
        let below =
            AddPrivateMethodCallReturnType::with_collector(Some(Version::new(7, 4)), Arc::new(Collector::new()));
        assert_rule(&below, &source("", "", ""), &source("", "", ""));
    }

    #[test]
    fn signatures() {
        let cases: [(&str, &str, &str); 8] = [
            (
                "types a static call on a named class",
                "return Caller::count();",
                ": int",
            ),
            (
                "types a static factory returning static as the named class",
                "return Caller::create();",
                ": \\Lib\\Caller",
            ),
            (
                "types a call on a typed parameter",
                "return $caller->getName();",
                ": string",
            ),
            (
                "leaves a call on a reassigned parameter untouched",
                "$caller = $this->other(); return $caller->getName();",
                "",
            ),
            (
                "types an instance call returning static by its class",
                "return $caller->fresh();",
                ": \\Lib\\Caller",
            ),
            ("leaves an unknown method untouched", "return Caller::missing();", ""),
            (
                "types a call of a built-in class created in place",
                "return (new \\finfo(FILEINFO_MIME_TYPE))->buffer('');",
                ": string|false",
            ),
            (
                "types a call of a built-in class held by a local variable",
                "$formatter = new \\NumberFormatter('en', \\NumberFormatter::DECIMAL); return $formatter->format(1);",
                ": string|false",
            ),
        ];
        let mut signatures = Collector::new();
        with_root(OTHER, |_, root| signatures.collect(root));
        let rule = AddPrivateMethodCallReturnType::with_collector(Some(Version::new(8, 2)), Arc::new(signatures));
        for (_, body, return_type) in cases {
            let template = |return_type: &str| {
                format!(
                    "<?php\nnamespace App;\n\nuse Lib\\Caller;\n\nfinal class Runner\n{{\n    private function run(Caller $caller){return_type}\n    {{\n        {body}\n    }}\n}}"
                )
            };
            assert_rule(&rule, &template(""), &template(return_type));
        }
    }

    #[test]
    fn global_functions_of_other_files() {
        // reduced from AmazonPriceTrackerBridge::getHtml() of RSS-Bridge
        let library = "<?php\nfunction getSimpleHTMLDOM($url): \\simple_html_dom\n{\n    return str_get_html($url);\n}\nfunction log_it($message): void\n{\n}\nfunction untyped($url)\n{\n}\n";
        let namespaced = "<?php\nnamespace App;\nclass Node {}\nclass Element extends Node {}\nfunction local_count(): int\n{\n    return 1;\n}\nfunction find(): Element|Node|null\n{\n    return null;\n}\n";
        let mut signatures = Collector::new();
        with_root(library, |_, root| signatures.collect(root));
        with_root(namespaced, |_, root| signatures.collect(root));
        let rule = AddPrivateMethodCallReturnType::with_collector(Some(Version::new(8, 0)), Arc::new(signatures));
        let cases = [
            ("", "return getSimpleHTMLDOM($this->getURI());", ": \\simple_html_dom"),
            ("", "return untyped($this->getURI());", ""),
            ("", "return log_it($this->getURI());", ""),
            // an unqualified name falls back to the global function, as PHP resolves it
            (
                "namespace App;\n\n",
                "return getSimpleHTMLDOM($this->getURI());",
                ": \\simple_html_dom",
            ),
            ("namespace App;\n\n", "return local_count();", ": int"),
            ("", "return local_count();", ""),
            ("", "return \\App\\local_count();", ": int"),
            ("namespace Other;\n\n", "return local_count();", ""),
            // a class member of the union another one extends joins into it
            ("namespace App;\n\n", "return find();", ": ?\\App\\Node"),
        ];
        for (namespace, body, return_type) in cases {
            let template = |return_type: &str| {
                format!(
                    "<?php\n{namespace}final class Runner\n{{\n    private function getHtml(){return_type}\n    {{\n        {body}\n    }}\n}}"
                )
            };
            assert_rule(&rule, &template(""), &template(return_type));
        }
    }

    #[test]
    fn native_class_methods() {
        let cases: [(&str, &str); 2] = [
            ("return $date->format('Y');", ": string"),
            ("return $date->modify('+1 day');", ""),
        ];
        let rule = AddPrivateMethodCallReturnType::with_collector(Some(Version::new(8, 2)), Arc::new(Collector::new()));
        for (body, return_type) in cases {
            let template = |return_type: &str| {
                format!(
                    "<?php\nfinal class Runner\n{{\n    private function run(\\DateTime $date){return_type}\n    {{\n        {body}\n    }}\n}}"
                )
            };
            assert_rule(&rule, &template(""), &template(return_type));
        }
    }

    #[test]
    fn function() {
        let cases: [(&str, &str); 5] = [
            ("return strlen('name');", ": int"),
            ("return other();", ": string"),
            ("return unknown();", ""),
            ("if (rand()) { return strlen('name'); }", ""),
            ("return deny();", ""),
        ];
        let rule = AddPrivateMethodCallReturnType::function(Some(Version::new(8, 2)), Some(Arc::new(Collector::new())));
        for (body, return_type) in cases {
            let template = |return_type: &str| {
                format!(
                    "<?php\nfunction other(): string\n{{\n    return 'other';\n}}\n\nfunction deny(): never\n{{\n    throw new \\RuntimeException();\n}}\n\nfunction run(){return_type}\n{{\n    {body}\n}}"
                )
            };
            assert_rule(&rule, &template(""), &template(return_type));
        }
    }

    #[test]
    fn types_abs_of_an_int_parameter() {
        let source = "<?php\nclass Distance\n{\n    private function measure(int $delta)\n    {\n        return abs($delta);\n    }\n}";
        let expected = source.replacen("measure(int $delta)", "measure(int $delta): int", 1);
        check(source, &expected);
    }

    #[test]
    fn types_only_a_static_call_in_a_trait() {
        assert_rule(
            &AddPrivateMethodCallReturnType::public_protected(None, None, None),
            "<?php\ntrait Counts\n{\n    public static function all(): int\n    {\n        return 1;\n    }\n    public function viaSelf()\n    {\n        return self::all();\n    }\n    public function viaThis()\n    {\n        return $this->all();\n    }\n}",
            "<?php\ntrait Counts\n{\n    public static function all(): int\n    {\n        return 1;\n    }\n    public function viaSelf(): int\n    {\n        return self::all();\n    }\n    public function viaThis()\n    {\n        return $this->all();\n    }\n}",
        );
    }
}
