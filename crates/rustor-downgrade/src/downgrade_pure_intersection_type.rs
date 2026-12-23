//! Moves a pure intersection type, which PHP 8.1 added, from parameters and returns into the docblock.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{each_function_like, sorted_doc_type};

/// Downgrades pure intersection types.
#[derive(Default)]
pub struct DowngradePureIntersectionType;

impl Rule for DowngradePureIntersectionType {
    fn name(&self) -> &'static str {
        "downgrade-pure-intersection-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["&"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        each_function_like(root, &mut |function_like| {
            for index in 0..function_like.params().len() {
                let doc_type = match &function_like.params()[index] {
                    Node::Parameter(parameter) => match &parameter.r#type {
                        Some(type_node @ Node::Intersection(_)) => {
                            sorted_doc_type(type_node, &function_like.class_name)
                        }
                        _ => None,
                    },
                    _ => None,
                };
                if let Some(doc_type) = doc_type {
                    changed |= function_like.move_param_type_to_doc(arena, index, &doc_type);
                }
            }
            let doc_type = match function_like.return_type() {
                Some(type_node @ Node::Intersection(_)) => sorted_doc_type(type_node, &function_like.class_name),
                _ => None,
            };
            if let Some(doc_type) = doc_type {
                changed |= function_like.move_return_type_to_doc(arena, &doc_type);
            }
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradePureIntersectionType;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradePureIntersectionType, Version::new(8, 4), source, expected);
    }

    #[test]
    fn function_param_and_return() {
        check(
            r"<?php

namespace App;

use Baz\Bar;

function foo(Bar&\Qux $var): Bar&\Qux
{
    return $var;
}",
            r"<?php

namespace App;

use Baz\Bar;

/**
 * @param \Baz\Bar&\Qux $var
 * @return \Baz\Bar&\Qux
 */
function foo($var)
{
    return $var;
}",
        );
    }

    #[test]
    fn method_param() {
        check(
            r"<?php

namespace App;

use Baz\Bar;
final class SomeClass
{
    public function run(Bar&\Qux $value)
    {
    }
}",
            r"<?php

namespace App;

use Baz\Bar;
final class SomeClass
{
    /**
     * @param \Baz\Bar&\Qux $value
     */
    public function run($value)
    {
    }
}",
        );
    }

    #[test]
    fn closure_and_arrow_function_without_docblock() {
        check(
            r"<?php

$fn = function (\Bar&\Qux $var): \Bar&\Qux {
};
$arrow = fn (\Bar&\Qux $var) => $var;",
            "<?php

$fn = function ($var) {
};
$arrow = fn ($var) => $var;",
        );
    }

    #[test]
    fn skip_union_and_dnf_types() {
        let source = r"<?php

function foo(\Bar|\Qux $var, (\Bar&\Qux)|null $other): \Bar|null
{
}";
        check(source, source);
    }
}
