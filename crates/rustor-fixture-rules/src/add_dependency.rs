//! Adds a constructor dependency to a class without a constructor, as the AddDependencyRector of Rector's copied
//! partial name import test and the AddConstructorDependencyRector of its inherited constructor test do.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Node, Vec};

use rustor_base::classsignature::{Collector, Method};
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::blankline;
use rustor_base::rule::internal::classmember::{methods, parse_members};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::scope;
use rustor_base::rule::internal::symfony::member_indent;

const NODE_FINDER: &str = r"private readonly \PhpParser\NodeFinder $nodeFinder";
const SOME_SERVICE: &str =
    r"private readonly \Rector\Tests\Issues\InheritedConstructorFromOtherFile\Source\SomeService $someService";

/// The modifiers of a promoted parameter, in the order Rector prints them.
const MODIFIER_ORDER: [&str; 7] = [
    "public",
    "protected",
    "private",
    "public(set)",
    "protected(set)",
    "private(set)",
    "readonly",
];

/// Adds the constructor with the promoted dependency, after the parameters of the nearest parent constructor,
/// which it calls, as Rector's ClassDependencyManipulator.
pub struct AddDependency {
    name: &'static str,
    dependency: &'static str,
    signatures: Arc<Collector>,
}

impl AddDependency {
    /// The rule of the copied partial name import test.
    pub fn with_collector(signatures: Arc<Collector>) -> Self {
        AddDependency {
            name: "add-dependency",
            dependency: NODE_FINDER,
            signatures,
        }
    }

    /// The rule of the inherited constructor test.
    pub fn some_service(signatures: Arc<Collector>) -> Self {
        AddDependency {
            name: "add-constructor-dependency",
            dependency: SOME_SERVICE,
            signatures,
        }
    }
}

impl Rule for AddDependency {
    fn name(&self) -> &'static str {
        self.name
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut constructors: HashMap<usize, String> = HashMap::new();
        scope::walk(root, &mut |node, scope| {
            if let Node::StmtClass(class) = node
                && class.name.is_some()
                && !methods(class).iter().any(|method| {
                    identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("__construct"))
                })
            {
                let parent = self.signatures.parent_method(&scope.class_name, "__construct");
                if let Some(code) = constructor(parent, self.dependency, &member_indent(class)) {
                    constructors.insert(node_address(node), code);
                }
            }
        });
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Some(code) = constructors.get(&node_address(node)) else {
                return true;
            };
            let Node::StmtClass(class) = node else {
                return true;
            };
            let statements = class.stmts.get_or_insert_with(|| Vec::new_in(arena));
            let position = statements
                .iter()
                .position(|statement| matches!(statement, Node::StmtClassMethod(_)))
                .unwrap_or(statements.len());
            // a blank line apart from the members around
            let code = if position > 0 {
                format!("\n{code}")
            } else {
                code.clone()
            };
            let Some(constructor) = parse_members(arena, &code).and_then(|mut members| members.pop()) else {
                return true;
            };
            if let Some(next) = statements.get_mut(position) {
                blankline::insert_before(arena, next);
            }
            statements.insert(position, constructor);
            changed = true;
            true
        });
        changed
    }
}

