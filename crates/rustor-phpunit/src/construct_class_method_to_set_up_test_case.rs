//! Moves a test case constructor into `setUp()`. In a `*Test`/`*TestCase`
//! class extending PHPUnit's TestCase directly, a constructor that reads none
//! of its parameters becomes `protected function setUp(): void` without its
//! `parent::__construct()` call, or its statements open an existing `setUp()`.
//!
//! A class with a data provider, a promoted parameter and a
//! `parent::__construct()` call that cannot be dropped are declined. The
//! `void` return type is added from PHP 7.1.

use std::collections::HashSet;

use php_parser::ast::{Arena, Identifier, IntoNode, Node, StmtClass, StmtClassMethod, Vec};
use php_parser::token::TokenId;
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{doc_comment, method_leading_token};
use rustor_base::rule::internal::methodreturn;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, remove_statements};
use rustor_base::rule::internal::tokens;

const TEST_CASE_CLASS: &str = "PHPUnit\\Framework\\TestCase";

/// Moves the constructors.
pub struct ConstructClassMethodToSetUpTestCase {
    pub php_version: Option<Version>,
}

impl Rule for ConstructClassMethodToSetUpTestCase {
    fn name(&self) -> &'static str {
        "construct-class-method-to-set-up-test-case"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["__construct"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if class.name.is_some() && class.extends.is_some() {
                changed |= self.refactor_class(context.arena, class);
            }
            false
        });
        changed
    }
}

impl ConstructClassMethodToSetUpTestCase {
    fn refactor_class<'a>(&self, arena: &'a Arena, class: &mut StmtClass<'a>) -> bool {
        let class_name = identifier_name(class.name.as_ref()).unwrap_or_default();
        if !class_name.ends_with("Test") && !class_name.ends_with("TestCase") {
            return false;
        }
        let parent = class.extends.as_ref().and_then(resolved_name).unwrap_or_default();
        if !parent.trim_start_matches('\\').eq_ignore_ascii_case(TEST_CASE_CLASS) {
            return false;
        }
        if has_data_provider(class) {
            return false;
        }

        let Some(statements) = class.stmts.as_mut() else {
            return false;
        };
        let mut constructor_index = None;
        let mut set_up_index = None;
        for (index, statement) in statements.iter().enumerate() {
            let Node::StmtClassMethod(method) = statement else {
                continue;
            };
            let name = identifier_name(method.name.as_ref())
                .unwrap_or_default()
                .to_ascii_lowercase();
            match name.as_str() {
                "__construct" => constructor_index = Some(index),
                "setup" => set_up_index = Some(index),
                _ => {}
            }
        }
        let Some(constructor_index) = constructor_index else {
            return false;
        };
        let Node::StmtClassMethod(constructor) = &statements[constructor_index] else {
            return false;
        };
        let Some(Node::StmtStmtList(body)) = &constructor.stmt else {
            return false;
        };
        if reads_parameter(constructor) {
            return false;
        }
        let keeps_parent_call = body.stmts.iter().flatten().any(|statement| {
            if is_parent_call(statement, "__construct") {
                return false;
            }
            let mut found = false;
            inspect(statement, &mut |node| {
                found |= matches!(node, Node::ExprStaticCall(_)) && is_parent_construct(node);
                !found
            });
            found
        });
        if keeps_parent_call {
            return false;
        }
        if let Some(set_up_index) = set_up_index
            && !matches!(&statements[set_up_index], Node::StmtClassMethod(set_up)
                if matches!(set_up.stmt, Some(Node::StmtStmtList(_))))
        {
            return false;
        }

        let Node::StmtClassMethod(constructor) = &mut statements[constructor_index] else {
            return true;
        };
        let Some(Node::StmtStmtList(body)) = &mut constructor.stmt else {
            return true;
        };
        let body_statements = body.stmts.get_or_insert_with(|| Vec::new_in(arena));
        remove_statements(arena, body_statements, &mut |statement| {
            is_parent_call(statement, "__construct")
        });

