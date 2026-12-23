//! Adds a `@param` array docblock to an `array` parameter of a private method from the arguments its local calls
//! pass: `$this->run(['a', 'b'])` gives `run(array $items)` a `@param string[] $items`. A private method is
//! reachable only from its own class, so these calls are all it gets. Every argument has to be typed: an array
//! literal, `explode()`, a parameter of the calling method or a call to a method of the class, read from their
//! docblocks; a method also reached in a way the walk cannot follow is left alone. An untyped parameter passed in
//! a list literal makes it `mixed[]`, which is added only next to a known type, as Rector does.

use std::collections::HashMap;

use php_parser::ast::{ExprArray, ExprVariable, Node, Parameter, StmtClass, StmtClassMethod};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::arraydoc::{self, Kind, Literals, Type};
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::{docblock, localcallee, methodreturn};

pub struct AddParamArrayDocFromLocalCalls;

/// More item types are only a list of whatever the calls pass, e.g. a template context.
const MAX_ITEM_TYPES: usize = 3;

/// The `@param` types to write, per method address, as variable and type.
type Writes = HashMap<usize, Vec<(String, String)>>;

impl Rule for AddParamArrayDocFromLocalCalls {
    fn name(&self) -> &'static str {
        "add-param-array-doc-from-local-calls"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let imports = docclass::collect(root);
        let literals = Literals {
            imports: Some(&imports),
            keep_sole_constant: false,
        };
        let mut writes = Writes::new();
        localcallee::each_class(root, &mut |_, class| {
            if class.name.is_none() {
                return;
            }
            let Some(calls) = collect_calls(class) else {
                return;
            };
            let resolver = ArgumentResolver {
                class,
                literals: &literals,
                imports: &imports,
            };
            for statement in class.stmts.iter().flatten() {
                let Node::StmtClassMethod(method) = statement else {
                    continue;
                };
                let params = method.params.as_deref().unwrap_or_default();
                if params.is_empty() || !has_modifier(method, "private") {
                    continue;
                }
                let Some(method_name) = identifier_name(method.name.as_ref()) else {
                    continue;
                };
                let Some(Some(method_calls)) = calls.get(&method_name.to_lowercase()) else {
                    continue;
                };
                if method_calls.is_empty() {
                    continue;
                }
                for (position, parameter) in params.iter().enumerate() {
                    if let Node::Parameter(parameter) = parameter {
                        resolver.decorate(&mut writes, method, parameter, position, method_calls);
                    }
                }
            }
        });
        if writes.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node
                && let Some(tags) = writes.get(&method_key(method))
            {
                for (variable, type_text) in tags {
                    changed |= arraydoc::set_tag_type(
                        arena,
                        docblock::method_leading_token_mut(method),
                        "@param",
                        variable,
                        type_text,
                    );
                }
            }
            true
        });
        changed
    }
}

fn method_key(method: &StmtClassMethod<'_>) -> usize {
    std::ptr::from_ref(method) as usize
}

/// One local call of a method, with the method making it.
struct Call<'t, 'a> {
    arguments: &'t [Node<'a>],
    caller: &'t StmtClassMethod<'a>,
}

