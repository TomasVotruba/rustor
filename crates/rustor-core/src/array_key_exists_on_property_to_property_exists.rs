//! Rewrites an `array_key_exists('name', $lead)` call made on an object into the `property_exists($lead,
//! 'name')` call that asks the same question, only where the second argument is known to hold an object (a
//! TypeError in PHP 8.0): its type resolves to a class, or it is a variable assigned a `new` once and
//! written nowhere else - at file level with no other call in between.

use std::collections::HashSet;

use php_parser::ast::{ExprFunctionCall, Node};
use php_parser::typescope::{self, Scopes};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::literalvariable;
use rustor_base::rule::internal::nodewalk;

/// Replaces `array_key_exists()` on an object with `property_exists()`.
#[derive(Default)]
pub struct ArrayKeyExistsOnPropertyToPropertyExists {
    pub php_version: Option<Version>,
}

impl ArrayKeyExistsOnPropertyToPropertyExists {
    pub fn new(php_version: Option<Version>) -> Self {
        ArrayKeyExistsOnPropertyToPropertyExists { php_version }
    }
}

impl Rule for ArrayKeyExistsOnPropertyToPropertyExists {
    fn name(&self) -> &'static str {
        "array-key-exists-on-property-to-property-exists"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["array_key_exists"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return false;
        }
        let calls = matching_calls(root);
        if calls.is_empty() {
            return false;
        }
        let arena = context.arena;
        nodewalk::inspect_mut(root, &mut |node| {
            let Node::ExprFunctionCall(call) = node else {
                return true;
            };
            if !calls.contains(&address(call)) {
                return true;
            }
            if let Some(args) = call.args.as_mut() {
                args.swap(0, 1);
                let first = nodewalk::leading_token(&args[0]).and_then(|token| token.free_floating);
                let second = nodewalk::leading_token(&args[1]).and_then(|token| token.free_floating);
                nodewalk::set_leading_trivia(arena, &mut args[0], second);
                nodewalk::set_leading_trivia(arena, &mut args[1], first);
            }
            funccall::rename(arena, call, "property_exists");
            true
        });
        true
    }
}

fn address(call: &ExprFunctionCall<'_>) -> usize {
    std::ptr::from_ref(call) as usize
}

/// The addresses of the `array_key_exists()` calls whose subject provably holds an object.
fn matching_calls(root: &Node<'_>) -> HashSet<usize> {
    let scopes = typescope::collect(root);
    let new_objects: HashSet<usize> =
        literalvariable::arguments(root, "array_key_exists", 2, 1, &|expr| matches!(expr, Node::ExprNew(_)))
            .into_keys()
            .collect();
    let mut calls = HashSet::new();
    nodewalk::inspect(root, &mut |node| {
        if let Some(call) = funccall::named(node, "array_key_exists", 2)
            && is_on_object(call, &scopes, &new_objects)
        {
            calls.insert(address(call));
        }
        true
    });
    calls
}