/// The constructor source; none when the parent one is private or a default of it cannot be copied.
fn constructor(parent: Option<&Method>, dependency: &str, indent: &str) -> Option<String> {
    let mut visibility = "public";
    let mut parameters = std::vec::Vec::new();
    let mut body = String::new();
    if let Some(parent) = parent.filter(|parent| parent.visibility != "private") {
        visibility = &parent.visibility;
        let mut arguments = std::vec::Vec::new();
        for parameter in &parent.params {
            if parameter.has_default && parameter.default_source.is_empty() {
                return None;
            }
            let mut code = String::new();
            for modifier in MODIFIER_ORDER {
                if parameter.modifiers.split(' ').any(|written| written == modifier) {
                    code.push_str(modifier);
                    code.push(' ');
                }
            }
            if !parameter.r#type.source.is_empty() {
                code.push_str(&parameter.r#type.source);
                code.push(' ');
            }
            code.push_str(if parameter.by_reference { "&" } else { "" });
            code.push_str(if parameter.variadic { "..." } else { "" });
            code.push_str(&format!("${}", parameter.name));
            if parameter.has_default {
                code.push_str(&format!(" = {}", parameter.default_source));
            }
            parameters.push(code);
            arguments.push(format!("${}", parameter.name));
        }
        body = format!("{indent}    parent::__construct({});\n", arguments.join(", "));
    }
    parameters.push(dependency.to_string());
    Some(format!(
        "\n{indent}{visibility} function __construct({})\n{indent}{{\n{body}{indent}}}",
        parameters.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::AddDependency;
    use rustor_base::testing::{assert_rule, collector};

    fn rule() -> AddDependency {
        AddDependency::with_collector(Arc::new(collector(&[
            "<?php\nnamespace App\\Source;\n\nuse App\\Source\\Sub;\n\nabstract class ParentWithPartialName\n{\n    public function __construct(Sub\\SomeDependency $someDependency)\n    {\n    }\n}\n",
            "<?php\nnamespace App;\n\nuse App\\Source\\ParentWithPartialName;\n\nfinal class Child extends ParentWithPartialName\n{\n}\n",
            "<?php\nnamespace App;\n\nfinal class Alone\n{\n    public function run()\n    {\n    }\n}\n",
        ])))
    }

    #[test]
    fn copies_the_parent_constructor_and_calls_it() {
        assert_rule(
            &rule(),
            "<?php\nnamespace App;\n\nuse App\\Source\\ParentWithPartialName;\n\nfinal class Child extends ParentWithPartialName\n{\n}\n",
            "<?php\nnamespace App;\n\nuse App\\Source\\ParentWithPartialName;\n\nfinal class Child extends ParentWithPartialName\n{\n    public function __construct(\\App\\Source\\Sub\\SomeDependency $someDependency, private readonly \\PhpParser\\NodeFinder $nodeFinder)\n    {\n        parent::__construct($someDependency);\n    }\n}\n",
        );
    }

    #[test]
    fn copies_the_promoted_parameters_of_a_parent_in_another_file() {
        let rule = AddDependency::some_service(Arc::new(collector(&[
            "<?php\nnamespace App\\Source;\n\nabstract class Deep\n{\n    public function __construct(protected string $name, readonly private int $age = 5)\n    {\n    }\n}\n",
            "<?php\nnamespace App;\n\nuse App\\Source\\Deep;\n\nfinal class Child extends Deep\n{\n}\n",
        ])));
        assert_rule(
            &rule,
            "<?php\nnamespace App;\n\nuse App\\Source\\Deep;\n\nfinal class Child extends Deep\n{\n}\n",
            "<?php\nnamespace App;\n\nuse App\\Source\\Deep;\n\nfinal class Child extends Deep\n{\n    public function __construct(protected string $name, private readonly int $age = 5, private readonly \\Rector\\Tests\\Issues\\InheritedConstructorFromOtherFile\\Source\\SomeService $someService)\n    {\n        parent::__construct($name, $age);\n    }\n}\n",
        );
    }

    #[test]
    fn adds_the_constructor_as_the_first_method() {
        assert_rule(
            &rule(),
            "<?php\nnamespace App;\n\nfinal class Alone\n{\n    public function run()\n    {\n    }\n}\n",
            "<?php\nnamespace App;\n\nfinal class Alone\n{\n    public function __construct(private readonly \\PhpParser\\NodeFinder $nodeFinder)\n    {\n    }\n\n    public function run()\n    {\n    }\n}\n",
        );
    }

    #[test]
    fn skips_a_class_with_a_constructor() {
        let source =
            "<?php\nnamespace App;\n\nfinal class Done\n{\n    public function __construct()\n    {\n    }\n}\n";
        assert_rule(&rule(), source, source);
    }
}
