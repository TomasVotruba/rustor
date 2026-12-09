//! Adds a `@return T[]` tag to a method or function returning an array variable it starts empty and fills
//! only by appending values of one scalar type. The native return type must be absent or `array`, the
//! docblock must hold no `@return` yet, and the variable appears nowhere but in its `= []` resets, its
//! `[] =` appends and the returns.

use std::collections::HashMap;

use php_parser::ast::Node;
use php_parser::token::Token;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::arraydoc::set_tag_type;
use rustor_base::rule::internal::docblock::{
    count_tags, doc_comment, function_leading_token, function_leading_token_mut, method_leading_token,
    method_leading_token_mut,
};
use rustor_base::rule::internal::methodreturn::{
    always_returns, body_write_count, collect_returns, contains_yield, is_written, scalar_parameter_types,
};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};

/// Adds scalar array return tags from appended values.
#[derive(Default)]
pub struct AddScalarArrayReturnTagFromAssigns;

impl Rule for AddScalarArrayReturnTagFromAssigns {
    fn name(&self) -> &'static str {
        "add-scalar-array-return-tag-from-assigns"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            match node {
                Node::StmtClassMethod(method) => {
                    let Some(Node::StmtStmtList(list)) = &method.stmt else {
                        return true;
                    };
                    let item_type = item_type(
                        method_leading_token(method),
                        method.return_type.as_ref(),
                        method.params.as_deref(),
                        list.stmts.as_deref().unwrap_or_default(),
                    );
                    if let Some(item_type) = item_type {
                        changed = true;
                        set_tag_type(arena, method_leading_token_mut(method), "@return", "", &item_type);
                    }
                }
                Node::StmtFunction(function) => {
                    let item_type = item_type(
                        function_leading_token(function),
                        function.return_type.as_ref(),
                        function.params.as_deref(),
                        function.stmts.as_deref().unwrap_or_default(),
                    );
                    if let Some(item_type) = item_type {
                        changed = true;
                        set_tag_type(arena, function_leading_token_mut(function), "@return", "", &item_type);
                    }
                }
                _ => {}
            }
            true
        });
        changed
    }
}