/// Gathers, per lowercased method name, the `$this->name()` and `static::name()` calls of the class. A name also
/// called on another object, passed as an unpacked or placeholder argument list, or spelled in a string - a
/// callable - maps to none, so its method is skipped; a call by a computed name could reach any method, so the
/// whole gathering is none.
fn collect_calls<'t, 'a>(class: &'t StmtClass<'a>) -> Option<HashMap<String, Option<Vec<Call<'t, 'a>>>>> {
    let mut calls: HashMap<String, Option<Vec<Call<'t, 'a>>>> = HashMap::new();
    let mut computed = false;
    for statement in class.stmts.iter().flatten() {
        let caller = match statement {
            Node::StmtClassMethod(method) => Some(&**method),
            _ => None,
        };
        let mut record = |name_node: Option<&Node<'_>>, local: bool, arguments: Option<&'t [Node<'a>]>| {
            let Some(name) = identifier_name(name_node) else {
                computed = true;
                return;
            };
            let arguments = arguments.unwrap_or_default();
            let entry = calls.entry(name.to_lowercase()).or_insert_with(|| Some(Vec::new()));
            let Some(existing) = entry else {
                return;
            };
            match caller {
                Some(caller) if local && plain_arguments(arguments) => existing.push(Call { arguments, caller }),
                _ => *entry = None,
            }
        };
        let mut strings = Vec::new();
        inspect(statement, &mut |node| {
            match node {
                Node::StmtClass(_) => return false,
                Node::ExprMethodCall(call) => record(
                    call.method.as_ref(),
                    localcallee::is_this(call.var.as_ref()),
                    call.args.as_deref(),
                ),
                Node::ExprNullsafeMethodCall(call) => record(call.method.as_ref(), false, call.args.as_deref()),
                Node::ExprStaticCall(call) => record(
                    call.call.as_ref(),
                    is_static_reference(call.class.as_ref()),
                    call.args.as_deref(),
                ),
                Node::ScalarString(string) => {
                    let raw = text(string.value);
                    if raw.len() >= 2 {
                        strings.push(raw[1..raw.len() - 1].to_lowercase());
                    }
                }
                _ => {}
            }
            true
        });
        for string in strings {
            calls.insert(string, None);
        }
    }
    (!computed).then_some(calls)
}

fn plain_arguments(arguments: &[Node<'_>]) -> bool {
    arguments.iter().all(|argument| {
        matches!(argument, Node::Argument(argument)
            if argument.expr.is_some()
                && argument.variadic_tkn.is_none()
                && argument.placeholder_tkn.is_none()
                && argument.ampersand_tkn.is_none())
    })
}

/// Whether a static call names `static`; Rector does not resolve a `self::` call to the class, so such a call
/// keeps the method out.
fn is_static_reference(class: Option<&Node<'_>>) -> bool {
    if let Some(identifier) = identifier_name(class) {
        return identifier.eq_ignore_ascii_case("static");
    }
    match class {
        Some(Node::Name(name)) => {
            matches!(name.parts.as_deref(), Some([Node::NamePart(part)]) if text(part.value).eq_ignore_ascii_case("static"))
        }
        _ => false,
    }
}

struct ArgumentResolver<'r, 't, 'a> {
    class: &'t StmtClass<'a>,
    literals: &'r Literals<'r>,
    imports: &'r Imports,
}

