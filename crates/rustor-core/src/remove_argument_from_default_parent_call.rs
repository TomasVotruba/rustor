//! Drops the trailing arguments of a `parent::method(...)` statement that pass
//! exactly the default of the parent parameter. The parent method must be
//! known to the collector, take no variadic and never read its own argument
//! list. Only literal ints, strings, booleans, null and empty arrays are
//! compared, by `===`. Named, unpacked and commented arguments stop the
//! trimming.

use std::sync::Arc;

use php_parser::ast::{Arena, Node};
use php_parser::visitor::nsresolver::attributes_resolved_name;

use rustor_base::classsignature::{Collector, literal_of};
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name, text};
use rustor_base::rule::internal::nodewalk::{comment_text, inspect_mut};
use rustor_base::rule::internal::paramremove::{has_comment_after, remove_items};

/// Removes parent call arguments equal to the parent default.
pub struct RemoveArgumentFromDefaultParentCall {
    collector: Arc<Collector>,
}

impl RemoveArgumentFromDefaultParentCall {
    pub fn with_collector(collector: Arc<Collector>) -> Self {
        RemoveArgumentFromDefaultParentCall { collector }
    }
}

impl Rule for RemoveArgumentFromDefaultParentCall {
    fn name(&self) -> &'static str {
        "remove-argument-from-default-parent-call"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["parent"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if class.extends.is_none() {
                return true;
            }
            let Some(class_fqn) = attributes_resolved_name(&class.attributes) else {
                return true;
            };
            for statement in class.stmts.iter_mut().flatten() {
                let Node::StmtClassMethod(method) = statement else {
                    continue;
                };
                if has_modifier(method, "private") || has_modifier(method, "abstract") {
                    continue;
                }
                let Some(Node::StmtStmtList(body)) = &mut method.stmt else {
                    continue;
                };
                for body_statement in body.stmts.iter_mut().flatten() {
                    changed |= self.trim_parent_call(arena, body_statement, class_fqn);
                }
            }
            true
        });
        changed
    }
}

impl RemoveArgumentFromDefaultParentCall {
    fn trim_parent_call<'a>(&self, arena: &'a Arena, statement: &mut Node<'a>, class_fqn: &str) -> bool {
        let Node::StmtExpression(expression) = statement else {
            return false;
        };
        let Some(Node::ExprStaticCall(call)) = &mut expression.expr else {
            return false;
        };
        let arguments = call.args.as_deref().unwrap_or_default();
        if !is_parent(call.class.as_ref()) || arguments.is_empty() {
            return false;
        }
        let Some(method_name) = identifier_name(call.call.as_ref()) else {
            return false;
        };
        for argument in arguments {
            let Node::Argument(argument) = argument else {
                return false;
            };
            if argument.name.is_some()
                || argument.variadic_tkn.is_some()
                || argument.ampersand_tkn.is_some()
                || argument.expr.is_none()
            {
                return false;
            }
        }
        let Some(parent_method) = self.collector.parent_method(class_fqn, method_name) else {
            return false;
        };
        if parent_method.visibility == "private"
            || parent_method.is_abstract
            || parent_method.reads_arguments
            || parent_method.params.iter().any(|parameter| parameter.variadic)
        {
            return false;
        }
        let mut drop = Vec::new();
        for (index, argument) in arguments.iter().enumerate().rev() {
            if index >= parent_method.params.len()
                || !comment_text(argument).is_empty()
                || has_comment_after(
                    arguments,
                    call.separator_tkns.as_deref(),
                    call.close_parenthesis_tkn,
                    index,
                )
            {
                break;
            }
            let Node::Argument(argument) = argument else {
                break;
            };
            let parameter = &parent_method.params[index];
            if !parameter.has_default
                || parameter.by_reference
                || !argument
                    .expr
                    .as_ref()
                    .is_some_and(|expr| literal_of(expr).identical(&parameter.default))
            {
                break;
            }
            drop.push(index);
        }
        if drop.is_empty() {
            return false;
        }
        remove_items(
            arena,
            &mut call.args,
            &mut call.separator_tkns,
            &mut call.close_parenthesis_tkn,
            &drop,
        );
        true
    }
}

