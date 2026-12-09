//! Adds a blank line before a statement that starts working with a new
//! variable, after two statements that worked with the previous one, so each
//! "create and configure" set reads as its own paragraph.

use php_parser::ast::{Arena, ExprPropertyFetch, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::blankline;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};

/// Separates assign-and-call sets on different variables in a function body.
#[derive(Default)]
pub struct NewlineBeforeNewAssignSet;

impl NewlineBeforeNewAssignSet {
    pub fn new() -> Self {
        NewlineBeforeNewAssignSet
    }
}

impl Rule for NewlineBeforeNewAssignSet {
    fn name(&self) -> &'static str {
        "newline-before-new-assign-set"
    }

    /// Walks the top-level statements of every method, function and closure.
    /// A file mixing PHP with inline HTML is left alone, since a blank line
    /// there is output.
    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if contains_inline_html(root) {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let statements = match node {
                Node::StmtClassMethod(method) => match method.stmt.as_mut() {
                    Some(Node::StmtStmtList(body)) => body.stmts.as_deref_mut(),
                    _ => None,
                },
                Node::StmtFunction(function) => function.stmts.as_deref_mut(),
                Node::ExprClosure(closure) => closure.stmts.as_deref_mut(),
                _ => None,
            };
            if let Some(statements) = statements {
                changed |= separate_sets(arena, statements);
            }
            true
        });
        changed
    }
}

/// Inserts a blank line before a statement on a new variable when the two
/// statements before it both worked on the same, other variable. Whether a
/// blank line may have been inserted.
fn separate_sets<'a>(arena: &'a Arena, statements: &mut [Node<'a>]) -> bool {
    let mut changed = false;
    let names: Vec<String> = statements.iter().map(statement_variable_name).collect();
    let lines: Vec<i32> = statements.iter().map(start_line).collect();
    for index in 2..statements.len() {
        let (previous_previous, previous, current) = (&names[index - 2], &names[index - 1], &names[index]);
        if !previous_previous.is_empty()
            && !previous.is_empty()
            && !current.is_empty()
            && previous == previous_previous
            && current != previous
            && lines[index] - lines[index - 1] == 1
        {
            blankline::insert_before(arena, &mut statements[index]);
            changed = true;
        }
    }
    changed
}

/// Names the variable an assign or method call statement works on:
/// `$value = ...`, `$value->call()` and `$value->property = ...` all work on
/// "value", `$this->property = ...` on "this->property" and
/// `self::$property = ...` on "static::property". Anything else yields "".
fn statement_variable_name(statement: &Node<'_>) -> String {
    let Node::StmtExpression(expression) = statement else {
        return String::new();
    };
    let target = match &expression.expr {
        Some(Node::ExprAssign(assign)) => assign.var.as_ref(),
        Some(Node::ExprMethodCall(call)) => call.var.as_ref(),
        _ => return String::new(),
    };
    let Some(target) = target else {
        return String::new();
    };
    // a local method call on $this
    if variable_name(target).as_deref() == Some("this") {
        return String::new();
    }
    let Node::ExprPropertyFetch(fetch) = target else {
        return named_target(target);
    };
    let mut fetch: &ExprPropertyFetch<'_> = fetch;
    while let Some(Node::ExprPropertyFetch(inner)) = &fetch.var {
        fetch = inner;
    }
    let Some(variable) = &fetch.var else {
        return String::new();
    };
    if variable_name(variable).as_deref() == Some("this") {
        return match identifier_name(fetch.prop.as_ref()) {
            Some(property) => format!("this->{property}"),
            None => String::new(),
        };
    }
    named_target(variable)
}

/// Names a plain variable or a static property; any other target has no
/// name to compare.
fn named_target(node: &Node<'_>) -> String {
    match node {
        Node::ExprVariable(_) => variable_name(node).unwrap_or_default(),
        // namespaced, so it never collides with a local variable of the same name
        Node::ExprStaticPropertyFetch(fetch) => fetch
            .prop
            .as_ref()
            .and_then(variable_name)
            .map(|name| format!("static::{name}"))
            .unwrap_or_default(),
        _ => String::new(),
    }
}