impl<'t, 'a> ArgumentResolver<'_, 't, 'a> {
    fn decorate(
        &self,
        writes: &mut Writes,
        method: &StmtClassMethod<'a>,
        parameter: &Parameter<'a>,
        position: usize,
        calls: &[Call<'t, 'a>],
    ) {
        if !parameter.r#type.as_ref().is_some_and(arraydoc::is_array_type)
            || parameter.variadic_tkn.is_some()
            || parameter.ampersand_tkn.is_some()
        {
            return;
        }
        if let Some(default_value) = &parameter.default_value {
            let Node::ExprArray(array) = default_value else {
                return;
            };
            if array.items.as_ref().is_some_and(|items| !items.is_empty()) {
                return;
            }
        }
        let name = arraydoc::variable_name(parameter.var.as_ref());
        let name = name.strip_prefix('$').unwrap_or(name);
        if name.is_empty() {
            return;
        }
        let variable = format!("${name}");
        let Some(existing) = self.param_tag_type(writes, method, &variable) else {
            return;
        };
        if arraydoc::is_useful_type(&existing) {
            return;
        }

        let mut types = Vec::new();
        for call in calls {
            let Some(argument) = argument_for(call.arguments, position, name) else {
                return;
            };
            let Some(argument) = argument else {
                continue;
            };
            if let Node::ExprArray(array) = argument
                && array.items.as_ref().is_none_or(|items| items.is_empty())
            {
                continue;
            }
            let Some(typ) = self.resolve(writes, argument, call.caller) else {
                return;
            };
            // an untyped array adds nothing
            if let Some(typ) = typ.without_bare_array() {
                types.push(typ);
            }
        }
        // a lone array of mixed says nothing past `array`; joined with a known one Rector still prints it
        if !types.iter().any(|typ| !typ.is_bare_mixed()) {
            return;
        }

        let typ = arraydoc::union(types).without_null().as_array();
        if !typ.is_array() || typ.has_nested_array() {
            return;
        }
        if typ
            .item
            .as_deref()
            .is_some_and(|item| item.kind == Kind::Union && item.members.len() > MAX_ITEM_TYPES)
        {
            return;
        }
        // a caller's docblock can be wrong; a callback that natively takes other items tells so
        if let Some(item) = typ.item.as_deref()
            && mapped_to_other_items(method, name, item)
        {
            return;
        }
        // PHPStan keeps a known array and an array of mixed apart, so the union is not bare and prints as `mixed[]`
        let printed = arraydoc::print(&typ).or_else(|| typ.is_bare_mixed().then(|| "mixed[]".to_string()));
        let Some(printed) = printed else {
            return;
        };
        if printed == existing {
            return;
        }
        writes.entry(method_key(method)).or_default().push((variable, printed));
    }

    /// The method's `@param` type of the variable, counting a type this rule already decided to write.
    fn param_tag_type(&self, writes: &Writes, method: &StmtClassMethod<'_>, variable: &str) -> Option<String> {
        let written = writes
            .get(&method_key(method))
            .and_then(|tags| tags.iter().rev().find(|(name, _)| name == variable));
        if let Some((_, type_text)) = written {
            return Some(type_text.clone());
        }
        arraydoc::tag_type(docblock::method_leading_token(method), "@param", variable)
    }

    /// Types an argument as PHPStan reads it at the call.
    fn resolve(&self, writes: &Writes, argument: &Node<'_>, caller: &StmtClassMethod<'_>) -> Option<Type> {
        match argument {
            Node::ExprArray(array) => self
                .literals
                .value(argument)
                .or_else(|| self.mixed_list(writes, array, caller)),
            Node::ExprConstFetch(_) => self.literals.value(argument),
            Node::ExprFunctionCall(call) if is_function(call.function.as_ref(), "explode") => {
                arraydoc::parse_doc("list<string>", None)
            }
            Node::ExprVariable(variable) => self.parameter_type(writes, variable, caller),
            Node::ExprMethodCall(call) if localcallee::is_this(call.var.as_ref()) => {
                self.return_type(call.method.as_ref())
            }
            Node::ExprStaticCall(call) if is_static_reference(call.class.as_ref()) => {
                self.return_type(call.call.as_ref())
            }
            _ => None,
        }
    }

    /// Types a list literal whose items are literals or untyped, undocumented parameters of the calling method as
    /// `mixed[]`, the way PHPStan generalizes it.
    fn mixed_list(&self, writes: &Writes, array: &ExprArray<'_>, caller: &StmtClassMethod<'_>) -> Option<Type> {
        let mut saw_mixed = false;
        for item in array.items.iter().flatten() {
            let Node::ExprArrayItem(item) = item else {
                return None;
            };
            if item.key.is_some() || item.ellipsis_tkn.is_some() || item.ampersand_tkn.is_some() {
                return None;
            }
            let Some(value) = &item.val else {
                continue;
            };
            if let Node::ExprVariable(variable) = value {
                let typ = self.parameter_type(writes, variable, caller)?;
                if typ.kind != Kind::Mixed {
                    return None;
                }
                saw_mixed = true;
                continue;
            }
            self.literals.value(value)?;
        }
        if !saw_mixed {
            return None;
        }
        arraydoc::parse_doc("array<int, mixed>", None)
    }

    /// Types a parameter of the calling method that its body never rebinds: its `@param` type, else its native
    /// type.
    fn parameter_type(
        &self,
        writes: &Writes,
        variable: &ExprVariable<'_>,
        caller: &StmtClassMethod<'_>,
    ) -> Option<Type> {
        let name = identifier_name(variable.name.as_ref()).unwrap_or_default();
        if name.is_empty() {
            return None;
        }
        for parameter in caller.params.iter().flatten() {
            let Node::Parameter(parameter) = parameter else {
                continue;
            };
            if arraydoc::variable_name(parameter.var.as_ref()) != name {
                continue;
            }
            if parameter.variadic_tkn.is_some()
                || parameter.ampersand_tkn.is_some()
                || parameter.default_value.is_some()
                || caller
                    .stmt
                    .as_ref()
                    .is_some_and(|body| methodreturn::is_written(body, name))
            {
                return None;
            }
            let doc_type = self.param_tag_type(writes, caller, name)?;
            return self.declared_type(&doc_type, parameter.r#type.as_ref());
        }
        None
    }

    /// Types a call to a method of the class by what it declares to return.
    fn return_type(&self, name_node: Option<&Node<'_>>) -> Option<Type> {
        let name = identifier_name(name_node)?;
        let method = localcallee::method(self.class, name)?;
        let doc_type = arraydoc::tag_type(docblock::method_leading_token(method), "@return", "")?;
        self.declared_type(&doc_type, method.return_type.as_ref())
    }

    /// Reads a docblock type, falling back to a native `array` or `?array`; no type at all is mixed.
    fn declared_type(&self, doc_type: &str, native_type: Option<&Node<'_>>) -> Option<Type> {
        if !doc_type.is_empty() {
            return arraydoc::parse_doc(doc_type, Some(self.imports));
        }
        let Some(native_type) = native_type else {
            return arraydoc::parse_doc("mixed", None);
        };
        if let Node::Nullable(nullable) = native_type
            && nullable.expr.as_ref().is_some_and(arraydoc::is_array_type)
        {
            return arraydoc::parse_doc("array|null", None);
        }
        if arraydoc::is_array_type(native_type) {
            return arraydoc::parse_doc("array", None);
        }
        None
    }
}

