//! Adds a return type to a private method whose every return yields the same
//! natively typed parameter, copying that parameter's type. The parameter must
//! never be written in the body, nor passed to a call that may take it by
//! reference. Requires PHP 7.1+.
//! [`AddPrivateMethodParamReturnType::public_protected`] builds the sibling
//! typing public and protected methods, held back when they may be overridden
//! and, like Rector, for a union parameter type.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass, StmtClassMethod, StmtReturn};
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::flow::TypeMap;
use rustor_base::rule::internal::localcallee;
use rustor_base::rule::internal::methodreturn;
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name, text};
use rustor_base::rule::internal::nodewalk::inspect;
use rustor_base::rule::internal::{funccall, nativefunction};

/// Types methods returning one of their own typed parameters.
#[derive(Default)]
pub struct AddPrivateMethodParamReturnType {
    php_version: Option<Version>,
    public_protected: bool,
    class_registry: Option<Arc<Registry>>,
    signatures: Option<Arc<Collector>>,
}

impl AddPrivateMethodParamReturnType {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        AddPrivateMethodParamReturnType {
            php_version: Some(php_version),
            ..Self::default()
        }
    }

    /// Types public and protected methods, resolving subclasses against the
    /// registry. Without one only same-file subclasses are visible.
    pub fn public_protected(php_version: Option<Version>, class_registry: Option<Arc<Registry>>) -> Self {
        AddPrivateMethodParamReturnType {
            php_version,
            public_protected: true,
            class_registry,
            signatures: None,
        }
    }

    /// Reads the by-reference parameters of the project's methods, for a parameter the body writes.
    pub fn with_signatures(mut self, signatures: Arc<Collector>) -> Self {
        self.signatures = Some(signatures);
        self
    }
}

impl Rule for AddPrivateMethodParamReturnType {
    fn name(&self) -> &'static str {
        if self.public_protected {
            "add-public-protected-method-param-return-type"
        } else {
            "add-private-method-param-return-type"
        }
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 1)))
        {
            return false;
        }

        let flow = context.types(root, self.signatures.as_deref());
        let types = if self.public_protected {
            let built;
            let class_registry = match &self.class_registry {
                Some(class_registry) => class_registry.as_ref(),
                None => {
                    built = methodreturn::file_registry(root);
                    &built
                }
            };
            let check = methodreturn::OverrideCheck::new(root, class_registry);
            let gate = methodreturn::public_protected_gate_excusing(root, class_registry, &check);
            let fits = |method: &StmtClassMethod<'a>, type_name: &str| check.fits(method, type_name, class_registry);
            method_types(root, &gate, &fits, true, &flow)
        } else {
            method_types(
                root,
                &|method| has_modifier(method, "private"),
                &|_, _| true,
                false,
                &flow,
            )
        };
        if types.is_empty() {
            return false;
        }
        methodreturn::add_types(context.arena, root, &types);
        true
    }
}