/// A plain variable's name without the dollar sign.
fn variable_name(node: &Node<'_>) -> Option<String> {
    let Node::ExprVariable(variable) = node else {
        return None;
    };
    let name = identifier_name(variable.name.as_ref())?;
    Some(name.strip_prefix('$').unwrap_or(name).to_string())
}

fn start_line(node: &Node<'_>) -> i32 {
    node.position().map_or(0, |position| position.start_line)
}

fn contains_inline_html(root: &Node<'_>) -> bool {
    let mut found = false;
    inspect(root, &mut |node| {
        if matches!(node, Node::StmtInlineHtml(_)) {
            found = true;
        }
        !found
    });
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&NewlineBeforeNewAssignSet::new(), source, expected);
    }

    fn unchanged(source: &str) {
        check(source, source);
    }

    #[test]
    fn separates_two_create_and_configure_sets() {
        check(
            "<?php\nfunction run()\n{\n    $value = new Value;\n    $value->setValue(5);\n    $value2 = new Value;\n    $value2->setValue(1);\n    $value3 = new Value;\n    $value3->setValue(1);\n}\n",
            "<?php\nfunction run()\n{\n    $value = new Value;\n    $value->setValue(5);\n\n    $value2 = new Value;\n    $value2->setValue(1);\n\n    $value3 = new Value;\n    $value3->setValue(1);\n}\n",
        );
    }

    #[test]
    fn follows_property_fetches_back_to_their_variable() {
        check(
            "<?php\nfunction run()\n{\n    $foo = new Value;\n    $foo->bar = new Value;\n    $foo->bar->bar = 5;\n    $bar = new Value;\n}\n",
            "<?php\nfunction run()\n{\n    $foo = new Value;\n    $foo->bar = new Value;\n    $foo->bar->bar = 5;\n\n    $bar = new Value;\n}\n",
        );
    }

    #[test]
    fn tells_this_properties_and_static_properties_apart() {
        check(
            "<?php\nfinal class Some\n{\n    public function run()\n    {\n        $this->foo = new Value;\n        $this->foo->bar = 1;\n        $this->bar = new Value;\n        self::$fooBar = new Value;\n        self::$fooBar->bar = 1;\n        self::$barFoo = new Value;\n    }\n}\n",
            "<?php\nfinal class Some\n{\n    public function run()\n    {\n        $this->foo = new Value;\n        $this->foo->bar = 1;\n\n        $this->bar = new Value;\n        self::$fooBar = new Value;\n        self::$fooBar->bar = 1;\n\n        self::$barFoo = new Value;\n    }\n}\n",
        );
    }

    #[test]
    fn keeps_a_static_property_apart_from_a_same_named_local_variable() {
        unchanged(
            "<?php\nfunction run()\n{\n    $files = Some::$files;\n    Some::$files = [];\n    Some::$path = null;\n}\n",
        );
    }

    #[test]
    fn works_inside_a_closure_with_tab_indentation() {
        check(
            "<?php\n$run = function () {\n\t$a = 1;\n\t$a->run();\n\t$b = 2;\n};\n",
            "<?php\n$run = function () {\n\t$a = 1;\n\t$a->run();\n\n\t$b = 2;\n};\n",
        );
    }

    #[test]
    fn keeps_a_this_property_apart_from_a_same_named_local_variable() {
        unchanged(
            "<?php\nfinal class Some\n{\n    public function __construct()\n    {\n        $query = [];\n        $this->query = $query;\n        $this->another = 'string';\n    }\n}\n",
        );
    }

    #[test]
    fn leaves_a_single_statement_per_variable_alone() {
        unchanged(
            "<?php\nfunction run()\n{\n    $matches = 1;\n    $anotherMatches = 5;\n    $this->someMethod();\n}\n",
        );
    }

    #[test]
    fn leaves_a_set_already_separated_or_after_a_multi_line_statement() {
        unchanged(
            "<?php\nfunction run()\n{\n    $value = new Value;\n    $value->setValue(5);\n\n    $value2 = new Value;\n    $value2->setValue(\n        1\n    );\n    $value3 = new Value;\n}\n",
        );
    }

    #[test]
    fn leaves_a_statement_behind_a_trailing_comment_alone() {
        unchanged(
            "<?php\nfunction run()\n{\n    $value = new Value;\n    $value->setValue(5); // five\n    $value2 = new Value;\n}\n",
        );
    }
}