fn is_on_object(call: &ExprFunctionCall<'_>, scopes: &Scopes<'_, '_>, new_objects: &HashSet<usize>) -> bool {
    let [key, subject] = call.args.as_deref().unwrap_or_default() else {
        return false;
    };
    if !nodewalk::comment_text(key).is_empty() || !nodewalk::comment_text(subject).is_empty() {
        return false;
    }
    let Node::Argument(subject) = subject else {
        return false;
    };
    let Some(expr) = subject.expr.as_ref() else {
        return false;
    };
    scopes.resolve_class(expr, call.position.as_ref()).is_some()
        || matches!(expr, Node::ExprVariable(variable) if new_objects.contains(&literalvariable::address(variable)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{apply_and_print, assert_rule};

    fn check(source: &str, expected: &str) {
        assert_rule(&ArrayKeyExistsOnPropertyToPropertyExists::default(), source, expected);
    }

    /// Wraps statements in a function, since a variable only resolves within a function scope.
    fn in_function(parameters: &str, body: &str) -> String {
        format!("<?php\nfunction run({parameters})\n{{\n{body}\n}}")
    }

    /// Wraps statements in a method of a class declaring a typed property.
    fn in_class(body: &str) -> String {
        format!(
            "<?php\nclass LeadChecker\n{{\n    private Lead $lead;\n\n    public function run()\n    {{\n{body}\n    }}\n}}"
        )
    }

    #[test]
    fn rewrites_a_typed_parameter_object() {
        check(
            &in_function("Lead $lead", "    array_key_exists('name', $lead);"),
            &in_function("Lead $lead", "    property_exists($lead, 'name');"),
        );
    }

    #[test]
    fn rewrites_a_variable_assigned_a_new_expression() {
        check(
            &in_function("", "    $lead = new Lead();\n    array_key_exists('name', $lead);"),
            &in_function("", "    $lead = new Lead();\n    property_exists($lead, 'name');"),
        );
    }

    #[test]
    fn rewrites_a_root_qualified_call() {
        check(
            &in_function("Lead $lead", "    \\array_key_exists('name', $lead);"),
            &in_function("Lead $lead", "    \\property_exists($lead, 'name');"),
        );
    }

    #[test]
    fn rewrites_an_uppercase_call() {
        check(
            &in_function("Lead $lead", "    ARRAY_KEY_EXISTS('name', $lead);"),
            &in_function("Lead $lead", "    property_exists($lead, 'name');"),
        );
    }

    #[test]
    fn rewrites_inside_a_condition() {
        check(
            &in_function("Lead $lead", "    if (array_key_exists('name', $lead)) {}"),
            &in_function("Lead $lead", "    if (property_exists($lead, 'name')) {}"),
        );
    }

    #[test]
    fn keeps_the_layout_of_a_multiline_call() {
        check(
            &in_function(
                "Lead $lead",
                "    array_key_exists(\n        'name',\n        $lead\n    );",
            ),
            &in_function(
                "Lead $lead",
                "    property_exists(\n        $lead,\n        'name'\n    );",
            ),
        );
    }

    #[test]
    fn leaves_untouched() {
        for source in [
            in_function("$subject", "    array_key_exists('name', $subject);"),
            in_function("array $row", "    array_key_exists('name', $row);"),
            in_function("iterable $rows", "    array_key_exists('name', $rows);"),
            in_function("", "    $row = ['name' => 1];\n    array_key_exists('name', $row);"),
            in_function(
                "Lead $lead",
                "    $lead = new Lead();\n    array_key_exists('name', $lead);",
            ),
            in_function("", "    array_key_exists('name', $lead);"),
            in_class("    array_key_exists('name', $this->lead);"),
            "<?php\n$lead = new Lead();\nrefresh();\narray_key_exists('name', $lead);".to_string(),
            "<?php\n$lead = new Lead();\n$lead = [];\narray_key_exists('name', $lead);".to_string(),
            in_function("Lead $lead", "    array_key_exists(/* the key */ 'name', $lead);"),
            in_function("Lead $lead", "    array_key_exists(key: 'name', array: $lead);"),
            in_function("Lead $lead", "    array_key_exists(...$args);"),
            in_function("Lead $lead", "    Some\\array_key_exists('name', $lead);"),
            in_function("Lead $lead", "    property_exists($lead, 'name');"),
        ] {
            check(&source, &source);
        }
    }

    #[test]
    fn rewrites_a_top_level_variable_assigned_a_new_expression() {
        check(
            "<?php\n$lead = new Lead();\narray_key_exists('name', $lead);",
            "<?php\n$lead = new Lead();\nproperty_exists($lead, 'name');",
        );
    }

    #[test]
    fn skips_before_php_80() {
        let source = in_function("Lead $lead", "    array_key_exists('name', $lead);");
        assert_rule(
            &ArrayKeyExistsOnPropertyToPropertyExists::new(Some(Version::new(7, 4))),
            &source,
            &source,
        );
    }

    #[test]
    fn prints_parsable_code() {
        let rewritten = apply_and_print(
            &ArrayKeyExistsOnPropertyToPropertyExists::default(),
            &in_function("Lead $lead", "    array_key_exists('name', $lead);"),
        );
        rustor_base::testing::with_root(&rewritten, |_, _| {});
    }
}