/// The argument a call passes to the parameter, by position or by name; an inner none means the call leaves it
/// to its default, an outer none that a named argument cannot be read.
fn argument_for<'t, 'a>(arguments: &'t [Node<'a>], position: usize, name: &str) -> Option<Option<&'t Node<'a>>> {
    for (index, argument) in arguments.iter().enumerate() {
        let Node::Argument(argument) = argument else {
            continue;
        };
        let Some(argument_name) = &argument.name else {
            if index == position {
                return Some(argument.expr.as_ref());
            }
            continue;
        };
        if identifier_name(Some(argument_name))? == name {
            return Some(argument.expr.as_ref());
        }
    }
    Some(None)
}

/// Whether the method passes the parameter to `array_map()` with a callback whose matching parameter natively
/// takes something other than the item type.
fn mapped_to_other_items(method: &StmtClassMethod<'_>, name: &str, item: &Type) -> bool {
    let Some(body) = &method.stmt else {
        return false;
    };
    let mut conflict = false;
    inspect(body, &mut |node| {
        let Node::ExprFunctionCall(call) = node else {
            return !conflict;
        };
        if !is_function(call.function.as_ref(), "array_map") {
            return !conflict;
        }
        let arguments = call.args.as_deref().unwrap_or_default();
        let callback_params = match arguments.first() {
            Some(Node::Argument(argument)) => match &argument.expr {
                Some(Node::ExprClosure(closure)) => closure.params.as_deref(),
                Some(Node::ExprArrowFunction(arrow)) => arrow.params.as_deref(),
                _ => None,
            },
            _ => None,
        };
        let Some(callback_params) = callback_params else {
            return !conflict;
        };
        for (index, argument) in arguments.iter().enumerate().skip(1) {
            let Node::Argument(argument) = argument else {
                continue;
            };
            let Some(Node::ExprVariable(variable)) = &argument.expr else {
                continue;
            };
            if identifier_name(variable.name.as_ref()).and_then(|variable| variable.strip_prefix('$')) != Some(name) {
                continue;
            }
            if let Some(Node::Parameter(parameter)) = callback_params.get(index - 1)
                && let Some(native_type) = &parameter.r#type
                && !accepts(native_type, item)
            {
                conflict = true;
            }
        }
        !conflict
    });
    conflict
}

