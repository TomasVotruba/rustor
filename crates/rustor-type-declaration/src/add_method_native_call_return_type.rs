//! Adds the return type a native function or a native class's method declares
//! to a method whose every return calls one, joining different types into a
//! union in order of appearance. Returns all calling bool functions are left
//! to add-method-native-bool-call-return-type. Requires PHP 8.0+.
//!
//! `getenv()` of a name that cannot be null returns `string|false`, as PHPStan
//! types it.
//!
//! A public or protected method is held back when its hierarchy cannot be
//! proven; unlike in Rector, also when a child class override would not fit the type.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass, StmtClassMethod, StmtReturn, StmtTrait};
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::is_first_class_callable;
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::flow::{Atom, TypeMap};
use rustor_base::rule::internal::funccall::{self, single_name_part};
use rustor_base::rule::internal::infer;
use rustor_base::rule::internal::methodreturn;
use rustor_base::rule::internal::nativefunction;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::inspect;
use rustor_base::rule::internal::replacecall::returned_replacement_types;

/// Types methods returning native calls.
#[derive(Default)]
pub struct AddMethodNativeCallReturnType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
    signatures: Option<Arc<Collector>>,
}

impl AddMethodNativeCallReturnType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddMethodNativeCallReturnType {
            php_version,
            class_registry: None,
            signatures: None,
        }
    }

    /// Resolves the hierarchy against project-wide data, so a parent declared
    /// in another file is read.
    pub fn with_registry(php_version: Option<Version>, class_registry: Option<Arc<Registry>>) -> Self {
        AddMethodNativeCallReturnType {
            php_version,
            class_registry,
            signatures: None,
        }
    }

    /// Also reads the subject of a replacing call by what the project's signatures declare.
    pub fn with_signatures(mut self, signatures: Arc<Collector>) -> Self {
        self.signatures = Some(signatures);
        self
    }
}

impl Rule for AddMethodNativeCallReturnType {
    fn name(&self) -> &'static str {
        "add-method-native-call-return-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return false;
        }
        let built;
        let class_registry = match &self.class_registry {
            Some(class_registry) => class_registry.as_ref(),
            None => {
                built = methodreturn::file_registry(root);
                &built
            }
        };
        let method_call_types = native_method_call_types(root);
        let signatures = self.signatures.as_deref();
        let flow = context.types(root, signatures);
        let mut replacement_types = returned_replacement_types(root, context, signatures, Some(&flow));
        replacement_types.extend(getenv_types(root, &flow));
        replacement_types.extend(get_class_types(root, &flow));
        replacement_types.extend(base64_decode_types(root, &flow));
        let mut changed = false;
        methodreturn::type_overridable_methods(context.arena, root, class_registry, &mut |returns, body| {
            let type_name = resolve_native_call_return(returns, body, &method_call_types, &replacement_types);
            changed |= type_name.is_some();
            type_name
        });
        changed
    }
}