        let Some(set_up_index) = set_up_index else {
            self.rename_to_set_up(arena, constructor);
            return true;
        };
        let moved = std::mem::replace(body_statements, Vec::new_in(arena));
        let Node::StmtClassMethod(set_up) = &mut statements[set_up_index] else {
            return true;
        };
        let Some(Node::StmtStmtList(set_up_body)) = &mut set_up.stmt else {
            return true;
        };
        let set_up_statements = set_up_body.stmts.get_or_insert_with(|| Vec::new_in(arena));
        let insert_at = usize::from(
            set_up_statements
                .first()
                .is_some_and(|first| is_parent_call(first, "setUp")),
        );
        let rest: std::vec::Vec<Node<'a>> = set_up_statements.drain(insert_at..).collect();
        set_up_statements.extend(moved);
        set_up_statements.extend(rest);

        let mut index = 0;
        remove_statements(arena, statements, &mut |_| {
            index += 1;
            index - 1 == constructor_index
        });
        true
    }

    fn rename_to_set_up<'a>(&self, arena: &'a Arena, constructor: &mut StmtClassMethod<'a>) {
        if let Some(Node::Identifier(identifier)) = &mut constructor.name {
            identifier.value = Some(b"setUp");
            if let Some(token) = identifier.identifier_tkn {
                identifier.identifier_tkn = Some(tokens::with_value(arena, token, "setUp"));
            }
        }
        constructor.params = None;
        constructor.separator_tkns = None;
        if let Some(token) = constructor.close_parenthesis_tkn {
            constructor.close_parenthesis_tkn = Some(tokens::with_trivia(arena, token, None));
        }
        make_protected(arena, constructor);
        if self
            .php_version
            .is_none_or(|version| !version.less(&Version::new(7, 1)))
        {
            methodreturn::add_type(arena, constructor, "void");
        }
    }
}

/// Swaps the visibility modifier for `protected`, or adds one.
fn make_protected<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>) {
    for modifier in method.modifiers.iter_mut().flatten() {
        let Node::Identifier(identifier) = modifier else {
            continue;
        };
        if matches!(
            text(identifier.value).to_ascii_lowercase().as_str(),
            "public" | "private" | "protected"
        ) {
            identifier.value = Some(b"protected");
            if let Some(token) = identifier.identifier_tkn {
                identifier.identifier_tkn = Some(tokens::with_value(arena, token, "protected"));
            }
            return;
        }
    }
    // the new modifier takes over the leading trivia of the next token
    let modifiers = method.modifiers.get_or_insert_with(|| Vec::new_in(arena));
    let next_token = match modifiers.first_mut() {
        Some(Node::Identifier(identifier)) => &mut identifier.identifier_tkn,
        _ => &mut method.function_tkn,
    };
    let Some(next) = *next_token else {
        return;
    };
    let protected = tokens::with_trivia(
        arena,
        tokens::token(arena, TokenId::T_PROTECTED, "protected"),
        next.free_floating,
    );
    *next_token = Some(tokens::with_trivia(arena, next, tokens::whitespace(arena, " ")));
    modifiers.insert(
        0,
        Identifier {
            identifier_tkn: Some(protected),
            value: protected.value,
            ..Default::default()
        }
        .node(arena),
    );
}

/// Whether the constructor reads one of its parameters outside a
/// `parent::__construct()` call, or promotes one.
fn reads_parameter(constructor: &StmtClassMethod<'_>) -> bool {
    let mut names = HashSet::new();
    for param in constructor.params.iter().flatten() {
        let Node::Parameter(param) = param else {
            return true;
        };
        if param.modifiers.as_ref().is_some_and(|modifiers| !modifiers.is_empty()) {
            return true;
        }
        if let Some(Node::ExprVariable(variable)) = &param.var
            && let Some(Node::Identifier(identifier)) = &variable.name
        {
            names.insert(text(identifier.value));
        }
    }
    let Some(body) = &constructor.stmt else {
        return false;
    };
    let mut found = false;
    inspect(body, &mut |node| {
        match node {
            Node::ExprStaticCall(_) if is_parent_construct(node) => return false,
            Node::ExprVariable(variable) => match &variable.name {
                Some(Node::Identifier(identifier)) => found |= names.contains(text(identifier.value)),
                _ => found = true,
            },
            _ => {}
        }
        !found
    });
    found
}

fn is_parent_call(statement: &Node<'_>, method_name: &str) -> bool {
    let Node::StmtExpression(expression) = statement else {
        return false;
    };
    let Some(Node::ExprStaticCall(call)) = &expression.expr else {
        return false;
    };
    is_parent(call.class.as_ref())
        && identifier_name(call.call.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case(method_name))
}