fn is_parent(node: Option<&Node<'_>>) -> bool {
    let Some(Node::Name(name)) = node else {
        return false;
    };
    matches!(name.parts.as_deref(), Some([Node::NamePart(part)]) if text(part.value).eq_ignore_ascii_case("parent"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, with_root};

    const PARENT_CLASS: &str = "<?php
class SomeParent
{
    public function __construct(array $items = [], int $count = 0, ?string $name = null, string $label = 'none', float $ratio = 0.5) {}
    protected function reads($first = null) { return func_num_args(); }
    public function spread($first = null, ...$rest) {}
}
";

    fn check(source: &str, expected: &str) {
        let mut collector = Collector::new();
        with_root(PARENT_CLASS, |_, root| collector.collect(root));
        with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &RemoveArgumentFromDefaultParentCall::with_collector(Arc::new(collector)),
            source,
            expected,
        );
    }

    #[test]
    fn drops_trailing_arguments_equal_to_the_parent_defaults() {
        check(
            "<?php\nfinal class Child extends SomeParent\n{\n    public function __construct(string $value)\n    {\n        init($value);\n\n        parent::__construct([], 0, null, 'none');\n    }\n}",
            "<?php\nfinal class Child extends SomeParent\n{\n    public function __construct(string $value)\n    {\n        init($value);\n\n        parent::__construct();\n    }\n}",
        );
    }

    #[test]
    fn stops_at_the_first_argument_differing_from_its_default() {
        check(
            "<?php\nclass Child extends SomeParent\n{\n    public function __construct()\n    {\n        parent::__construct([1], 0, 'name', 'none');\n    }\n}",
            "<?php\nclass Child extends SomeParent\n{\n    public function __construct()\n    {\n        parent::__construct([1], 0, 'name');\n    }\n}",
        );
    }

    #[test]
    fn keeps_an_argument_of_another_type_than_the_default() {
        let source = "<?php\nclass Child extends SomeParent\n{\n    public function __construct()\n    {\n        parent::__construct([], '0');\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_float_default() {
        let source = "<?php\nclass Child extends SomeParent\n{\n    public function __construct()\n    {\n        parent::__construct([], 1, null, 'none', 0.5);\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_dynamic_argument() {
        let source = "<?php\nclass Child extends SomeParent\n{\n    public function __construct(array $items)\n    {\n        parent::__construct($items);\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_arguments_of_a_parent_method_reading_its_argument_list() {
        let source = "<?php\nclass Child extends SomeParent\n{\n    protected function reads($first = null)\n    {\n        parent::reads(null);\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_arguments_of_a_variadic_parent_method() {
        let source = "<?php\nclass Child extends SomeParent\n{\n    public function spread($first = null, ...$rest)\n    {\n        parent::spread(null);\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_named_arguments() {
        let source = "<?php\nclass Child extends SomeParent\n{\n    public function __construct()\n    {\n        parent::__construct(count: 0);\n    }\n}";
        check(source, source);
    }

    #[test]
    fn trims_the_builtin_exception_constructor() {
        check(
            "<?php\nfinal class Failure extends \\Exception\n{\n    public function __construct(string $message)\n    {\n        parent::__construct($message, 0, null);\n    }\n}",
            "<?php\nfinal class Failure extends \\Exception\n{\n    public function __construct(string $message)\n    {\n        parent::__construct($message);\n    }\n}",
        );
    }

    #[test]
    fn keeps_calls_to_an_unknown_parent() {
        let source = "<?php\nclass Child extends \\Vendor\\Unknown\n{\n    public function __construct()\n    {\n        parent::__construct([]);\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_argument_followed_by_a_comment() {
        let source = "<?php\nclass Child extends SomeParent\n{\n    public function __construct()\n    {\n        parent::__construct(\n            [1],\n            0, // no count yet\n        );\n    }\n}";
        check(source, source);
    }
}
