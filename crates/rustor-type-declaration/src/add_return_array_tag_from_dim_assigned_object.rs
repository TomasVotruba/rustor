//! Documents the returned array of a method or function that starts a variable as `[]`, appends objects of
//! one class to it inside a loop and returns it: `@return \Foo[]`.

use php_parser::ast::{ExprArrayDimFetch, ExprMethodCall, Node};
use php_parser::visitor::walk::for_each_child;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::arraydoc::{self, Function, TagWrites};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect;

/// Adds the `@return` item type of an array filled with appended objects.
#[derive(Default)]
pub struct AddReturnArrayTagFromDimAssignedObject;

impl Rule for AddReturnArrayTagFromDimAssignedObject {
    fn name(&self) -> &'static str {
        "add-return-array-tag-from-dim-assigned-object"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut writes = TagWrites::default();
        arraydoc::each(root, &mut |function| {
            let return_tag = arraydoc::tag_type(function.carrier, "@return", "").unwrap_or_default();
            if !function.allows_array_return() || arraydoc::is_useful_type(&return_tag) {
                return;
            }
            let Some(returned) = function.only_return_expr() else {
                return;
            };
            let name = arraydoc::variable_name(Some(returned));
            if name.is_empty() {
                return;
            }
            if let Some(class_name) = appended_class(function, name) {
                writes.add(function, "@return", "", format!("{class_name}[]"));
            }
        });
        let changed = !writes.is_empty();
        arraydoc::write_tags(context.arena, root, &writes);
        changed
    }
}

/// The class of the objects appended to the variable, when the body only ever starts it as `[]`, appends
/// objects of that one class inside a loop and returns it. Straight-line appends leave PHPStan a constant
/// array, which Rector does not document.
fn appended_class(function: &Function<'_, '_>, name: &str) -> Option<String> {
    let mut walker = AppendWalker {
        function,
        name,
        exclusive: true,
        initialized: false,
        class_names: Vec::new(),
    };
    for statement in function.body.unwrap_or_default() {
        if let Node::StmtExpression(expression) = statement
            && expression
                .expr
                .as_ref()
                .is_some_and(|expr| is_empty_array_assign(expr, name))
        {
            walker.initialized = true;
        }
        walker.walk(statement, false);
    }
    let first = walker.class_names.first()?;
    if !walker.exclusive || !walker.initialized {
        return None;
    }
    walker
        .class_names
        .iter()
        .all(|class_name| class_name.eq_ignore_ascii_case(first))
        .then(|| first.clone())
}

struct AppendWalker<'f, 't, 'a> {
    function: &'f Function<'t, 'a>,
    name: &'f str,
    exclusive: bool,
    initialized: bool,
    class_names: Vec<String>,
}

impl AppendWalker<'_, '_, '_> {
    /// Mirrors Rector's check that the variable is used only to start empty, take appends and be returned;
    /// any other use, or an item write into anything but a plain variable, breaks it.
    fn walk(&mut self, node: &Node<'_>, in_loop: bool) {
        inspect(node, &mut |current| {
            match current {
                Node::StmtForeach(_) | Node::StmtFor(_) | Node::StmtWhile(_) | Node::StmtDo(_) if !in_loop => {
                    for_each_child(current, &mut |child| self.walk(child, true));
                    return false;
                }
                Node::ExprAssign(assign) => {
                    if let Some(Node::ExprArrayDimFetch(dim_fetch)) = assign.var.as_ref() {
                        let variable = arraydoc::variable_name(dim_fetch.var.as_ref());
                        if variable.is_empty() {
                            self.exclusive = false;
                            return true;
                        }
                        if variable == self.name {
                            self.record_append(dim_fetch, assign.expr.as_ref(), in_loop);
                            return false;
                        }
                    }
                    if is_empty_array_assign(current, self.name) {
                        return false;
                    }
                }
                Node::StmtReturn(statement) => {
                    let returned_name = arraydoc::variable_name(statement.expr.as_ref());
                    if !returned_name.is_empty() {
                        if returned_name == self.name {
                            return false;
                        }
                        self.exclusive = false;
                    }
                }
                Node::ExprVariable(_) if arraydoc::variable_name(Some(current)) == self.name => {
                    self.exclusive = false;
                }
                _ => {}
            }
            true
        });
    }

    fn record_append(&mut self, dim_fetch: &ExprArrayDimFetch<'_>, value: Option<&Node<'_>>, in_loop: bool) {
        if dim_fetch.dim.is_some() || !in_loop {
            self.exclusive = false;
            return;
        }
        match value.and_then(|value| self.object_class(value)) {
            Some(class_name) => self.class_names.push(class_name),
            None => self.exclusive = false,
        }
    }

    /// The class of an appended object: a `new`, a typed parameter, or a call of a method of this class with
    /// a native class return type.
    fn object_class(&self, value: &Node<'_>) -> Option<String> {
        if let Node::ExprMethodCall(call) = value {
            return self.local_method_class(call);
        }
        self.function
            .value_type(value)
            .filter(|value_type| value_type.starts_with('\\'))
    }

    fn local_method_class(&self, call: &ExprMethodCall<'_>) -> Option<String> {
        if arraydoc::variable_name(call.var.as_ref()) != "$this" {
            return None;
        }
        let method_name = identifier_name(call.method.as_ref())?;
        let Some(Node::StmtClass(class)) = self.function.class else {
            return None;
        };
        class.stmts.iter().flatten().find_map(|statement| {
            let Node::StmtClassMethod(method) = statement else {
                return None;
            };
            let declared_name = identifier_name(method.name.as_ref())?;
            if !declared_name.eq_ignore_ascii_case(method_name) {
                return None;
            }
            Some(method.return_type.as_ref().and_then(arraydoc::class_name))
        })?
    }
}

