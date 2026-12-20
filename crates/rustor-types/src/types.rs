//! Answers what the rules ask about types, for one file as it is: the type of an expression, the classes of an
//! object, whether one is a subtype of another.

use std::rc::Rc;

use php_parser::ast::{Node, is_reserved_type};
use php_parser::visitor::nsresolver::resolved_name;

use crate::classsignature::{Collector, type_of};
use crate::declarations::Declarations;
use crate::docclass::ClassHierarchy;
use crate::flow::{Atom, Type, TypeMap};
use crate::nodeutil::{name_text, text};
use crate::scope::{Scope, class_like_name, normalize};

/// The flow pass and the declarations of one tree, read once and shared by the rules until one changes it.
#[derive(Clone)]
pub struct FileTypes {
    pub flow: Rc<TypeMap>,
    declarations: Rc<Declarations>,
}

impl FileTypes {
    pub fn of(root: &Node<'_>, signatures: Option<&Collector>) -> Self {
        FileTypes {
            flow: Rc::new(TypeMap::of(root, signatures)),
            declarations: Rc::new(Declarations::of(root)),
        }
    }
}

/// The types of one file, with the class hierarchy of the project around it.
pub struct Types<'r> {
    file: FileTypes,
    hierarchy: Option<&'r dyn ClassHierarchy>,
}

impl<'r> Types<'r> {
    pub fn new(file: FileTypes, hierarchy: Option<&'r dyn ClassHierarchy>) -> Self {
        Types { file, hierarchy }
    }

    /// The type of an expression the flow pass proves, narrowed by every check before it.
    pub fn get(&self, expr: &Node<'_>) -> Option<&Type> {
        self.file.flow.get(expr)
    }

    /// Whether name is target, extends or implements it, or uses it as a trait, as far as the file and the project
    /// prove. False means "not proven".
    pub fn is_subtype(&self, name: &str, target: &str) -> bool {
        self.file.declarations.is_subtype(name, target, self.hierarchy)
    }

    /// Whether names is not empty and every one is a subtype of target, the union case included.
    pub fn all_subtypes(&self, names: &[String], target: &str) -> bool {
        !names.is_empty() && names.iter().all(|name| self.is_subtype(name, target))
    }

    /// The classes an object may be an instance of when it is not null: it is an instance of one of them. None means
    /// unknown, or that it may be something else than an object of a known class.
    pub fn object_types(&self, expr: &Node<'_>, scope: &Scope<'_, '_>) -> Option<Vec<String>> {
        if let Some(known) = self.file.flow.bound(expr) {
            return class_names(known, scope);
        }
        match expr {
            Node::ExprBrackets(brackets) => self.object_types(brackets.expr.as_ref()?, scope),
            Node::ExprNew(new) => match new.class.as_ref()? {
                class @ Node::StmtClass(_) => Some(vec![class_like_name(class)]),
                class => named_class(class, scope).map(|name| vec![name]),
            },
            _ => None,
        }
    }

    /// The classes the class part of a static call, a static property fetch or a class constant fetch refers to: a
    /// name, `self`, `static`, `parent`, or an object expression.
    pub fn class_types(&self, class: &Node<'_>, scope: &Scope<'_, '_>) -> Option<Vec<String>> {
        match class {
            Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_) | Node::Identifier(_) => {
                named_class(class, scope).map(|name| vec![name])
            }
            _ => self.object_types(class, scope),
        }
    }

    /// The classes a declared type allows besides null; None when it allows anything else.
    pub fn type_names(&self, type_node: &Node<'_>, scope: &Scope<'_, '_>) -> Option<Vec<String>> {
        match type_node {
            Node::Nullable(nullable) => self.type_names(nullable.expr.as_ref()?, scope),
            Node::Union(union) => {
                let mut names = Vec::new();
                for member in union.types.iter().flatten() {
                    if type_of(Some(member)).source.eq_ignore_ascii_case("null") {
                        continue;
                    }
                    names.extend(self.type_names(member, scope)?);
                }
                (!names.is_empty()).then_some(names)
            }
            Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_) => {
                named_class(type_node, scope).map(|name| vec![name])
            }
            _ => None,
        }
    }

    /// The single class an expression's value is an instance of, or null, and whether it may be null.
    pub fn nullable_object_type(&self, expr: &Node<'_>, scope: &Scope<'_, '_>) -> Option<(String, bool)> {
        let known = self.file.flow.bound(expr)?;
        let [name] = <[String; 1]>::try_from(class_names(known, scope)?).ok()?;
        Some((name, known.atoms().contains(&Atom::Null)))
    }
}