/// The type each return of a native method call on a typed parameter
/// declares, by return statement address.
fn native_method_call_types(root: &Node<'_>) -> HashMap<usize, &'static str> {
    let mut types = HashMap::new();
    inspect(root, &mut |node| {
        let Node::StmtClassMethod(method) = node else {
            return true;
        };
        let Some(body) = &method.stmt else {
            return true;
        };
        for return_node in methodreturn::collect_returns(body) {
            let Some(Node::ExprMethodCall(call)) = &return_node.expr else {
                continue;
            };
            let Some(method_name @ Node::Identifier(_)) = &call.method else {
                continue;
            };
            let arguments = call.args.as_deref().unwrap_or_default();
            if arguments.len() == 1 && is_first_class_callable(arguments) {
                continue;
            }
            let type_name = call
                .var
                .as_ref()
                .and_then(|var| methodreturn::parameter_class(method, var))
                .and_then(|class_name| {
                    nativefunction::method_return_type(class_name, identifier_name(Some(method_name))?)
                });
            if let Some(type_name) = type_name {
                types.insert(std::ptr::from_ref(return_node) as usize, type_name);
            }
        }
        true
    });
    types
}

/// `string|false` for each `getenv()` call of a name the flow pass proves is
/// not null, by call address.
fn getenv_types(root: &Node<'_>, flow: &TypeMap) -> HashMap<usize, &'static str> {
    let mut types = HashMap::new();
    inspect(root, &mut |node| {
        let Node::ExprFunctionCall(call) = node else {
            return true;
        };
        let is_getenv = single_name_part(call.function.as_ref())
            .is_some_and(|part| text(part.value).eq_ignore_ascii_case("getenv"));
        let Some(Node::Argument(first)) = call.args.as_deref().unwrap_or_default().first() else {
            return true;
        };
        if !is_getenv || first.name.is_some() || first.variadic_tkn.is_some() || first.placeholder_tkn.is_some() {
            return true;
        }
        let not_null = first
            .expr
            .as_ref()
            .and_then(|name| flow.get_defined(name))
            .is_some_and(|name_type| !name_type.is_never() && !name_type.atoms().contains(&Atom::Null));
        if not_null {
            types.insert(std::ptr::from_ref(node).addr(), "string|false");
        }
        true
    });
    types
}

/// The type of each `base64_decode()` call returned on its own, by call address.
fn base64_decode_types(root: &Node<'_>, flow: &TypeMap) -> HashMap<usize, &'static str> {
    let mut types = HashMap::new();
    inspect(root, &mut |node| {
        if let Some(type_name) = infer::base64_decode_alone(node, flow) {
            types.insert(std::ptr::from_ref(node).addr(), type_name);
        }
        true
    });
    types
}

/// The type PHPStan gives each returned `get_class()` call of a method, by call address: `string` without an argument
/// or of an object, `string|false` of a parameter or a property that may hold anything.
fn get_class_types(root: &Node<'_>, flow: &TypeMap) -> HashMap<usize, &'static str> {
    let mut types = HashMap::new();
    inspect(root, &mut |node| {
        let (Node::StmtClass(StmtClass { stmts, .. }) | Node::StmtTrait(StmtTrait { stmts, .. })) = node else {
            return true;
        };
        let statements = stmts.as_deref().unwrap_or_default();
        let mixed_properties = mixed_properties(statements);
        for statement in statements {
            let Node::StmtClassMethod(method) = statement else {
                continue;
            };
            let Some(body) = &method.stmt else {
                continue;
            };
            for return_node in methodreturn::collect_returns(body) {
                let Some(expr) = &return_node.expr else {
                    continue;
                };
                let type_name = if funccall::named(expr, "get_class", 0).is_some() {
                    Some("string")
                } else {
                    funccall::named(expr, "get_class", 1)
                        .and_then(|call| match call.args.as_deref() {
                            Some([Node::Argument(argument)]) => argument.expr.as_ref(),
                            _ => None,
                        })
                        .and_then(|argument| get_class_type(argument, method, body, &mixed_properties, flow))
                };
                if let Some(type_name) = type_name {
                    types.insert(std::ptr::from_ref(expr).addr(), type_name);
                }
            }
        }
        true
    });
    types
}

/// The type of `get_class($argument)` in the method, none when the argument may be null or a non-object.
fn get_class_type(
    argument: &Node<'_>,
    method: &StmtClassMethod<'_>,
    body: &Node<'_>,
    mixed_properties: &HashSet<String>,
    flow: &TypeMap,
) -> Option<&'static str> {
    if let Some(argument_type) = flow.documented(argument) {
        let atoms = argument_type.atoms();
        return (!atoms.is_empty() && atoms.iter().all(Atom::is_object)).then_some("string");
    }
    let mixed = match argument {
        Node::ExprPropertyFetch(fetch) => {
            matches!(&fetch.var, Some(Node::ExprVariable(variable))
                if identifier_name(variable.name.as_ref()) == Some("$this"))
                && identifier_name(fetch.prop.as_ref()).is_some_and(|name| mixed_properties.contains(name))
        }
        Node::ExprVariable(variable) => {
            let name = identifier_name(variable.name.as_ref()).filter(|name| is_untyped_parameter(method, name))?;
            if methodreturn::is_written(body, name) {
                return None;
            }
            return match parameter_tag_type(method, name) {
                None => Some("string|false"),
                Some(tag) if tag.eq_ignore_ascii_case("mixed") => Some("string|false"),
                Some(tag) if tag.split('|').all(is_object_type) => Some("string"),
                Some(_) => None,
            };
        }
        _ => false,
    };
    mixed.then_some("string|false")
}

/// Whether a docblock type names an object: a class, `object`, `static` or `$this`.
fn is_object_type(type_name: &str) -> bool {
    type_name.starts_with('\\')
        || type_name.starts_with(|first: char| first.is_ascii_uppercase())
        || ["object", "static", "self", "$this"]
            .iter()
            .any(|keyword| type_name.eq_ignore_ascii_case(keyword))
}

/// The properties the statements declare with neither a native type nor a `@var` other than `mixed`.
fn mixed_properties(statements: &[Node<'_>]) -> HashSet<String> {
    let mut names = HashSet::new();
    for statement in statements {
        let Node::StmtPropertyList(list) = statement else {
            continue;
        };
        let var_type = docblock::doc_comment(docblock::property_leading_token(list))
            .map(|(_, comment)| docblock::parse(comment).var_type)
            .unwrap_or_default();
        if list.r#type.is_some() || !(var_type.is_empty() || var_type.eq_ignore_ascii_case("mixed")) {
            continue;
        }
        for property in list.props.iter().flatten() {
            if let Node::StmtProperty(property) = property
                && let Some(Node::ExprVariable(variable)) = &property.var
                && let Some(name) = identifier_name(variable.name.as_ref())
            {
                names.insert(name.trim_start_matches('$').to_string());
            }
        }
    }
    names
}

/// Whether the method declares the parameter, `$` included, without a native type.
fn is_untyped_parameter(method: &StmtClassMethod<'_>, name: &str) -> bool {
    method.params.iter().flatten().any(|parameter| {
        matches!(parameter, Node::Parameter(parameter)
            if parameter.r#type.is_none()
                && matches!(&parameter.var, Some(Node::ExprVariable(variable))
                    if identifier_name(variable.name.as_ref()) == Some(name)))
    })
}

/// The type of the `@param` tag of the parameter, `$` included, when the method's docblock types it.
fn parameter_tag_type(method: &StmtClassMethod<'_>, name: &str) -> Option<String> {
    let (_, comment) = docblock::doc_comment(docblock::method_leading_token(method))?;
    docblock::parse(comment)
        .params
        .into_iter()
        .find(|tag| tag.name == name && !tag.r#type.is_empty())
        .map(|tag| tag.r#type)
}

fn resolve_native_call_return(
    returns: &[&StmtReturn<'_>],
    body: &Node<'_>,
    method_call_types: &HashMap<usize, &'static str>,
    replacement_types: &HashMap<usize, &'static str>,
) -> Option<String> {
    if methodreturn::contains_yield(body) {
        return None;
    }
    let mut members: Vec<&str> = Vec::new();
    let mut saw_non_bool = false;
    let mut whole_types: Vec<&str> = Vec::new();
    for return_node in returns {
        let type_name = match return_node.expr.as_ref().and_then(|expr| {
            native_call_return_type(expr).or_else(|| replacement_types.get(&std::ptr::from_ref(expr).addr()).copied())
        }) {
            Some(type_name) => type_name,
            None => {
                saw_non_bool = true;
                method_call_types
                    .get(&(std::ptr::from_ref(*return_node) as usize))
                    .copied()?
            }
        };
        if type_name != "bool" {
            saw_non_bool = true;
        }
        if !whole_types.contains(&type_name) {
            whole_types.push(type_name);
        }
        for member in type_name.split('|') {
            add_member(&mut members, member);
        }
    }
    // `?string` and `mixed` do not combine into a union
    if whole_types.len() > 1
        && whole_types
            .iter()
            .any(|whole| whole.starts_with('?') || *whole == "mixed")
    {
        return None;
    }
    saw_non_bool.then(|| members.join("|"))
}

fn native_call_return_type(expr: &Node<'_>) -> Option<&'static str> {
    if nativefunction::is_json_encode_throwing(expr) {
        return Some("string");
    }
    nativefunction::return_type(expr)
        .or_else(|| nativefunction::union_return_type(expr))
        .or_else(|| nativefunction::is_bool_call(expr).then_some("bool"))
        .or_else(|| nativefunction::call_return_type(expr))
}

/// Adds a union member; `bool` absorbs `false`.
fn add_member<'t>(members: &mut Vec<&'t str>, member: &'t str) {
    if members.contains(&member) || (member == "false" && members.contains(&"bool")) {
        return;
    }
    if member == "bool"
        && let Some(false_index) = members.iter().position(|each| *each == "false")
    {
        members[false_index] = "bool";
        return;
    }
    members.push(member);
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, assert_rule_as, with_root};

    fn method(visibility: &str, return_type: &str, body: &str) -> String {
        format!(
            "<?php\nclass Repository\n{{\n    {visibility}function handle($field){return_type}\n    {{\n        {body}\n    }}\n}}"
        )
    }

    fn check(source: &str, expected: &str) {
        assert_rule(&AddMethodNativeCallReturnType::default(), source, expected);
    }

    #[test]
    fn types_getenv_of_a_name_that_cannot_be_null() {
        let source = |read_type: &str, literal_type: &str| {
            format!(
                "<?php\nfinal class Env\n{{\n    private function read($variable){read_type}\n    {{\n        return getenv($this->prefix($variable));\n    }}\n\n    private function literal(){literal_type}\n    {{\n        return getenv('HOME');\n    }}\n\n    private function prefix($variable): string\n    {{\n        return 'APP_' . $variable;\n    }}\n}}"
            )
        };
        let mut signatures = Collector::new();
        with_root(&source("", ""), |_, root| signatures.collect(root));
        assert_rule(
            &AddMethodNativeCallReturnType::default().with_signatures(Arc::new(signatures)),
            &source("", ""),
            &source(": string|false", ": string|false"),
        );
    }

    #[test]
    fn types_get_class_by_its_argument() {
        let source = |body: &str, return_type: &str| {
            format!(
                "<?php\nfinal class Event\n{{\n    /** @var mixed */\n    public $event;\n\n    public ?Event $next;\n\n    /**\n     * @param Event $typed\n     */\n    private function name($any, $typed){return_type}\n    {{\n        {body}\n    }}\n}}"
            )
        };
        for (body, return_type) in [
            ("return get_class();", ": string"),
            ("return get_class($typed);", ": string"),
            ("return get_class($this);", ": string"),
            // what may hold anything gives false too
            ("return get_class($any);", ": string|false"),
            ("return get_class($this->event);", ": string|false"),
            // and null gives false
            ("return get_class($this->next);", ""),
            ("$any = 1;\n        return get_class($any);", ""),
        ] {
            check(&source(body, ""), &source(body, return_type));
        }
    }

    #[test]
    fn types_a_union_an_extension_function_or_preg_split_declares() {
        for (body, return_type) in [
            ("return apcu_inc($field, 2);", ": false|int"),
            ("return apcu_dec($field);", ": false|int"),
            ("return zstd_compress($field);", ": string|false"),
            ("return preg_split('/,/', $field);", ": array|false"),
        ] {
            check(&method("public ", "", body), &method("public ", return_type, body));
        }
    }

    #[test]
    fn types_base64_decode_by_its_strict_flag() {
        for (body, return_type) in [
            ("return base64_decode($field);", ": string"),
            ("return base64_decode($field, false);", ": string"),
            ("return base64_decode($field, true);", ": string|false"),
            ("return base64_decode($field, $strict);", ": string|false"),
            ("$strict = 1;\n        return base64_decode($field, $strict);", ""),
        ] {
            let source = |return_type: &str| {
                format!(
                    "<?php\nfinal class Decoder\n{{\n    public function decode($field, $strict = false){return_type}\n    {{\n        {body}\n    }}\n}}"
                )
            };
            check(&source(""), &source(return_type));
        }
    }

    #[test]
    fn skips_getenv_of_a_name_that_may_be_null() {
        let source = "<?php
final class Env
{
    private function all()
    {
        return getenv();
    }

    private function untyped($name)
    {
        return getenv($name);
    }

    private function nullable(?string $name)
    {
        return getenv($name);
    }

    private function named()
    {
        return getenv(local_only: true);
    }
}";
        check(source, source);
    }

    #[test]
    fn types_int_from_strlen_on_a_public_method() {
        check(
            &method("public ", "", "return strlen($field);"),
            &method("public ", ": int", "return strlen($field);"),
        );
    }

    #[test]
    fn types_calls_by_the_type_rector_gives_them() {
        for (return_type, body) in [
            (": string", "return hash_hmac('sha256', $field, $field);"),
            (": string", "return strtr('a' . $field, []);"),
            (": ?string", "return preg_replace('/a/', '', trim($field));"),
            (": int|false", "return filesize($field);"),
            (": mixed", "return unserialize($field);"),
            (": string|false", "return base64_decode($field, true);"),
            (
                ": string",
                "return json_encode($field, JSON_PRETTY_PRINT | JSON_THROW_ON_ERROR);",
            ),
            (": string|false", "return json_encode($field, JSON_PRETTY_PRINT);"),
            (
                ": mixed",
                "if ($field) {\n            return unserialize($field);\n        }\n        return unserialize('');",
            ),
        ] {
            check(&method("public ", "", body), &method("public ", return_type, body));
        }
    }

    #[test]
    fn leaves_calls_typed_by_their_arguments_or_mixed_with_others() {
        for body in [
            "return max($field, 1);",
            "return base64_decode($field, 1);",
            "return call_user_func($field);",
            "return strtr(...);",
            "if ($field) {\n            return unserialize($field);\n        }\n        return strlen($field);",
        ] {
            let source = method("public ", "", body);
            check(&source, &source);
        }
    }

    #[test]
    fn types_a_replacing_call_by_the_docblock_of_the_method_giving_its_subject() {
        let source = |build_type: &str, render_type: &str| {
            format!(
                "<?php\nclass Base\n{{\n    /**\n     * @return string\n     */\n    protected function buildClass($name)\n    {{\n        return $this->stub;\n    }}\n\n    protected function stub()\n    {{\n        return $this->stub;\n    }}\n}}\n\nfinal class Command extends Base\n{{\n    protected function buildClass($name){build_type}\n    {{\n        return str_replace('{{{{ name }}}}', $name, parent::buildClass($name));\n    }}\n\n    protected function render(){render_type}\n    {{\n        return str_replace('a', 'b', $this->stub());\n    }}\n}}"
            )
        };
        let mut signatures = Collector::new();
        with_root(&source("", ""), |_, root| signatures.collect(root));
        assert_rule(
            &AddMethodNativeCallReturnType::default().with_signatures(Arc::new(signatures)),
            &source("", ""),
            &source(": string", ": array|string"),
        );
    }

    #[test]
    fn types_only_a_method_a_known_parent_declares_below_an_unknown_one() {
        let source = |return_type: &str| {
            format!(
                "<?php\nclass Base extends \\Vendor\\Unknown\n{{\n    protected function handle($field)\n    {{\n        return $this->other($field);\n    }}\n}}\n\nclass Repository extends Base\n{{\n    protected function handle($field){return_type}\n    {{\n        return strlen($field);\n    }}\n\n    protected function size($field)\n    {{\n        return strlen($field);\n    }}\n}}"
            )
        };
        check(&source(""), &source(": int"));
    }

    #[test]
    fn types_bool_from_a_native_method_of_a_typed_parameter() {
        check(
            r#"<?php
final class Finder
{
    public function run(\SplFileInfo $file)
    {
        return $file->isDir();
    }
}"#,
            r#"<?php
final class Finder
{
    public function run(\SplFileInfo $file): bool
    {
        return $file->isDir();
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_native_method_of_a_reassigned_parameter_untouched() {
        check(
            r#"<?php
final class Finder
{
    public function run(\SplFileInfo $file)
    {
        $file = $this->other();
        return $file->isDir();
    }
}"#,
            r#"<?php
final class Finder
{
    public function run(\SplFileInfo $file)
    {
        $file = $this->other();
        return $file->isDir();
    }
}"#,
        );
    }

    #[test]
    fn types_float_from_sin_on_a_protected_method() {
        check(
            &method("protected ", "", "return sin($field);"),
            &method("protected ", ": float", "return sin($field);"),
        );
    }

    #[test]
    fn types_string_from_implode_on_a_private_method() {
        check(
            &method("private ", "", "return implode(', ', $field);"),
            &method("private ", ": string", "return implode(', ', $field);"),
        );
    }

    #[test]
    fn types_array_when_every_return_calls_an_array_function() {
        check(
            &method(
                "public ",
                "",
                "if ($field) { return array_keys($field); }\n        return array_values($this->items);",
            ),
            &method(
                "public ",
                ": array",
                "if ($field) { return array_keys($field); }\n        return array_values($this->items);",
            ),
        );
    }

    #[test]
    fn matches_a_root_qualified_and_differently_cased_name() {
        check(
            &method("public ", "", "return \\StrToLower($field);"),
            &method("public ", ": string", "return \\StrToLower($field);"),
        );
    }

    #[test]
    fn joins_returns_of_different_types_into_a_union_in_order_of_appearance() {
        check(
            &method(
                "public ",
                "",
                "if ($field) { return strlen($field); }\n        return trim($field);",
            ),
            &method(
                "public ",
                ": int|string",
                "if ($field) { return strlen($field); }\n        return trim($field);",
            ),
        );
    }

    #[test]
    fn types_a_function_declaring_a_union() {
        check(
            &method("public ", "", "return ob_get_clean();"),
            &method("public ", ": string|false", "return ob_get_clean();"),
        );
    }

    #[test]
    fn keeps_the_member_order_of_the_declared_union() {
        check(
            &method("public ", "", "return time_nanosleep(100, 100);"),
            &method("public ", ": array|bool", "return time_nanosleep(100, 100);"),
        );
    }

    #[test]
    fn lets_a_bool_function_absorb_an_earlier_false() {
        check(
            &method(
                "public ",
                "",
                "if ($field) { return ob_get_clean(); }\n        return in_array($field, [], true);",
            ),
            &method(
                "public ",
                ": string|bool",
                "if ($field) { return ob_get_clean(); }\n        return in_array($field, [], true);",
            ),
        );
    }

    #[test]
    fn lets_a_bool_function_absorb_a_later_false() {
        check(
            &method(
                "public ",
                "",
                "if ($field) { return in_array($field, [], true); }\n        return ob_get_clean();",
            ),
            &method(
                "public ",
                ": bool|string",
                "if ($field) { return in_array($field, [], true); }\n        return ob_get_clean();",
            ),
        );
    }

    #[test]
    fn leaves_a_union_with_an_unknown_call_untouched() {
        check(
            &method(
                "public ",
                "",
                "if ($field) { return ob_get_clean(); }\n        return custom($field);",
            ),
            &method(
                "public ",
                "",
                "if ($field) { return ob_get_clean(); }\n        return custom($field);",
            ),
        );
    }

    #[test]
    fn leaves_a_bool_function_to_the_bool_rule() {
        check(
            &method("public ", "", "return in_array($field, [], true);"),
            &method("public ", "", "return in_array($field, [], true);"),
        );
    }

    #[test]
    fn leaves_a_custom_function_untouched() {
        check(
            &method("public ", "", "return custom_function($field);"),
            &method("public ", "", "return custom_function($field);"),
        );
    }

    #[test]
    fn leaves_a_namespaced_function_untouched() {
        check(
            &method("public ", "", "return Foo\\strlen($field);"),
            &method("public ", "", "return Foo\\strlen($field);"),
        );
    }

    #[test]
    fn leaves_a_first_class_callable_untouched() {
        check(
            &method("public ", "", "return strlen(...);"),
            &method("public ", "", "return strlen(...);"),
        );
    }

    #[test]
    fn leaves_untyped_when_a_path_falls_through() {
        check(
            &method("public ", "", "if ($field) { return strlen($field); }"),
            &method("public ", "", "if ($field) { return strlen($field); }"),
        );
    }

    #[test]
    fn skips_a_public_method_a_same_file_subclass_overrides_apart() {
        check(
            r#"<?php
class Repository
{
    public function handle($field)
    {
        return strlen($field);
    }
}

class ChildRepository extends Repository
{
    public function handle($field)
    {
        return 'five';
    }
}"#,
            r#"<?php
class Repository
{
    public function handle($field)
    {
        return strlen($field);
    }
}

class ChildRepository extends Repository
{
    public function handle($field)
    {
        return 'five';
    }
}"#,
        );
    }

    #[test]
    fn types_a_public_method_a_same_file_subclass_overrides_alike() {
        check(
            r#"<?php
class Repository
{
    public function handle($field)
    {
        return strlen($field);
    }
}

class ChildRepository extends Repository
{
    public function handle($field)
    {
        return 5;
    }
}"#,
            r#"<?php
class Repository
{
    public function handle($field): int
    {
        return strlen($field);
    }
}

class ChildRepository extends Repository
{
    public function handle($field)
    {
        return 5;
    }
}"#,
        );
    }

    #[test]
    fn skips_below_php80() {
        let source = method("public ", "", "return strlen($field);");
        assert_rule_as(
            &AddMethodNativeCallReturnType::new(Some(Version::new(7, 4))),
            Version::new(7, 4),
            &source,
            &source,
        );
    }
}