fn is_parent_construct(node: &Node<'_>) -> bool {
    let Node::ExprStaticCall(call) = node else {
        return false;
    };
    is_parent(call.class.as_ref())
        && identifier_name(call.call.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("__construct"))
}

fn is_parent(class: Option<&Node<'_>>) -> bool {
    let Some(Node::Name(name)) = class else {
        return false;
    };
    matches!(name.parts.as_deref(), Some([Node::NamePart(part)]) if text(part.value).eq_ignore_ascii_case("parent"))
}

/// Whether a method of the class is fed by a data provider, by docblock tag or
/// attribute.
fn has_data_provider(class: &StmtClass<'_>) -> bool {
    class.stmts.iter().flatten().any(|statement| {
        let Node::StmtClassMethod(method) = statement else {
            return false;
        };
        let by_attribute = method.attr_groups.iter().flatten().any(|group| {
            let Node::AttributeGroup(group) = group else {
                return false;
            };
            group.attrs.iter().flatten().any(|attribute| {
                matches!(attribute, Node::Attribute(attribute)
                    if attribute.name.as_ref().and_then(resolved_name)
                        .is_some_and(|name| name.to_lowercase().contains("dataprovider")))
            })
        });
        by_attribute
            || doc_comment(method_leading_token(method))
                .is_some_and(|(_, comment)| comment.to_lowercase().contains("@dataprovider"))
    })
}

#[cfg(test)]
mod tests {
    use super::ConstructClassMethodToSetUpTestCase;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(
            &ConstructClassMethodToSetUpTestCase { php_version: None },
            source,
            expected,
        );
    }

    #[test]
    fn renames_the_constructor() {
        check(
            r"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\ConstructClassMethodToSetUpTestCaseRector\Fixture;

use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    private $someValue;

    public function __construct(?string $name = null, array $data = [], string $dataName = '')
    {
        $this->someValue = 1000;
        parent::__construct($name, $data, $dataName);
    }
}",
            r"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\ConstructClassMethodToSetUpTestCaseRector\Fixture;

use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    private $someValue;

    protected function setUp(): void
    {
        $this->someValue = 1000;
    }
}",
        );
    }

    #[test]
    fn renames_an_empty_constructor() {
        check(
            r"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\ConstructClassMethodToSetUpTestCaseRector\Fixture;

use PHPUnit\Framework\TestCase;

final class FileTestCase extends TestCase
{
    public function __construct($name = null)
    {
    }
}",
            r"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\ConstructClassMethodToSetUpTestCaseRector\Fixture;

use PHPUnit\Framework\TestCase;

final class FileTestCase extends TestCase
{
    protected function setUp(): void
    {
    }
}",
        );
    }

    #[test]
    fn prepends_to_an_existing_set_up() {
        check(
            r"<?php

use PHPUnit\Framework\TestCase;

final class ExistingSetUpTest extends TestCase
{
    public function __construct()
    {
        parent::__construct('name');
        $this->first = 1;
    }

    protected function setUp(): void
    {
        parent::setUp();
        $this->second = $this->first + 1;
    }
}",
            r"<?php

use PHPUnit\Framework\TestCase;

final class ExistingSetUpTest extends TestCase
{
    protected function setUp(): void
    {
        parent::setUp();
        $this->first = 1;
        $this->second = $this->first + 1;
    }
}",
        );
    }

    #[test]
    fn skips() {
        let sources = [
            r"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\ConstructClassMethodToSetUpTestCaseRector\Fixture;

use PHPUnit\Framework\TestCase;

final class SkipNonTestButHelper extends TestCase
{
    private $someValue;

    public function __construct()
    {
        $this->someValue = 1000;
    }
}",
            r"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\ConstructClassMethodToSetUpTestCaseRector\Fixture;

use PHPUnit\Framework\TestCase;

final class SkipParameterUsed extends TestCase
{
    public function __construct($param)
    {
        $this->initEarly($param);
    }

    private function initEarly($param)
    {
        echo 'init';
    }
}",
            r"<?php

use PHPUnit\Framework\TestCase;

final class SkipProviderTest extends TestCase
{
    public function __construct()
    {
        $this->value = 1;
    }

    /**
     * @dataProvider provide
     */
    public function testValue($value)
    {
    }
}",
        ];
        for source in sources {
            check(source, source);
        }
    }
}