/// The classes of a type besides null, `static` read as the class around it.
fn class_names(known: &Type, scope: &Scope<'_, '_>) -> Option<Vec<String>> {
    let mut names: Vec<String> = Vec::new();
    for atom in known.atoms() {
        let name = match atom {
            Atom::Null => continue,
            Atom::Class(name) => name.to_string(),
            Atom::Static if scope.class_like.is_some() => scope.class_name.clone(),
            _ => return None,
        };
        if !names.contains(&name) {
            names.push(name);
        }
    }
    (!names.is_empty()).then_some(names)
}

/// The class a name refers to, `self`, `static` and `parent` included; the parser reads `static` as an identifier.
fn named_class(name_node: &Node<'_>, scope: &Scope<'_, '_>) -> Option<String> {
    let written;
    let name = match name_node {
        Node::Identifier(identifier) => {
            Some(text(identifier.value)).filter(|name| name.eq_ignore_ascii_case("static"))?
        }
        Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_) => match resolved_name(name_node) {
            Some(name) => name,
            // a fully qualified name an earlier rule wrote in names itself
            None if matches!(name_node, Node::NameFullyQualified(_)) => {
                written = name_text(name_node);
                &written
            }
            None => return None,
        },
        _ => return None,
    };
    if name.eq_ignore_ascii_case("self") || name.eq_ignore_ascii_case("static") {
        return scope.class_like.map(|_| scope.class_name.clone());
    }
    if name.eq_ignore_ascii_case("parent") {
        return Some(scope.parent_name.clone()).filter(|name| !name.is_empty());
    }
    (!is_reserved_type(name)).then(|| normalize(name).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nodeutil::identifier_name;
    use crate::scope::walk;
    use crate::testing::with_root;

    /// What ask answers for each returned expression, in source order.
    fn returned<T>(source: &str, ask: impl Fn(&Types<'_>, &Node<'_>, &Scope<'_, '_>) -> T) -> Vec<T> {
        with_root(&format!("<?php\n{source}"), |_, root| {
            let mut signatures = Collector::new();
            signatures.collect(root);
            let types = Types::new(FileTypes::of(root, Some(&signatures)), None);
            let mut answers = Vec::new();
            walk(root, &mut |node, scope| {
                if let Node::StmtReturn(statement) = node
                    && let Some(expr) = &statement.expr
                {
                    answers.push(ask(&types, expr, scope));
                }
            });
            answers
        })
    }

    /// The classes of each returned expression, `-` for an unknown one.
    fn classes(source: &str) -> Vec<String> {
        returned(source, |types, expr, scope| {
            types
                .object_types(expr, scope)
                .map_or("-".to_string(), |names| names.join("|"))
        })
    }

    #[test]
    fn object_types() {
        let cases = [
            ("function run(Foo $value) { return $value; }", "Foo"),
            ("function run(?Foo $value) { return $value; }", "Foo"),
            ("function run(Foo|Bar|null $value) { return $value; }", "Foo|Bar"),
            ("function run(Foo|string $value) { return $value; }", "-"),
            ("function run($value) { return $value; }", "-"),
            ("function run() { return new Foo; }", "Foo"),
            (
                "function run($flag) { if ($flag) { $value = new Foo; } else { $value = new Bar; } return $value; }",
                "Bar|Foo",
            ),
            (
                "function run($value) { if (!$value instanceof Foo) { return; } return $value; }",
                "Foo",
            ),
            ("class Foo { function run() { return $this; } }", "Foo"),
            ("trait Foo { function run() { return $this; } }", "Foo"),
            (
                "class Foo extends Bar { function run(parent $value) { return $value; } }",
                "Bar",
            ),
            (
                "class Foo { private Bar $bar; function run() { return $this->bar; } }",
                "Bar",
            ),
            ("class Foo { private Bar $bar { get { return $this->bar; } } }", "Bar"),
            (
                "class Foo { function get(): static {} function run(Foo $other) { return $other->get(); } }",
                "Foo",
            ),
        ];
        for (source, expected) in cases {
            assert_eq!(classes(source), [expected], "{source}");
        }
    }

    #[test]
    fn object_types_where_the_exact_type_is_open() {
        let class = "class Foo { function find(): ?Bar {} function run(Foo $foo, $value) { BODY } }";
        let cases = [
            // a check of the first call may narrow the second
            ("if ($foo->find() === null) { exit; } return $foo->find();", "Bar"),
            ("$bar = $foo->find(); $foo->find(); return $bar;", "Bar"),
            // no path gets here
            ("throw new Bar; $bar = new Bar; return $bar;", "Bar"),
            ("try { act(); } finally { log($foo); } return $foo;", "Foo"),
            ("$foo->missing($foo); return $foo;", "Foo"),
            ("$this->assertInstanceOf(Bar::class, $value); return $value;", "Bar"),
            (
                "\\Webmozart\\Assert\\Assert::isInstanceOf($value, Bar::class); return $value;",
                "Bar",
            ),
            ("$alias = &$foo; return $foo;", "-"),
        ];
        for (body, expected) in cases {
            assert_eq!(classes(&class.replace("BODY", body)), [expected], "{body}");
        }
    }

    #[test]
    fn names_an_anonymous_class() {
        let names =
            classes("function run() { $value = new class { function own() { return $this; } }; return $value; }");
        assert!(names[0].starts_with("class@anonymous"), "{names:?}");
        assert_eq!(names[0], names[1]);
    }

    #[test]
    fn nullable_object_type() {
        let source = "class Foo { function run(?Foo $a, Foo $b, Foo|Bar $c) { if ($a) { return $a; } elseif ($b) { return $b; } return $c; } }";
        let found = returned(
            &source
                .replace("if ($a)", "if (act())")
                .replace("elseif ($b)", "elseif (act())"),
            |types, expr, scope| types.nullable_object_type(expr, scope),
        );
        assert_eq!(
            found,
            [Some(("Foo".to_string(), true)), Some(("Foo".to_string(), false)), None]
        );
    }

    #[test]
    fn class_types() {
        let source = r"class Foo extends Bar { function run(Baz $baz) {
            return self::X; return static::X; return parent::X; return \Other::X; return $baz::X;
        } }";
        let found = returned(source, |types, expr, scope| {
            let Node::ExprClassConstFetch(fetch) = expr else {
                return None;
            };
            assert_eq!(identifier_name(fetch.r#const.as_ref()), Some("X"));
            types.class_types(fetch.class.as_ref()?, scope)?.pop()
        });
        let expected = ["Foo", "Foo", "Bar", "Other", "Baz"].map(|name| Some(name.to_string()));
        assert_eq!(found, expected);
    }

    #[test]
    fn is_subtype() {
        let source = r"interface A {} interface B extends A {} trait T {} class C implements B { use T; } class D extends C {}
            function run() { return 1; }";
        let cases = [
            ("D", "C", true),
            ("D", "a", true),
            ("D", "T", true),
            ("D", r"\B", true),
            ("A", "D", false),
            ("ReflectionMethod", "Reflector", true),
            ("Missing", "A", false),
        ];
        for (name, target, expected) in cases {
            let found = returned(source, |types, _, _| types.is_subtype(name, target));
            assert_eq!(found, [expected], "{name} {target}");
        }
    }
}
