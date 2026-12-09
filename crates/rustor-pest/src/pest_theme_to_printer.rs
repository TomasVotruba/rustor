//! Renames pest()->theme(), renamed in Pest 3.0.3, to pest()->printer() - port
//! of Rector's ThemeToPrinterRector.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::pest::{is_function_call, method_call_named, rename_method};

/// Turns `pest()->theme()` into `pest()->printer()`.
pub struct PestThemeToPrinter;

impl Rule for PestThemeToPrinter {
    fn name(&self) -> &'static str {
        "pest-theme-to-printer"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let matched = method_call_named(node, &["theme"])
                .is_some_and(|call| call.var.as_ref().is_some_and(|var| is_function_call(var, &["pest"])));
            if matched && let Node::ExprMethodCall(call) = node {
                rename_method(context.arena, call, "printer");
                changed = true;
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::PestThemeToPrinter;
    use rustor_base::testing::assert_rule;

    #[test]
    fn renames_theme_on_pest() {
        assert_rule(
            &PestThemeToPrinter,
            "<?php\npest()->theme()->compact();",
            "<?php\npest()->printer()->compact();",
        );
    }

    #[test]
    fn leaves_theme_on_another_object_untouched() {
        assert_rule(
            &PestThemeToPrinter,
            "<?php\n$config->theme()->compact();",
            "<?php\n$config->theme()->compact();",
        );
    }
}