/// Whether a native type takes the item type; a shape this cannot tell counts as taken.
fn accepts(native_type: &Node<'_>, item: &Type) -> bool {
    match item.kind {
        Kind::Union => return item.members.iter().all(|member| accepts(native_type, member)),
        Kind::Mixed | Kind::Never => return true,
        _ => {}
    }
    match native_type {
        Node::Nullable(nullable) => {
            return item.kind == Kind::Scalar && item.name == "null"
                || nullable.expr.as_ref().is_none_or(|expr| accepts(expr, item));
        }
        Node::Union(union) => return union.types.iter().flatten().any(|member| accepts(member, item)),
        _ => {}
    }
    let keyword = match native_type {
        Node::Identifier(identifier) => text(identifier.value).to_lowercase(),
        Node::Name(name) => match name.parts.as_deref() {
            Some([Node::NamePart(part)]) => text(part.value).to_lowercase(),
            _ => return item.kind == Kind::Object,
        },
        Node::NameFullyQualified(_) => return item.kind == Kind::Object,
        _ => return true,
    };
    match keyword.as_str() {
        "array" | "iterable" => matches!(item.kind, Kind::Array | Kind::List),
        "object" => item.kind == Kind::Object,
        "string" => item.kind == Kind::ClassString || item.kind == Kind::Scalar && item.name == "string",
        "int" | "bool" | "true" | "false" | "null" => item.kind == Kind::Scalar && item.name == keyword,
        "float" => item.kind == Kind::Scalar && matches!(item.name.as_str(), "float" | "int"),
        "mixed" | "callable" | "self" | "static" | "parent" => true,
        _ => item.kind == Kind::Object,
    }
}