/// The `T[]` return type to write, when every return yields an array variable filled with one scalar type.
fn item_type(
    carrier: Option<&Token<'_>>,
    return_type: Option<&Node<'_>>,
    params: Option<&[Node<'_>]>,
    body: &[Node<'_>],
) -> Option<String> {
    carrier?;
    if let Some(return_type) = return_type
        && !identifier_name(Some(return_type)).is_some_and(|name| name.eq_ignore_ascii_case("array"))
    {
        return None;
    }
    if let Some((_, comment)) = doc_comment(carrier)
        && count_tags(comment, "@return") > 0
    {
        return None;
    }

    let returns: Vec<_> = body.iter().flat_map(collect_returns).collect();
    if returns.is_empty() || !body.last().is_some_and(always_returns) || body.iter().any(contains_yield) {
        return None;
    }

    let mut variable_names = Vec::new();
    for return_node in returns {
        if let Some(Node::ExprArray(array)) = &return_node.expr
            && array.items.as_deref().unwrap_or_default().is_empty()
        {
            continue;
        }
        let name = variable_name(return_node.expr.as_ref());
        if name.is_empty() {
            return None;
        }
        variable_names.push(name);
    }
    if variable_names.is_empty() {
        return None;
    }

    let resolver = ScalarResolver {
        body,
        parameter_types: scalar_parameter_types(params),
    };
    let mut item_type: Option<String> = None;
    for name in variable_names {
        let variable_item_type = resolver.appended_type(name)?;
        if item_type
            .as_ref()
            .is_some_and(|item_type| *item_type != variable_item_type)
        {
            return None;
        }
        item_type = Some(variable_item_type);
    }
    item_type.map(|item_type| format!("{item_type}[]"))
}

struct ScalarResolver<'t, 'a> {
    body: &'t [Node<'a>],
    parameter_types: HashMap<String, String>,
}

impl ScalarResolver<'_, '_> {
    fn inspect_body(&self, visit: &mut dyn FnMut(&Node<'_>) -> bool) {
        for statement in self.body {
            inspect(statement, &mut |node| visit(node));
        }
    }

    /// The one scalar type appended to the named array variable, when the variable is only ever reset to `[]`,
    /// appended to and returned.
    fn appended_type(&self, name: &str) -> Option<String> {
        let (mut occurrences, mut allowed) = (0, 0);
        let mut initialized = false;
        let mut appended_types = Vec::new();
        let mut failed = false;

        self.inspect_body(&mut |node| {
            match node {
                Node::ExprVariable(variable) => {
                    if identifier_name(variable.name.as_ref()).is_none_or(|variable| variable == name) {
                        occurrences += 1;
                    }
                }
                Node::StmtReturn(return_node) => {
                    if variable_name(return_node.expr.as_ref()) == name {
                        allowed += 1;
                    }
                }
                Node::ExprAssign(assign) => {
                    if variable_name(assign.var.as_ref()) == name {
                        if let Some(Node::ExprArray(array)) = &assign.expr
                            && array.items.as_deref().unwrap_or_default().is_empty()
                        {
                            initialized = true;
                            allowed += 1;
                        }
                        return true;
                    }
                    let Some(Node::ExprArrayDimFetch(dim_fetch)) = &assign.var else {
                        return true;
                    };
                    if dim_fetch.dim.is_some() || variable_name(dim_fetch.var.as_ref()) != name {
                        return true;
                    }
                    allowed += 1;
                    match assign.expr.as_ref().and_then(|expr| self.scalar_type(expr, true)) {
                        Some(appended_type) => appended_types.push(appended_type),
                        None => failed = true,
                    }
                }
                _ => {}
            }
            true
        });

        if failed || !initialized || appended_types.is_empty() || occurrences != allowed {
            return None;
        }
        let first = appended_types[0].clone();
        appended_types
            .iter()
            .all(|appended_type| *appended_type == first)
            .then_some(first)
    }

    /// The native scalar type of an appended value. A local variable is followed one level deep, through its
    /// plain assignments.
    fn scalar_type(&self, expr: &Node<'_>, follow_variable: bool) -> Option<String> {
        let scalar = match expr {
            Node::ScalarString(_)
            | Node::ScalarEncapsed(_)
            | Node::ScalarHeredoc(_)
            | Node::ExprBinaryConcat(_)
            | Node::ExprCastString(_) => "string",
            Node::ScalarLnumber(_) | Node::ExprCastInt(_) => "int",
            Node::ScalarDnumber(_) | Node::ExprCastDouble(_) => "float",
            Node::ExprCastBool(_) => "bool",
            Node::ExprVariable(_) if follow_variable => return self.variable_type(expr),
            _ => return None,
        };
        Some(scalar.to_string())
    }

    fn variable_type(&self, variable: &Node<'_>) -> Option<String> {
        let name = variable_name(Some(variable));
        if name.is_empty() {
            return None;
        }
        if let Some(parameter_type) = self.parameter_types.get(name) {
            let written = self.body.iter().any(|statement| is_written(statement, name));
            return (!written).then(|| parameter_type.clone());
        }

        let mut assigned_type: Option<String> = None;
        let mut assigns = 0;
        let mut failed = false;
        self.inspect_body(&mut |node| {
            let Node::ExprAssign(assign) = node else {
                return true;
            };
            if variable_name(assign.var.as_ref()) != name {
                return true;
            }
            assigns += 1;
            let value_type = assign.expr.as_ref().and_then(|expr| self.scalar_type(expr, false));
            if value_type.is_none() || (assigned_type.is_some() && assigned_type != value_type) {
                failed = true;
            }
            assigned_type = value_type;
            true
        });

        let write_count: usize = self
            .body
            .iter()
            .map(|statement| body_write_count(statement, name))
            .sum();
        if failed || assigns == 0 || write_count != assigns {
            return None;
        }
        assigned_type
    }
}

fn variable_name<'a>(node: Option<&Node<'a>>) -> &'a str {
    match node {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()).unwrap_or_default(),
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn method(docblock: &str, return_type: &str, body: &str) -> String {
        format!(
            "<?php
class SomeClass
{{
    {docblock}public function getItems($values){return_type}
    {{
        {body}
    }}
}}"
        )
    }

    const TAG: &str = "/**\n     * @return string[]\n     */\n    ";

    #[test]
    fn rule_apply() {
        let follows_local = "$items = [];
        $current = '';
        foreach ($values as $value) {
            $current = (string) $value;
        }
        if ($current !== '') {
            $items[] = $current;
        }
        return $items;";
        let cases = [
            (
                "adds string[] to a method",
                method("", "", "$items = [];\n        $items[] = 'first';\n        $items[] = 'second';\n        return $items;"),
                method(TAG, "", "$items = [];\n        $items[] = 'first';\n        $items[] = 'second';\n        return $items;"),
            ),
            (
                "adds int[] beside a native array type",
                method("", ": array", "$numbers = [];\n        $numbers[] = 42;\n        $numbers[] = 100;\n        return $numbers;"),
                method(
                    "/**\n     * @return int[]\n     */\n    ",
                    ": array",
                    "$numbers = [];\n        $numbers[] = 42;\n        $numbers[] = 100;\n        return $numbers;",
                ),
            ),
            (
                "adds float[]",
                method("", "", "$floats = [];\n        $floats[] = 1.5;\n        $floats[] = 2.5;\n        return $floats;"),
                method(
                    "/**\n     * @return float[]\n     */\n    ",
                    "",
                    "$floats = [];\n        $floats[] = 1.5;\n        $floats[] = 2.5;\n        return $floats;",
                ),
            ),
            (
                "adds to a function",
                "<?php\nfunction getSomeItems()\n{\n    $items = [];\n    $items[] = 'hey';\n    return $items;\n}".to_string(),
                "<?php\n/**\n * @return string[]\n */\nfunction getSomeItems()\n{\n    $items = [];\n    $items[] = 'hey';\n    return $items;\n}".to_string(),
            ),
            ("follows a local string variable", method("", "", follows_local), method(TAG, "", follows_local)),
            (
                "skips an existing return tag",
                method("/**\n     * @return array\n     */\n    ", "", "$items = [];\n        $items[] = 'value';\n        return $items;"),
                method("/**\n     * @return array\n     */\n    ", "", "$items = [];\n        $items[] = 'value';\n        return $items;"),
            ),
            (
                "skips an iterable return type",
                method("", ": iterable", "$items = [];\n        $items[] = 'value';\n        return $items;"),
                method("", ": iterable", "$items = [];\n        $items[] = 'value';\n        return $items;"),
            ),
            (
                "skips mixed item types",
                method("", "", "$items = [];\n        $items[] = 'string';\n        $items[] = 123;\n        return $items;"),
                method("", "", "$items = [];\n        $items[] = 'string';\n        $items[] = 123;\n        return $items;"),
            ),
            (
                "skips a missing initialization",
                method("", "", "$items[] = 'value';\n        return $items;"),
                method("", "", "$items[] = 'value';\n        return $items;"),
            ),
            (
                "skips an explicit key",
                method("", "", "$items = [];\n        $items['key'] = 'value';\n        return $items;"),
                method("", "", "$items = [];\n        $items['key'] = 'value';\n        return $items;"),
            ),
            (
                "skips another write to the array",
                method("", "", "$items = [];\n        $items[] = 'value';\n        $items = $this->other();\n        return $items;"),
                method("", "", "$items = [];\n        $items[] = 'value';\n        $items = $this->other();\n        return $items;"),
            ),
            (
                "skips variables of different types",
                method("", "", "$strings = [];\n        $strings[] = 'a';\n        $numbers = [];\n        $numbers[] = 1;\n        if (rand(0, 1)) {\n            return $strings;\n        }\n        return $numbers;"),
                method("", "", "$strings = [];\n        $strings[] = 'a';\n        $numbers = [];\n        $numbers[] = 1;\n        if (rand(0, 1)) {\n            return $strings;\n        }\n        return $numbers;"),
            ),
        ];
        for (name, source, expected) in cases {
            eprintln!("case: {name}");
            assert_rule(&AddScalarArrayReturnTagFromAssigns, &source, &expected);
        }
    }
}