fn is_empty_array_assign(expr: &Node<'_>, name: &str) -> bool {
    let Node::ExprAssign(assign) = expr else {
        return false;
    };
    if arraydoc::variable_name(assign.var.as_ref()) != name {
        return false;
    }
    matches!(assign.expr.as_ref(), Some(Node::ExprArray(array)) if array.items.as_ref().is_none_or(|items| items.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    const ITEM_TAG: &str = "/**\n     * @return \\App\\SomeItem[]\n     */\n    ";
    const LOOP: &str = "$items = [];\n        foreach ($keys as $key) {\n            $items[] = %s;\n        }\n        return $items;";

    fn fill(template: &str, value: &str) -> String {
        template.replacen("%s", value, 1)
    }

    fn method(docblock: &str, body: &str) -> String {
        format!(
            "<?php\nnamespace App;\n\nfinal class SomeClass\n{{\n    {docblock}public function provide(array $keys): array\n    {{\n        {body}\n    }}\n\n    private function createSomeItem(): SomeItem\n    {{\n        return new SomeItem();\n    }}\n}}"
        )
    }

    fn check(source: &str, expected: &str) {
        assert_rule(&AddReturnArrayTagFromDimAssignedObject, source, expected);
    }

    fn check_untouched(body: &str) {
        let source = method("", body);
        check(&source, &source);
    }

    #[test]
    fn adds_the_class_of_new_objects_appended_in_a_loop() {
        let body = fill(LOOP, "new SomeItem($key)");
        check(&method("", &body), &method(ITEM_TAG, &body));
    }

    #[test]
    fn reads_a_local_method_return_type() {
        let body = fill(LOOP, "$this->createSomeItem()");
        check(&method("", &body), &method(ITEM_TAG, &body));
    }

    #[test]
    fn overrides_a_bare_array_tag() {
        let body = fill(LOOP, "new SomeItem($key)");
        check(
            &method("/**\n     * @return array\n     */\n    ", &body),
            &method(ITEM_TAG, &body),
        );
    }

    #[test]
    fn skips_a_non_empty_start() {
        check_untouched(
            "$items = [1000];\n        foreach ($keys as $key) {\n            $items[] = new SomeItem($key);\n        }\n        return $items;",
        );
    }

    #[test]
    fn skips_a_keyed_write() {
        check_untouched(
            "$items = [];\n        foreach ($keys as $key) {\n            $items[1000] = new SomeItem($key);\n        }\n        return $items;",
        );
    }

    #[test]
    fn skips_an_append_outside_a_loop() {
        check_untouched("$items = [];\n        $items[] = new SomeItem();\n        return $items;");
    }

    #[test]
    fn skips_a_value_of_unknown_type() {
        check_untouched(&fill(LOOP, "$key"));
    }

    #[test]
    fn skips_a_property() {
        check_untouched(
            "$this->items = [];\n        foreach ($keys as $key) {\n            $this->items[] = new SomeItem($key);\n        }\n        return $this->items;",
        );
    }

    #[test]
    fn skips_another_use_of_the_variable() {
        check_untouched(
            "$items = [];\n        foreach ($keys as $key) {\n            $items[] = new SomeItem($key);\n        }\n        sort($items);\n        return $items;",
        );
    }
}