fn is_function(function: Option<&Node<'_>>, expected: &str) -> bool {
    match function {
        Some(Node::Name(name)) => {
            matches!(name.parts.as_deref(), Some([Node::NamePart(part)]) if text(part.value).eq_ignore_ascii_case(expected))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn adds_the_passed_type() {
        assert_rule(
            &AddParamArrayDocFromLocalCalls,
            r#"<?php

final class SomeClass
{
    public function go()
    {
        $this->run(['item1', 'item2']);
    }

    private function run(array $items)
    {
    }
}"#,
            r#"<?php

final class SomeClass
{
    public function go()
    {
        $this->run(['item1', 'item2']);
    }

    /**
     * @param string[] $items
     */
    private function run(array $items)
    {
    }
}"#,
        );
    }

    #[test]
    fn unites_the_types_of_several_calls() {
        assert_rule(
            &AddParamArrayDocFromLocalCalls,
            r#"<?php

final class SomeClass
{
    public function go()
    {
        $this->run(['item1', 'item2']);
        $this->run([1, 2]);
    }

    private function run(array $items)
    {
    }
}"#,
            r#"<?php

final class SomeClass
{
    public function go()
    {
        $this->run(['item1', 'item2']);
        $this->run([1, 2]);
    }

    /**
     * @param int[]|string[] $items
     */
    private function run(array $items)
    {
    }
}"#,
        );
    }

    #[test]
    fn skips_more_than_three_item_types() {
        let source = r#"<?php

final class SomeClass
{
    public function go()
    {
        $this->render(['label' => 'Payment']);
        $this->render(['count' => 5]);
        $this->render(['enabled' => true]);
        $this->render(['items' => new \ArrayIterator(['a'])]);
    }

    private function render(array $context = [])
    {
    }
}"#;
        assert_rule(&AddParamArrayDocFromLocalCalls, source, source);
    }

    #[test]
    fn adds_three_item_types() {
        assert_rule(
            &AddParamArrayDocFromLocalCalls,
            r#"<?php

final class SomeClass
{
    public function go()
    {
        $this->run(['item1']);
        $this->run([123]);
        $this->run([true]);
    }

    private function run(array $items)
    {
    }
}"#,
            r#"<?php

final class SomeClass
{
    public function go()
    {
        $this->run(['item1']);
        $this->run([123]);
        $this->run([true]);
    }

    /**
     * @param bool[]|int[]|string[] $items
     */
    private function run(array $items)
    {
    }
}"#,
        );
    }

    #[test]
    fn splits_a_list_of_mixed_objects_into_arrays() {
        assert_rule(
            &AddParamArrayDocFromLocalCalls,
            r#"<?php

final class SomeClass
{
    public function go()
    {
        $this->run([new FirstField(), new SecondField()]);
    }

    private function run(array $fields)
    {
    }
}"#,
            r#"<?php

final class SomeClass
{
    public function go()
    {
        $this->run([new FirstField(), new SecondField()]);
    }

    /**
     * @param \FirstField[]|\SecondField[] $fields
     */
    private function run(array $fields)
    {
    }
}"#,
        );
    }

    #[test]
    fn maps_named_arguments() {
        assert_rule(
            &AddParamArrayDocFromLocalCalls,
            r#"<?php

final class SomeClass
{
    public function go()
    {
        $this->run(names: ['John'], items: [123]);
    }

    private function run(array $items, array $names)
    {
    }
}"#,
            r#"<?php

final class SomeClass
{
    public function go()
    {
        $this->run(names: ['John'], items: [123]);
    }

    /**
     * @param int[] $items
     * @param string[] $names
     */
    private function run(array $items, array $names)
    {
    }
}"#,
        );
    }

    #[test]
    fn reads_a_local_method_return_and_drops_null() {
        assert_rule(
            &AddParamArrayDocFromLocalCalls,
            r#"<?php

final class SomeClass
{
    public function go()
    {
        $this->run($this->getNames());
    }

    private function run(array $items)
    {
    }

    /**
     * @return string[]|null
     */
    private function getNames(): ?array
    {
        return null;
    }
}"#,
            r#"<?php

final class SomeClass
{
    public function go()
    {
        $this->run($this->getNames());
    }

    /**
     * @param string[] $items
     */
    private function run(array $items)
    {
    }

    /**
     * @return string[]|null
     */
    private function getNames(): ?array
    {
        return null;
    }
}"#,
        );
    }

    #[test]
    fn ignores_an_empty_array_argument() {
        assert_rule(
            &AddParamArrayDocFromLocalCalls,
            r#"<?php

final class SomeClass
{
    public function go()
    {
        $this->run(['item1']);
        $this->run([]);
    }

    private function run(array $items)
    {
    }
}"#,
            r#"<?php

final class SomeClass
{
    public function go()
    {
        $this->run(['item1']);
        $this->run([]);
    }

    /**
     * @param string[] $items
     */
    private function run(array $items)
    {
    }
}"#,
        );
    }

    #[test]
    fn skips_only_empty_arrays() {
        let source = r#"<?php

final class SomeClass
{
    public function go()
    {
        $this->run([]);
    }

    private function run(array $items)
    {
    }
}"#;
        assert_rule(&AddParamArrayDocFromLocalCalls, source, source);
    }

    #[test]
    fn widens_a_known_list_joined_with_a_list_of_an_untyped_parameter_to_mixed() {
        assert_rule(
            &AddParamArrayDocFromLocalCalls,
            r#"<?php
final class Runner
{
    public function go($value)
    {
        $this->run(['one']);
        $this->run([$value]);
    }

    private function run(array $items)
    {
    }
}"#,
            r#"<?php
final class Runner
{
    public function go($value)
    {
        $this->run(['one']);
        $this->run([$value]);
    }

    /**
     * @param mixed[] $items
     */
    private function run(array $items)
    {
    }
}"#,
        );
    }

    #[test]
    fn skips_a_list_of_an_untyped_parameter_alone() {
        let source = r#"<?php
final class Runner
{
    public function go($value)
    {
        $this->run([$value]);
    }

    private function run(array $items)
    {
    }
}"#;
        assert_rule(&AddParamArrayDocFromLocalCalls, source, source);
    }

    #[test]
    fn skips_a_public_method() {
        let source = r#"<?php

final class SomeClass
{
    public function go()
    {
        $this->run(['item1']);
    }

    public function run(array $items)
    {
    }
}"#;
        assert_rule(&AddParamArrayDocFromLocalCalls, source, source);
    }

    #[test]
    fn skips_a_nested_array() {
        let source = r#"<?php

final class SomeClass
{
    public function go()
    {
        $this->run([['name' => 'John']]);
    }

    private function run(array $rows)
    {
    }
}"#;
        assert_rule(&AddParamArrayDocFromLocalCalls, source, source);
    }

    #[test]
    fn skips_a_first_class_callable() {
        let source = r#"<?php

final class SomeClass
{
    public function go()
    {
        $this->run(['item1']);
        $this->run(...)([1]);
    }

    private function run(array $items)
    {
    }
}"#;
        assert_rule(&AddParamArrayDocFromLocalCalls, source, source);
    }

    #[test]
    fn skips_an_untyped_local_variable() {
        let source = r#"<?php

final class SomeClass
{
    public function go()
    {
        $items = json_decode('[]', true);
        $this->run($items);
    }

    private function run(array $items)
    {
    }
}"#;
        assert_rule(&AddParamArrayDocFromLocalCalls, source, source);
    }

    #[test]
    fn skips_items_a_map_callback_natively_types_otherwise() {
        let source = r#"<?php

final class Sso
{
    /**
     * @param ProviderInterface[] $providers
     */
    protected function setProviders(array $providers)
    {
        $this->_providers = $this->initProviders($providers);
    }

    private function _providers(): MemoizableArray
    {
        return $this->initProviders();
    }

    private function initProviders(array $configs = []): MemoizableArray
    {
        $providers = array_map(function(string $handle, array $config) {
            $config['handle'] = $handle;
            return $this->createAuthProvider($config);
        }, array_keys($configs), $configs);

        return new MemoizableArray($providers);
    }
}"#;
        assert_rule(&AddParamArrayDocFromLocalCalls, source, source);
    }

    #[test]
    fn keeps_items_a_map_callback_natively_accepts() {
        assert_rule(
            &AddParamArrayDocFromLocalCalls,
            r#"<?php

final class SomeClass
{
    public function go()
    {
        $this->run(['item1', 'item2']);
    }

    private function run(array $items)
    {
        return array_map(fn(string $item) => strtoupper($item), $items);
    }
}"#,
            r#"<?php

final class SomeClass
{
    public function go()
    {
        $this->run(['item1', 'item2']);
    }

    /**
     * @param string[] $items
     */
    private function run(array $items)
    {
        return array_map(fn(string $item) => strtoupper($item), $items);
    }
}"#,
        );
    }

    #[test]
    fn skips_a_useful_tag() {
        let source = r#"<?php

final class SomeClass
{
    public function go()
    {
        $this->run(['item1']);
    }

    /**
     * @param int[]|string[] $items
     */
    private function run(array $items)
    {
    }
}"#;
        assert_rule(&AddParamArrayDocFromLocalCalls, source, source);
    }
}
