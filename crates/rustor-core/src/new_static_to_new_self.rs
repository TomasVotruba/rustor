//! Rewrites `new static` into `new self` inside a final class, where nothing
//! can extend the class and both create the same object.

use php_parser::ast::{Arena, Node, StmtClass};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope::{has_final_modifier, keyword};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token};

/// Replaces `new static` with `new self` in a final class.
#[derive(Default)]
pub struct NewStaticToNewSelf {
    treat_classes_as_final: bool,
}

impl NewStaticToNewSelf {
    pub fn new() -> Self {
        NewStaticToNewSelf::default()
    }

    /// Honours Rector's treatClassesAsFinal(): every class that is not
    /// abstract counts as final.
    pub fn treat_classes_as_final(&mut self) {
        self.treat_classes_as_final = true;
    }

    fn treats_as_final(&self, class: &StmtClass<'_>) -> bool {
        self.treat_classes_as_final
            && !class.modifiers.iter().flatten().any(|modifier| {
                matches!(modifier, Node::Identifier(identifier) if text(identifier.value).eq_ignore_ascii_case("abstract"))
            })
    }
}

impl Rule for NewStaticToNewSelf {
    fn name(&self) -> &'static str {
        "new-static-to-new-self"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node
                && (has_final_modifier(class) || self.treats_as_final(class))
            {
                for statement in class.stmts.iter_mut().flatten() {
                    changed |= rewrite_news(arena, statement);
                }
            }
            true
        });
        changed
    }
}

/// Swaps the class of every `new static` in a class body. A nested anonymous
/// class is its own scope, so only its arguments are visited. Returns whether any was swapped.
fn rewrite_news<'a>(arena: &'a Arena, node: &mut Node<'a>) -> bool {
    let mut changed = false;
    inspect_mut(node, &mut |child| match child {
        Node::StmtClass(class) => {
            for argument in class.args.iter_mut().flatten() {
                changed |= rewrite_news(arena, argument);
            }
            false
        }
        Node::ExprNew(new) => {
            if let Some(class) = &new.class
                && is_static(class)
            {
                let trivia = leading_token(class).and_then(|token| token.free_floating);
                new.class = Some(keyword(arena, "self", trivia));
                changed = true;
            }
            true
        }
        _ => true,
    });
    changed
}

fn is_static(class: &Node<'_>) -> bool {
    matches!(class, Node::Identifier(identifier) if text(identifier.value).eq_ignore_ascii_case("static"))
}

#[cfg(test)]
mod tests {
    use super::NewStaticToNewSelf;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&NewStaticToNewSelf::new(), source, expected);
    }

    #[test]
    fn replaces_new_static_in_a_final_class() {
        check(
            "<?php\nfinal class Foo\n{\n    public function build()\n    {\n        return new static();\n    }\n}",
            "<?php\nfinal class Foo\n{\n    public function build()\n    {\n        return new self();\n    }\n}",
        );
    }

    #[test]
    fn replaces_new_static_without_parentheses_and_in_a_closure() {
        check(
            "<?php\nfinal class Foo\n{\n    public function build()\n    {\n        return fn () => new static;\n    }\n}",
            "<?php\nfinal class Foo\n{\n    public function build()\n    {\n        return fn () => new self;\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_non_final_class() {
        check(
            "<?php\nclass Foo\n{\n    public function build()\n    {\n        return new static();\n    }\n}",
            "<?php\nclass Foo\n{\n    public function build()\n    {\n        return new static();\n    }\n}",
        );
    }

    #[test]
    fn keeps_new_static_inside_a_nested_anonymous_class() {
        check(
            "<?php\nfinal class Foo\n{\n    public function build()\n    {\n        return new class(new static()) {\n            public function make()\n            {\n                return new static();\n            }\n        };\n    }\n}",
            "<?php\nfinal class Foo\n{\n    public function build()\n    {\n        return new class(new self()) {\n            public function make()\n            {\n                return new static();\n            }\n        };\n    }\n}",
        );
    }

    #[test]
    fn keeps_new_self_and_other_classes() {
        check(
            "<?php\nfinal class Foo\n{\n    public function build()\n    {\n        return [new self(), new Bar()];\n    }\n}",
            "<?php\nfinal class Foo\n{\n    public function build()\n    {\n        return [new self(), new Bar()];\n    }\n}",
        );
    }

    #[test]
    fn treats_classes_as_final() {
        let mut rule = NewStaticToNewSelf::new();
        rule.treat_classes_as_final();
        assert_rule(
            &rule,
            "<?php\nclass Foo\n{\n    public function build()\n    {\n        return new static();\n    }\n}\nabstract class Bar\n{\n    public function build()\n    {\n        return new static();\n    }\n}",
            "<?php\nclass Foo\n{\n    public function build()\n    {\n        return new self();\n    }\n}\nabstract class Bar\n{\n    public function build()\n    {\n        return new static();\n    }\n}",
        );
    }
}