/// The return type of each accepted method, keyed by the method node's address
/// for [`methodreturn::add_types`].
fn method_types<'a>(
    root: &Node<'a>,
    accept: &dyn Fn(&StmtClassMethod<'a>) -> bool,
    fits: &dyn Fn(&StmtClassMethod<'a>, &str) -> bool,
    skip_unions: bool,
    flow: &TypeMap,
) -> HashMap<usize, String> {
    let mut owners: HashMap<*const StmtClassMethod<'a>, &StmtClass<'a>> = HashMap::new();
    inspect(root, &mut |node| {
        if let Node::StmtClass(class) = node {
            for statement in class.stmts.iter().flatten() {
                if let Node::StmtClassMethod(method) = statement {
                    owners.insert(std::ptr::from_ref(&**method), class);
                }
            }
        }
        true
    });

    let mut types = HashMap::new();
    inspect(root, &mut |node| {
        if let Node::StmtClassMethod(method) = node
            && method.return_type.is_none()
            && accept(method)
            && let Some(type_name) = method_type(
                method,
                owners.get(&std::ptr::from_ref(&**method)).copied(),
                skip_unions,
                flow,
            )
            && fits(method, &type_name)
        {
            types.insert(std::ptr::from_ref(node.attributes()) as usize, type_name);
        }
        true
    });
    types
}

fn method_type(
    method: &StmtClassMethod<'_>,
    class: Option<&StmtClass<'_>>,
    skip_unions: bool,
    flow: &TypeMap,
) -> Option<String> {
    let body = method.stmt.as_ref()?;
    let parameter_types = typed_parameters(method.params.as_deref());
    if parameter_types.is_empty() {
        return None;
    }
    let returns = methodreturn::collect_returns(body);
    // a generator's runtime return type is Generator, not what it returns
    if returns.is_empty() || methodreturn::contains_yield(body) {
        return None;
    }

    let mut returned_name: Option<&str> = None;
    for return_node in &returns {
        let name = variable_name(return_node.expr.as_ref())?;
        if returned_name.is_some_and(|returned_name| returned_name != name) {
            return None;
        }
        returned_name = Some(name);
    }
    let returned_name = returned_name?;

    let type_name = parameter_types.get(returned_name)?;
    if skip_unions && is_union(type_name) {
        return None;
    }
    if methodreturn::is_written(body, returned_name)
        || (passed_to_unproven_call(body, returned_name, class) && !keeps_one_type(body, &returns, flow))
    {
        return None;
    }
    // a method that can fall off the end returns null implicitly
    methodreturn::always_returns(body).then(|| type_name.clone())
}

/// Whether the parameter handed to a call still holds one type where the body returns it, as Rector reads it: the
/// only return ends the body and the flow pass proves one type besides null.
fn keeps_one_type<'a>(body: &Node<'a>, returns: &[&StmtReturn<'a>], flow: &TypeMap) -> bool {
    let [only] = returns else {
        return false;
    };
    let Node::StmtStmtList(list) = body else {
        return false;
    };
    let ends_body = matches!(
        list.stmts.as_deref().and_then(<[Node<'_>]>::last),
        Some(Node::StmtReturn(last)) if std::ptr::eq(&**last, *only)
    );
    ends_body
        && only
            .expr
            .as_ref()
            .and_then(|expr| flow.get_defined(expr))
            .is_some_and(|known| {
                let known = known.without_null();
                known.is_bool() || known.atoms().len() == 1
            })
}

/// Each parameter safe to copy onto the return type, by name, with its type
/// text. By-reference, variadic, `mixed` and implicitly nullable parameters are
/// left out.
fn typed_parameters(parameters: Option<&[Node<'_>]>) -> HashMap<String, String> {
    let mut types = HashMap::new();
    for parameter in parameters.unwrap_or_default() {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        if parameter.ampersand_tkn.is_some() || parameter.variadic_tkn.is_some() {
            continue;
        }
        let Some(type_node) = &parameter.r#type else {
            continue;
        };
        let Some(name) = variable_name(parameter.var.as_ref()) else {
            continue;
        };
        let Some(type_name) = methodreturn::type_text(type_node) else {
            continue;
        };
        if type_name.eq_ignore_ascii_case("mixed") {
            continue;
        }
        if is_null_constant(parameter.default_value.as_ref()) && !allows_null(&type_name) {
            continue;
        }
        types.insert(name.to_string(), type_name);
    }
    types
}

/// Whether the variable is handed to a call that may take it by reference.
/// Only a native function or a `$this->`, `self::` or `static::` call to a
/// method the class declares itself, taking that argument by value, is proven
/// harmless.
fn passed_to_unproven_call(body: &Node<'_>, name: &str, class: Option<&StmtClass<'_>>) -> bool {
    let mut unproven = false;
    inspect(body, &mut |node| {
        if unproven {
            return false;
        }
        let mut native_parameters = None;
        let (arguments, callee_name) = match node {
            Node::ExprFunctionCall(call) => {
                native_parameters = funccall::single_name_part(call.function.as_ref())
                    .and_then(|part| nativefunction::parameters(text(part.value)));
                (call.args.as_deref(), None)
            }
            Node::ExprNew(call) => (call.args.as_deref(), None),
            Node::ExprNullsafeMethodCall(call) => (call.args.as_deref(), None),
            Node::ExprMethodCall(call) => (
                call.args.as_deref(),
                localcallee::is_this(call.var.as_ref())
                    .then(|| identifier_name(call.method.as_ref()))
                    .flatten(),
            ),
            Node::ExprStaticCall(call) => (
                call.args.as_deref(),
                is_self_or_static(call.class.as_ref())
                    .then(|| identifier_name(call.call.as_ref()))
                    .flatten(),
            ),
            _ => return true,
        };
        for (position, argument) in arguments.unwrap_or_default().iter().enumerate() {
            let Node::Argument(argument) = argument else {
                unproven = true;
                break;
            };
            if variable_name(argument.expr.as_ref()) != Some(name) {
                continue;
            }
            let by_value = match &native_parameters {
                Some(parameters) => native_takes_by_value(parameters, position),
                None => takes_by_value(class, callee_name, position),
            };
            if argument.name.is_some() || argument.variadic_tkn.is_some() || !by_value {
                unproven = true;
                break;
            }
        }
        true
    });
    unproven
}

/// Whether a native function takes the argument at position by value; a
/// variadic last parameter covers every later position.
fn native_takes_by_value(parameters: &[nativefunction::Parameter], position: usize) -> bool {
    parameters
        .get(position)
        .or_else(|| parameters.last().filter(|parameter| parameter.variadic))
        .is_some_and(|parameter| !parameter.by_reference)
}

/// Whether the class's own method takes the argument at position by value; a
/// variadic last parameter covers every later position.
fn takes_by_value(class: Option<&StmtClass<'_>>, method_name: Option<&str>, position: usize) -> bool {
    let (Some(class), Some(method_name)) = (class, method_name) else {
        return false;
    };
    let Some(method) = localcallee::method(class, method_name) else {
        return false;
    };
    let parameters = method.params.as_deref().unwrap_or_default();
    if parameters.is_empty() {
        return false;
    }
    let index = position.min(parameters.len() - 1);
    let Node::Parameter(parameter) = &parameters[index] else {
        return false;
    };
    if parameter.ampersand_tkn.is_some() {
        return false;
    }
    index == position || parameter.variadic_tkn.is_some()
}

fn is_self_or_static(node: Option<&Node<'_>>) -> bool {
    // `self` parses as a Name, `static` as an Identifier
    if let Some(name) = identifier_name(node) {
        return name.eq_ignore_ascii_case("static");
    }
    single_name_part(node).is_some_and(|part| part.eq_ignore_ascii_case("self"))
}

fn single_name_part<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::Name(name)) = node else {
        return None;
    };
    match name.parts.as_deref() {
        Some([Node::NamePart(part)]) => Some(text(part.value)),
        _ => None,
    }
}

/// Whether a type text joins several types besides null: `int|string`, but
/// not `?int` or `int|null`.
fn is_union(type_name: &str) -> bool {
    type_name
        .split('|')
        .filter(|member| !member.eq_ignore_ascii_case("null"))
        .count()
        > 1
}

/// Whether a type text already admits null: `?int`, `int|null`.
fn allows_null(type_name: &str) -> bool {
    type_name.starts_with('?') || type_name.split('|').any(|member| member.eq_ignore_ascii_case("null"))
}

fn is_null_constant(node: Option<&Node<'_>>) -> bool {
    let Some(Node::ExprConstFetch(constant)) = node else {
        return false;
    };
    single_name_part(constant.r#const.as_ref()).is_some_and(|part| part.eq_ignore_ascii_case("null"))
}

fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = node else {
        return None;
    };
    identifier_name(variable.name.as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    /// A class with a private resolve() method.
    fn resolve(params: &str, return_type: &str, body: &str) -> String {
        format!(
            "<?php\nclass SomeClass\n{{\n    private function resolve({params}){return_type}\n    {{\n        {body}\n    }}\n}}"
        )
    }

    /// [`resolve`] with a sibling method declared after resolve().
    fn resolve_beside(params: &str, return_type: &str, body: &str, sibling: &str) -> String {
        format!(
            "<?php\nclass SomeClass\n{{\n    private function resolve({params}){return_type}\n    {{\n        {body}\n    }}\n\n    {sibling}\n}}"
        )
    }

    /// A class-like declaration holding the given method, which returns its
    /// $item parameter, followed by any other declarations.
    fn public_resolve(declaration: &str, method: &str, others: &str) -> String {
        format!("<?php\n{declaration}\n{{\n    {method}\n    {{\n        return $item;\n    }}\n}};\n{others}")
    }

    #[test]
    fn types_from_a_returned_class_parameter() {
        assert_rule(
            &AddPrivateMethodParamReturnType::new(),
            &resolve("ParamType $item", "", "return $item;"),
            &resolve("ParamType $item", ": ParamType", "return $item;"),
        );
    }

    #[test]
    fn types_from_a_parameter_a_call_takes_by_reference_and_keeps_its_type() {
        let bodies = [
            "array_splice($items, 1, 0, $items[0]); unset($items[2]); return $items;",
            "sort($items); return $items;",
        ];
        for body in bodies {
            assert_rule(
                &AddPrivateMethodParamReturnType::new(),
                &resolve("array $items", "", body),
                &resolve("array $items", ": array", body),
            );
        }
    }

    #[test]
    fn leaves_a_parameter_a_call_may_retype_untouched() {
        let bodies = [
            "$this->fill($items); return $items;",
            "if ($items === []) { return $items; } sort($items); return $items;",
            "preg_match('/a/', 'a', $items); return $items;",
        ];
        for body in bodies {
            let source = resolve("array $items", "", body);
            assert_rule(&AddPrivateMethodParamReturnType::new(), &source, &source);
        }
    }

    #[test]
    fn types_from_a_scalar_parameter() {
        assert_rule(
            &AddPrivateMethodParamReturnType::new(),
            &resolve("int $count, $other", "", "return $count;"),
            &resolve("int $count, $other", ": int", "return $count;"),
        );
    }

    #[test]
    fn copies_a_nullable_type_as_written() {
        assert_rule(
            &AddPrivateMethodParamReturnType::new(),
            &resolve("?\\App\\Item $item = null", "", "return $item;"),
            &resolve("?\\App\\Item $item = null", ": ?\\App\\Item", "return $item;"),
        );
    }

    #[test]
    fn types_when_every_return_yields_the_same_parameter() {
        assert_rule(
            &AddPrivateMethodParamReturnType::new(),
            &resolve("string $name", "", "if ($name === '') { return $name; } return $name;"),
            &resolve(
                "string $name",
                ": string",
                "if ($name === '') { return $name; } return $name;",
            ),
        );
    }

    #[test]
    fn types_a_parameter_passed_by_value_to_a_method_of_the_class() {
        assert_rule(
            &AddPrivateMethodParamReturnType::new(),
            &resolve_beside(
                "string $name",
                "",
                "$this->log($name); self::log($name); return $name;",
                "private function log(string $message) {}",
            ),
            &resolve_beside(
                "string $name",
                ": string",
                "$this->log($name); self::log($name); return $name;",
                "private function log(string $message) {}",
            ),
        );
    }

    #[test]
    fn leaves_a_parameter_passed_by_reference_to_a_method_of_the_class_untouched() {
        assert_rule(
            &AddPrivateMethodParamReturnType::new(),
            &resolve_beside(
                "string $name",
                "",
                "$this->clear($name); return $name;",
                "private function clear(&$value) {}",
            ),
            &resolve_beside(
                "string $name",
                "",
                "$this->clear($name); return $name;",
                "private function clear(&$value) {}",
            ),
        );
    }

    #[test]
    fn leaves_a_parameter_passed_to_a_variadic_by_reference_method_untouched() {
        assert_rule(
            &AddPrivateMethodParamReturnType::new(),
            &resolve_beside(
                "string $name",
                "",
                "$this->clear(1, $name); return $name;",
                "private function clear($first, &...$values) {}",
            ),
            &resolve_beside(
                "string $name",
                "",
                "$this->clear(1, $name); return $name;",
                "private function clear($first, &...$values) {}",
            ),
        );
    }

    #[test]
    fn leaves_a_parameter_passed_to_a_method_the_class_does_not_declare_untouched() {
        assert_rule(
            &AddPrivateMethodParamReturnType::new(),
            &resolve("string $name", "", "$this->log($name); return $name;"),
            &resolve("string $name", "", "$this->log($name); return $name;"),
        );
    }

    #[test]
    fn types_a_parameter_passed_by_value_to_a_native_function() {
        // reduced from ModifyBridge::parseItem() of RSS-Bridge
        let body = "if (array_key_exists('enclosures', $item)) {\n            $item['enclosures'][0] = 'x';\n        }\n        return $item;";
        assert_rule(
            &AddPrivateMethodParamReturnType::new(),
            &resolve("array $item", "", body),
            &resolve("array $item", ": array", body),
        );
    }

    #[test]
    fn leaves_a_parameter_passed_to_an_unknown_function_untouched() {
        let source = resolve("array $item", "", "normalize($item); return $item;");
        assert_rule(&AddPrivateMethodParamReturnType::new(), &source, &source);
    }

    #[test]
    fn leaves_a_parameter_passed_to_a_function_untouched() {
        assert_rule(
            &AddPrivateMethodParamReturnType::new(),
            &resolve("string $name", "", "settype($name, 'int'); return $name;"),
            &resolve("string $name", "", "settype($name, 'int'); return $name;"),
        );
    }

    #[test]
    fn leaves_a_parameter_passed_to_another_object_s_method_untouched() {
        assert_rule(
            &AddPrivateMethodParamReturnType::new(),
            &resolve("string $name", "", "$this->cleaner->clear($name); return $name;"),
            &resolve("string $name", "", "$this->cleaner->clear($name); return $name;"),
        );
    }

    #[test]
    fn leaves_untouched_when_returns_yield_different_parameters() {
        assert_rule(
            &AddPrivateMethodParamReturnType::new(),
            &resolve(
                "string $first, string $last",
                "",
                "if ($x) { return $first; } return $last;",
            ),
            &resolve(
                "string $first, string $last",
                "",
                "if ($x) { return $first; } return $last;",
            ),
        );
    }

    #[test]
    fn leaves_an_untyped_parameter_untouched() {
        assert_rule(
            &AddPrivateMethodParamReturnType::new(),
            &resolve("$item", "", "return $item;"),
            &resolve("$item", "", "return $item;"),
        );
    }

    #[test]
    fn leaves_a_reassigned_parameter_untouched() {
        assert_rule(
            &AddPrivateMethodParamReturnType::new(),
            &resolve("int $count", "", "$count = (string) $count; return $count;"),
            &resolve("int $count", "", "$count = (string) $count; return $count;"),
        );
    }

    #[test]
    fn leaves_a_compound_assigned_parameter_untouched() {
        assert_rule(
            &AddPrivateMethodParamReturnType::new(),
            &resolve("string $name", "", "$name .= 'x'; return $name;"),
            &resolve("string $name", "", "$name .= 'x'; return $name;"),
        );
    }

    #[test]
    fn leaves_a_foreach_overwritten_parameter_untouched() {
        assert_rule(
            &AddPrivateMethodParamReturnType::new(),
            &resolve("int $item", "", "foreach ($items as $item) {} return $item;"),
            &resolve("int $item", "", "foreach ($items as $item) {} return $item;"),
        );
    }

    #[test]
    fn leaves_a_reference_bound_parameter_untouched() {
        assert_rule(
            &AddPrivateMethodParamReturnType::new(),
            &resolve("int $item", "", "$alias = &$item; $alias = 'x'; return $item;"),
            &resolve("int $item", "", "$alias = &$item; $alias = 'x'; return $item;"),
        );
    }

    #[test]
    fn leaves_a_parameter_written_by_a_closure_untouched() {
        assert_rule(
            &AddPrivateMethodParamReturnType::new(),
            &resolve(
                "int $item",
                "",
                "$set = function () use (&$item) { $item = 'x'; }; return $item;",
            ),
            &resolve(
                "int $item",
                "",
                "$set = function () use (&$item) { $item = 'x'; }; return $item;",
            ),
        );
    }

    #[test]
    fn leaves_a_body_with_a_variable_variable_write_untouched() {
        assert_rule(
            &AddPrivateMethodParamReturnType::new(),
            &resolve("int $item", "", "$$key = 'x'; return $item;"),
            &resolve("int $item", "", "$$key = 'x'; return $item;"),
        );
    }

    #[test]
    fn leaves_a_by_reference_parameter_untouched() {
        assert_rule(
            &AddPrivateMethodParamReturnType::new(),
            &resolve("int &$item", "", "return $item;"),
            &resolve("int &$item", "", "return $item;"),
        );
    }

    #[test]
    fn leaves_a_variadic_parameter_untouched() {
        assert_rule(
            &AddPrivateMethodParamReturnType::new(),
            &resolve("int ...$items", "", "return $items;"),
            &resolve("int ...$items", "", "return $items;"),
        );
    }

    #[test]
    fn leaves_an_implicitly_nullable_parameter_untouched() {
        assert_rule(
            &AddPrivateMethodParamReturnType::new(),
            &resolve("int $item = null", "", "return $item;"),
            &resolve("int $item = null", "", "return $item;"),
        );
    }

    #[test]
    fn leaves_a_mixed_parameter_untouched() {
        assert_rule(
            &AddPrivateMethodParamReturnType::new(),
            &resolve("mixed $item", "", "return $item;"),
            &resolve("mixed $item", "", "return $item;"),
        );
    }

    #[test]
    fn leaves_untyped_when_a_path_falls_through() {
        assert_rule(
            &AddPrivateMethodParamReturnType::new(),
            &resolve("int $item", "", "if ($item) { return $item; }"),
            &resolve("int $item", "", "if ($item) { return $item; }"),
        );
    }

    #[test]
    fn leaves_a_generator_untouched() {
        assert_rule(
            &AddPrivateMethodParamReturnType::new(),
            &resolve("int $item", "", "yield 1; return $item;"),
            &resolve("int $item", "", "yield 1; return $item;"),
        );
    }

    #[test]
    fn leaves_a_public_method_untouched() {
        assert_rule(
            &AddPrivateMethodParamReturnType::new(),
            r#"<?php
class SomeClass
{
    public function resolve(ParamType $item)
    {
        return $item;
    }
}"#,
            r#"<?php
class SomeClass
{
    public function resolve(ParamType $item)
    {
        return $item;
    }
}"#,
        );
    }

    #[test]
    fn public_protected_types_a_public_method() {
        assert_rule(
            &AddPrivateMethodParamReturnType::public_protected(None, None),
            &public_resolve("class SomeClass", "public function resolve(ParamType $item)", ""),
            &public_resolve(
                "class SomeClass",
                "public function resolve(ParamType $item): ParamType",
                "",
            ),
        );
    }

    #[test]
    fn public_protected_types_a_protected_method() {
        assert_rule(
            &AddPrivateMethodParamReturnType::public_protected(None, None),
            &public_resolve("class SomeClass", "protected function resolve(int $item)", ""),
            &public_resolve("class SomeClass", "protected function resolve(int $item): int", ""),
        );
    }

    #[test]
    fn public_protected_types_a_method_of_a_class_whose_scanned_parent_does_not_declare_it() {
        assert_rule(
            &AddPrivateMethodParamReturnType::public_protected(None, None),
            &public_resolve(
                "class SomeClass extends Base",
                "public function resolve(int $item)",
                "class Base {}",
            ),
            &public_resolve(
                "class SomeClass extends Base",
                "public function resolve(int $item): int",
                "class Base {}",
            ),
        );
    }

    #[test]
    fn public_protected_types_a_method_of_an_anonymous_class() {
        assert_rule(
            &AddPrivateMethodParamReturnType::public_protected(None, None),
            &public_resolve("$object = new class", "public function resolve(int $item)", ""),
            &public_resolve("$object = new class", "public function resolve(int $item): int", ""),
        );
    }

    #[test]
    fn public_protected_leaves_a_private_method_to_the_private_rule() {
        assert_rule(
            &AddPrivateMethodParamReturnType::public_protected(None, None),
            &public_resolve("class SomeClass", "private function resolve(int $item)", ""),
            &public_resolve("class SomeClass", "private function resolve(int $item)", ""),
        );
    }

    #[test]
    fn public_protected_leaves_a_method_a_subclass_overrides_untouched() {
        let child = "class Child extends SomeClass { public function resolve(int $item) { return $this->load(); } }";
        assert_rule(
            &AddPrivateMethodParamReturnType::public_protected(None, None),
            &public_resolve("class SomeClass", "public function resolve(int $item)", child),
            &public_resolve("class SomeClass", "public function resolve(int $item)", child),
        );
    }

    #[test]
    fn public_protected_types_a_method_whose_override_returns_its_parameter_too() {
        let child = |return_type: &str| {
            format!(
                "class Child extends SomeClass {{ public function resolve(int $item){return_type} {{ return $item; }} }}"
            )
        };
        assert_rule(
            &AddPrivateMethodParamReturnType::public_protected(None, None),
            &public_resolve("class SomeClass", "public function resolve(int $item)", &child("")),
            &public_resolve(
                "class SomeClass",
                "public function resolve(int $item): int",
                &child(": int"),
            ),
        );
    }

    #[test]
    fn public_protected_leaves_a_method_of_a_class_with_an_unknown_parent_untouched() {
        assert_rule(
            &AddPrivateMethodParamReturnType::public_protected(None, None),
            &public_resolve(
                "class SomeClass extends \\Acme\\Missing",
                "public function resolve(int $item)",
                "",
            ),
            &public_resolve(
                "class SomeClass extends \\Acme\\Missing",
                "public function resolve(int $item)",
                "",
            ),
        );
    }

    #[test]
    fn public_protected_types_a_method_of_a_class_with_an_interface() {
        assert_rule(
            &AddPrivateMethodParamReturnType::public_protected(None, None),
            &public_resolve(
                "class SomeClass implements \\Countable",
                "public function resolve(int $item)",
                "",
            ),
            &public_resolve(
                "class SomeClass implements \\Countable",
                "public function resolve(int $item): int",
                "",
            ),
        );
    }

    #[test]
    fn public_protected_types_a_method_of_an_anonymous_class_with_a_native_parent() {
        assert_rule(
            &AddPrivateMethodParamReturnType::public_protected(None, None),
            &public_resolve(
                "$object = new class extends \\ArrayObject",
                "public function resolve(int $item)",
                "",
            ),
            &public_resolve(
                "$object = new class extends \\ArrayObject",
                "public function resolve(int $item): int",
                "",
            ),
        );
    }

    #[test]
    fn public_protected_leaves_a_magic_method_untouched() {
        assert_rule(
            &AddPrivateMethodParamReturnType::public_protected(None, None),
            &public_resolve("class SomeClass", "public function __get(string $item)", ""),
            &public_resolve("class SomeClass", "public function __get(string $item)", ""),
        );
    }

    #[test]
    fn public_protected_leaves_an_enum_method_untouched() {
        assert_rule(
            &AddPrivateMethodParamReturnType::public_protected(None, None),
            &public_resolve("enum SomeEnum", "public function resolve(int $item)", ""),
            &public_resolve("enum SomeEnum", "public function resolve(int $item)", ""),
        );
    }

    #[test]
    fn public_protected_leaves_a_union_parameter_type_untouched() {
        assert_rule(
            &AddPrivateMethodParamReturnType::public_protected(None, None),
            &public_resolve("class SomeClass", "public function resolve(int|string $item)", ""),
            &public_resolve("class SomeClass", "public function resolve(int|string $item)", ""),
        );
    }

    #[test]
    fn skips_below_php71() {
        let source = resolve("int $item", "", "return $item;");
        assert_rule(
            &AddPrivateMethodParamReturnType::with_version(Version::new(7, 0)),
            &source,
            &source,
        );
    }
}
