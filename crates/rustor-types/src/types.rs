//! Answers what the rules ask about types, for one file as it is: the type of an expression, the classes of an
//! object, whether one is a subtype of another.

use std::cell::OnceCell;
use std::rc::Rc;

use php_parser::ast::{Node, is_reserved_type};
use php_parser::visitor::nsresolver::resolved_name;

use crate::classsignature::{Collector, DOC_KEYWORDS, type_of};
use crate::declarations::Declarations;
use crate::docblock;
use crate::docclass::{ClassHierarchy, Imports};
use crate::flow::{Atom, Kind, Type, TypeMap};
use crate::nodeutil::{identifier_name, name_text, node_id, text};
use crate::nodewalk::inspect;
use crate::scope::{Scope, class_like_name, is_anonymous_class, normalize};
use crate::variablescope::has_hidden_access_in_scope;

/// The flow pass and the declarations of one tree, each walked on first use and shared by the rules until one changes
/// the tree.
#[derive(Clone, Default)]
pub struct TypeCache {
    flow: Rc<OnceCell<Rc<TypeMap>>>,
    declarations: Rc<OnceCell<Declarations>>,
}

/// A tree whose types are walked on first use; erases the lifetime of its nodes.
trait Tree {
    fn flow(&self, signatures: Option<&Collector>, before_php80: bool) -> TypeMap;
    fn signatures(&self) -> Collector;
    fn declarations(&self) -> Declarations;
}

impl Tree for Node<'_> {
    fn flow(&self, signatures: Option<&Collector>, before_php80: bool) -> TypeMap {
        TypeMap::for_php(self, signatures, before_php80)
    }

    fn signatures(&self) -> Collector {
        let mut signatures = Collector::new();
        signatures.collect(self);
        signatures
    }

    fn declarations(&self) -> Declarations {
        Declarations::of(self)
    }
}

/// The signatures the flow pass reads a tree with.
#[derive(Clone, Copy)]
enum Signatures<'r> {
    Given(Option<&'r Collector>),
    /// What the tree declares itself, collected on first use.
    Alone,
}

/// The types of one tree, read with its signatures on first use.
#[derive(Clone)]
pub struct FileTypes<'r> {
    cache: TypeCache,
    tree: &'r dyn Tree,
    signatures: Signatures<'r>,
    before_php80: bool,
}

impl<'r> FileTypes<'r> {
    pub fn of(root: &'r Node<'_>, signatures: Option<&'r Collector>) -> Self {
        FileTypes {
            cache: TypeCache::default(),
            tree: root,
            signatures: Signatures::Given(signatures),
            before_php80: false,
        }
    }

    /// The types as the tree alone tells them, by the signatures it declares itself.
    pub fn alone(root: &'r Node<'_>) -> Self {
        FileTypes {
            cache: TypeCache::default(),
            tree: root,
            signatures: Signatures::Alone,
            before_php80: false,
        }
    }

    /// The same types as code before PHP 8.0 has them, see [`TypeMap::for_php`].
    pub fn before_php80(self, before_php80: bool) -> Self {
        FileTypes { before_php80, ..self }
    }

    /// The same types, walked into and read from cache.
    pub fn with_cache(self, cache: TypeCache) -> Self {
        FileTypes { cache, ..self }
    }

    pub fn cache(&self) -> &TypeCache {
        &self.cache
    }

    /// The type of every expression the flow pass proves.
    pub fn flow(&self) -> &Rc<TypeMap> {
        self.cache.flow.get_or_init(|| {
            Rc::new(match self.signatures {
                Signatures::Given(signatures) => self.tree.flow(signatures, self.before_php80),
                Signatures::Alone => self.tree.flow(Some(&self.tree.signatures()), self.before_php80),
            })
        })
    }

    fn declarations(&self) -> &Declarations {
        self.cache.declarations.get_or_init(|| self.tree.declarations())
    }
}

/// The types of one file, with the class hierarchy of the project around it.
pub struct Types<'r> {
    file: FileTypes<'r>,
    hierarchy: Option<&'r dyn ClassHierarchy>,
}

impl<'r> Types<'r> {
    pub fn new(file: FileTypes<'r>, hierarchy: Option<&'r dyn ClassHierarchy>) -> Self {
        Types { file, hierarchy }
    }

    /// The type of an expression the flow pass proves, narrowed by every check before it.
    pub fn get(&self, expr: &Node<'_>) -> Option<&Type> {
        self.file.flow().get(expr)
    }

    /// The type of an expression with the `@var` of the properties it reads, as PHPStan's `getType` reads it.
    pub fn documented(&self, expr: &Node<'_>) -> Option<&Type> {
        self.file.flow().documented(expr)
    }

    /// The type of an expression, or the widest one it may hold; the pass looks through the brackets of a condition.
    pub fn bound(&self, expr: &Node<'_>) -> Option<&Type> {
        self.file.flow().bound(expr).or_else(|| match expr {
            Node::ExprBrackets(brackets) => self.bound(brackets.expr.as_ref()?),
            _ => None,
        })
    }

    /// Whether some path leaves the variable read undefined.
    pub fn is_maybe_undefined(&self, expr: &Node<'_>) -> bool {
        self.file.flow().is_maybe_undefined(expr)
    }

    /// The one native type an expression has, Unknown where the pass proves none or several.
    pub fn kind(&self, expr: &Node<'_>) -> Kind {
        self.bound(expr).map_or(Kind::Unknown, Type::kind)
    }

    /// The one native type an expression has whenever it is not null, Unknown for one that is never null.
    pub fn nullable_kind(&self, expr: &Node<'_>) -> Kind {
        self.bound(expr)
            .filter(|known| known.atoms().contains(&Atom::Null))
            .map_or(Kind::Unknown, |known| known.without_null().kind())
    }

    /// [`Self::bound`] with the `@var` of the properties read, as PHPStan's `getType` reads it.
    fn documented_bound(&self, expr: &Node<'_>) -> Option<&Type> {
        self.documented(expr).or_else(|| self.bound(expr))
    }

    /// Whether name is target, extends or implements it, or uses it as a trait, as far as the file and the project
    /// prove. False means "not proven".
    pub fn is_subtype(&self, name: &str, target: &str) -> bool {
        self.file.declarations().is_subtype(name, target, self.hierarchy)
    }

    /// Whether names is not empty and every one is a subtype of target, the union case included.
    pub fn all_subtypes(&self, names: &[String], target: &str) -> bool {
        !names.is_empty() && names.iter().all(|name| self.is_subtype(name, target))
    }

    /// The classes an object may be an instance of when it is not null: it is an instance of one of them. None means
    /// unknown, or that it may be something else than an object of a known class.
    pub fn object_types(&self, expr: &Node<'_>, scope: &Scope<'_, '_>) -> Option<Vec<String>> {
        if let Some(known) = self.bound(expr) {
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

    /// Like [`Self::object_types`], with the `@var` of the properties read, as PHPStan's `getType` reads it.
    pub fn documented_object_types(&self, expr: &Node<'_>, scope: &Scope<'_, '_>) -> Option<Vec<String>> {
        match self.documented(expr) {
            Some(known) => class_names(known, scope),
            None => self.object_types(expr, scope),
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

    /// The single named class an expression's value is an instance of, or null, and whether it may be null.
    pub fn nullable_object_type(&self, expr: &Node<'_>, scope: &Scope<'_, '_>) -> Option<(String, bool)> {
        nullable_object_type(self.bound(expr)?, scope)
    }

    /// Like [`Self::nullable_object_type`], with the `@var` of the properties read, as PHPStan's `getType` reads it.
    pub fn documented_nullable_object_type(&self, expr: &Node<'_>, scope: &Scope<'_, '_>) -> Option<(String, bool)> {
        nullable_object_type(self.documented_bound(expr)?, scope)
    }
}

fn nullable_object_type(known: &Type, scope: &Scope<'_, '_>) -> Option<(String, bool)> {
    let [name] = <[String; 1]>::try_from(class_names(known, scope)?).ok()?;
    (!is_anonymous_class(&name)).then(|| (name, known.atoms().contains(&Atom::Null)))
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

/// The classes besides null the `@param` tag of the enclosing method or function gives a variable, as PHPStan reads
/// it with docblocks: for a parameter without a native type or a default, which the function only calls methods or
/// reads properties on. None when the tag names anything else than classes.
pub fn doc_param_classes(expr: &Node<'_>, scope: &Scope<'_, '_>, imports: &Imports) -> Option<Vec<String>> {
    let Node::ExprVariable(variable) = expr else {
        return None;
    };
    let name = identifier_name(variable.name.as_ref())?;
    let function = scope.function?;
    let (params, carrier) = match function {
        Node::StmtClassMethod(method) => (method.params.as_deref(), docblock::method_leading_token(method)),
        Node::StmtFunction(declared) => (declared.params.as_deref(), docblock::function_leading_token(declared)),
        _ => return None,
    };
    let param = params.unwrap_or_default().iter().find_map(|param| match param {
        Node::Parameter(param) if param.var.as_ref().and_then(variable_name) == Some(name) => Some(param),
        _ => None,
    })?;
    if param.r#type.is_some() || param.default_value.is_some() || param.ampersand_tkn.is_some() {
        return None;
    }
    let (_, doc) = docblock::doc_comment(carrier)?;
    if doc.contains("@phpstan-param") || doc.contains("@psalm-param") {
        return None;
    }
    let parsed = docblock::parse(doc);
    let [tag] = &parsed.params.iter().filter(|tag| tag.name == name).collect::<Vec<_>>()[..] else {
        return None;
    };
    let mut classes = Vec::new();
    for member in tag.r#type.split('|') {
        let member = member.strip_prefix('?').unwrap_or(member);
        let lowered = member.to_lowercase();
        if lowered == "null" {
            continue;
        }
        if !member.starts_with('\\') && DOC_KEYWORDS.contains(&lowered.as_str()) {
            return None;
        }
        classes.push(imports.resolve(member)?);
    }
    (!classes.is_empty() && only_called_on(function, name)).then_some(classes)
}

fn variable_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    match node {
        Node::ExprVariable(variable) => identifier_name(variable.name.as_ref()),
        _ => None,
    }
}

/// Whether the function names the variable, besides its parameter, only as the object of a method call or a property
/// fetch, so nothing writes it.
fn only_called_on(function: &Node<'_>, name: &str) -> bool {
    if has_hidden_access_in_scope(function) {
        return false;
    }
    let mut objects = std::collections::HashSet::new();
    let mut variables = Vec::new();
    inspect(function, &mut |node| {
        let object = match node {
            Node::ExprMethodCall(call) => call.var.as_ref(),
            Node::ExprNullsafeMethodCall(call) => call.var.as_ref(),
            Node::ExprPropertyFetch(fetch) => fetch.var.as_ref(),
            Node::ExprNullsafePropertyFetch(fetch) => fetch.var.as_ref(),
            Node::Parameter(param) => param.var.as_ref(),
            Node::ExprVariable(_) if variable_name(node) == Some(name) => {
                variables.push(node_id(node));
                None
            }
            _ => None,
        };
        if let Some(object) = object.filter(|object| variable_name(object) == Some(name)) {
            objects.insert(node_id(object));
        }
        true
    });
    variables.iter().all(|variable| objects.contains(variable))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::funccall::single_name_part;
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

    /// The `@param` classes of the object of each returned property fetch, `-` for none.
    fn doc_classes(source: &str) -> Vec<String> {
        with_root(
            &format!("<?php\nnamespace App;\nuse Other\\Lock;\n{source}"),
            |_, root| {
                let imports = crate::docclass::collect(root);
                let mut answers = Vec::new();
                walk(root, &mut |node, scope| {
                    if let Node::StmtReturn(statement) = node
                        && let Some(Node::ExprPropertyFetch(fetch)) = &statement.expr
                        && let Some(object) = &fetch.var
                    {
                        answers.push(
                            doc_param_classes(object, scope, &imports).map_or("-".to_string(), |names| names.join("|")),
                        );
                    }
                });
                answers
            },
        )
    }

    #[test]
    fn doc_param_classes_of_a_parameter() {
        let cases = [
            (
                "/** @param Lock $lock */ function run($lock) { return $lock->id; }",
                "Other\\Lock",
            ),
            (
                "/** @param \\DateTime|null $lock */ function run($lock) { return $lock->id; }",
                "DateTime",
            ),
            (
                "/** @param Item $lock */ function run($lock) { $lock->close(); return $lock->id; }",
                "App\\Item",
            ),
            (
                "/** @param Lock|string $lock */ function run($lock) { return $lock->id; }",
                "-",
            ),
            (
                "/** @param Lock[] $lock */ function run($lock) { return $lock->id; }",
                "-",
            ),
            (
                "/** @param Lock $lock */ function run(Lock $lock) { return $lock->id; }",
                "-",
            ),
            (
                "/** @param Lock $lock */ function run($lock = null) { return $lock->id; }",
                "-",
            ),
            (
                "/** @param Lock $lock */ function run($lock) { $lock = make(); return $lock->id; }",
                "-",
            ),
            (
                "/** @param Lock $lock */ function run($lock) { fill($lock); return $lock->id; }",
                "-",
            ),
            (
                "/** @param Lock $lock */ function run($lock) { extract([]); return $lock->id; }",
                "-",
            ),
            (
                "/** @param Lock $lock @phpstan-param Item $lock */ function run($lock) { return $lock->id; }",
                "-",
            ),
            ("function run($lock) { return $lock->id; }", "-"),
        ];
        for (source, expected) in cases {
            assert_eq!(doc_classes(source), [expected], "{source}");
        }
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
            (
                "class Foo { private static ?Bar $bar; function run() { return self::$bar; } }",
                "Bar",
            ),
            (
                "class Foo { protected static Bar $bar; } class Baz { function run() { return Foo::$bar; } }",
                "Bar",
            ),
            (
                "class Foo { protected Bar $bar; } class Baz extends Foo { function run() { return $this->bar; } }",
                "Bar",
            ),
            // a trait can only repeat the type of the parent
            (
                "trait Helper {} class Foo { protected Bar $bar; } class Baz extends Foo { use Helper; function run() { return $this->bar; } }",
                "Bar",
            ),
            (
                "class Foo { protected Bar $bar; } class Baz extends Foo { use Unknown; function run() { return $this->bar; } }",
                "Bar",
            ),
            (
                "trait Helper { protected Bar $bar; } class Baz { use Helper; function run() { return $this->bar; } }",
                "Bar",
            ),
            (
                "trait Helper { private Bar $bar; } class Foo { use Helper; } class Baz extends Foo { function run() { return $this->bar; } }",
                "-",
            ),
            // a subclass does not see it
            (
                "class Foo { private Bar $bar; } class Baz extends Foo { function run() { return $this->bar; } }",
                "-",
            ),
            (
                "class Foo { private static Bar $bar; } class Baz extends Foo { function run() { return Baz::$bar; } }",
                "-",
            ),
            ("class Foo { static function run() { return $this; } }", "Foo"),
            ("function run(?Foo $a, Foo $b) { return ($a ??= $b); }", "Foo"),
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
        assert!(is_anonymous_class(&names[0]), "{names:?}");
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
            ("RuntimeException", "Throwable", true),
            ("BackedEnum", "UnitEnum", true),
            ("ArrayIterator", "Traversable", true),
            ("Exception", "Error", false),
            ("Missing", "A", false),
        ];
        for (name, target, expected) in cases {
            let found = returned(source, |types, _, _| types.is_subtype(name, target));
            assert_eq!(found, [expected], "{name} {target}");
        }
    }

    /// Resolves the argument of every `check()` call in the source with f.
    fn check_arguments<R>(source: &str, f: impl Fn(&Types<'_>, &Node<'_>, &Scope<'_, '_>) -> R) -> Vec<R> {
        with_root(source, |_, root| {
            let types = Types::new(FileTypes::alone(root), None);
            let mut results = Vec::new();
            walk(root, &mut |node, scope| {
                let Node::ExprFunctionCall(call) = node else {
                    return;
                };
                if single_name_part(call.function.as_ref()).is_none_or(|part| text(part.value) != "check") {
                    return;
                }
                if let Some(Node::Argument(argument)) = call.args.iter().flatten().next()
                    && let Some(expr) = argument.expr.as_ref()
                {
                    results.push(f(&types, expr, scope));
                }
            });
            results
        })
    }

    fn checked(source: &str) -> Vec<Option<Vec<String>>> {
        check_arguments(source, |types, expr, scope| types.object_types(expr, scope))
    }

    fn checked_nullable(source: &str) -> Vec<Option<(String, bool)>> {
        check_arguments(source, |types, expr, scope| types.nullable_object_type(expr, scope))
    }

    fn some(name: &str) -> Option<Vec<String>> {
        Some(vec![name.to_string()])
    }

    #[test]
    fn resolves_this_self_parent_and_new() {
        let source = r#"<?php
namespace App;
class Base {}
class Foo extends Base {
    public function run() {
        check($this);
        check(new self());
        check(new static());
        check(new parent());
        check(new \DateTime());
        check(new Bar());
    }
}
interface Contract {
    public function run() { check($this); }
}
check($this);
"#;
        assert_eq!(
            checked(source),
            vec![
                some("App\\Foo"),
                some("App\\Foo"),
                some("App\\Foo"),
                some("App\\Base"),
                some("DateTime"),
                some("App\\Bar"),
                some("App\\Contract"),
                None
            ]
        );
    }

    #[test]
    fn resolves_typed_property_and_parameter() {
        let source = r#"<?php
use Some\Service;
class Foo {
    private ?Service $service;
    public function __construct(private Service|null $other) {}
    public function run(Service $param, &$ref, int $number, Service ...$many) {
        check($this->service);
        check($this->other);
        check($param);
        check($ref);
        check($number);
        check($many);
    }
}
"#;
        assert_eq!(
            checked(source),
            vec![
                some("Some\\Service"),
                some("Some\\Service"),
                some("Some\\Service"),
                None,
                None,
                None
            ]
        );
    }

    #[test]
    fn resolves_the_last_assignment() {
        let source = r#"<?php
function run(\Foo $param) {
    $one = new \Bar();
    check($one);
    $alias = $param;
    check($alias);
    $twice = new \Bar();
    $twice = new \Bar();
    check($twice);
    $incremented = new \Bar();
    $incremented++;
    check($incremented);
    $param = new \Bar();
    check($param);
}
function hidden() {
    $object = new \Bar();
    extract([]);
    check($object);
}
function imported() {
    $object = new \Bar();
    $closure = function () use (&$object) {};
    check($object);
}
"#;
        assert_eq!(
            checked(source),
            vec![some("Bar"), some("Foo"), some("Bar"), None, some("Bar"), None, None]
        );
    }

    #[test]
    fn top_level_variable_declined_when_globals_are_reachable() {
        assert_eq!(checked("<?php $a = new \\Foo(); check($a);"), vec![some("Foo")]);
        assert_eq!(
            checked("<?php $a = new \\Foo(); check($a); function f() { global $a; }"),
            vec![None]
        );
    }

    #[test]
    fn resolves_nullable_object_types() {
        let source = r#"<?php
class Foo {
    private ?\Bar $bar;
    public function make(): ?\Bar {}
    public function run(?\Bar $param, \Bar $defaulted = null) {
        check($this->bar);
        check($this->make());
        check($param);
        check($defaulted);
        $maybe = rand() ? new \Bar() : null;
        check($maybe);
        $later = null;
        $later = new \Bar();
        check($later);
        $mixed = rand() ? new \Bar() : new \Baz();
        check($mixed);
        $nothing = null;
        check($nothing);
        check(new \Bar());
    }
}
"#;
        let bar = |nullable| Some(("Bar".to_string(), nullable));
        assert_eq!(
            checked_nullable(source),
            vec![
                bar(true),
                bar(true),
                bar(true),
                bar(true),
                bar(true),
                bar(false),
                None,
                None,
                bar(false)
            ]
        );
    }

    #[test]
    fn checks_subtypes_through_file_and_builtins() {
        with_root(
            r#"<?php
namespace App;
interface Countable2 extends \Countable {}
trait Helper {}
class Base implements Countable2 {}
class Child extends Base { use Helper; }
"#,
            |_, root| {
                let types = Types::new(FileTypes::alone(root), None);
                assert!(types.is_subtype("App\\Child", "\\Countable"));
                assert!(types.is_subtype("App\\Child", "App\\Helper"));
                assert!(types.is_subtype("ReflectionMethod", "Stringable"));
                assert!(!types.is_subtype("App\\Other", "Countable"));
                let names = vec!["App\\Child".to_string(), "App\\Base".to_string()];
                assert!(types.all_subtypes(&names, "Countable"));
                assert!(!types.all_subtypes(&[], "Countable"));
            },
        );
    }

    /// The class each read of `$x` is narrowed to, in source order.
    fn narrowed_reads(source: &str) -> Vec<Option<String>> {
        with_root(source, |_, root| {
            let types = Types::new(FileTypes::alone(root), None);
            let mut reads = Vec::new();
            walk(root, &mut |node, scope| {
                if let Node::ExprVariable(variable) = node
                    && identifier_name(variable.name.as_ref()) == Some("$x")
                {
                    reads.push(types.object_types(node, scope).map(|classes| classes.join("|")));
                }
            });
            reads
        })
    }

    #[test]
    fn narrows_inside_an_instanceof_branch() {
        let source = r#"<?php
use App\ForeignKey;
function run($x, $other) {
    if ($x instanceof ForeignKey) {
        $x->setColumns(array_merge((array)$x->getReferencedColumns(), []));
    }
    if ($other && $x instanceof ForeignKey) {
        $x->run();
    } else {
        $x->run();
    }
    $x->run();
}
"#;
        let foreign_key = Some("App\\ForeignKey".to_string());
        assert_eq!(
            narrowed_reads(source),
            vec![
                None,
                None,
                foreign_key.clone(),
                foreign_key.clone(),
                None,
                foreign_key,
                None,
                None
            ]
        );
    }

    #[test]
    fn narrows_after_an_early_exit() {
        let source = r#"<?php
function run($x) {
    if (!$x instanceof \Foo) {
        throw new \Exception();
    }
    $x->run();
}
function other($x) {
    if (!($x instanceof \Foo)) {
        return;
    } else {
        $x->run();
    }
    $x->run();
}
"#;
        let foo = Some("Foo".to_string());
        assert_eq!(
            narrowed_reads(source),
            vec![None, None, foo.clone(), None, None, foo.clone(), foo]
        );
    }

    #[test]
    fn narrows_after_an_assertion() {
        let source = r#"<?php
class FooTest {
    public function testAssertInstanceOf() {
        $x = make();
        $this->assertInstanceOf(\Foo::class, $x);
        $this->assertSame('tag', $x->getName());
    }
    public function testStaticAssert() {
        $x = make();
        self::assertInstanceOf(\Foo::class, $x);
        $x->run();
    }
    public function testAssert() {
        $x = make();
        assert($x instanceof \Foo);
        $x->run();
    }
    public function testOtherObject() {
        $x = make();
        $other->assertInstanceOf(\Foo::class, $x);
        $x->run();
    }
}
"#;
        let foo = Some("Foo".to_string());
        assert_eq!(
            narrowed_reads(source),
            vec![
                None,
                None,
                foo.clone(),
                None,
                None,
                foo.clone(),
                None,
                None,
                foo,
                None,
                None,
                None
            ]
        );
    }

    #[test]
    fn narrows_up_to_the_first_possible_write() {
        let source = r#"<?php
function run($x, $other) {
    if ($x instanceof \Foo) {
        $x->run();
        $x = $other;
        $x->run();
    }
    if ($x instanceof \Foo) {
        preg_match('/a/', 'a', $x);
        $x->run();
    }
    if (!$x instanceof \Foo) {
        $x->run();
    }
    $x->run();
    if ($x instanceof \Foo) {
        $closure = function () use ($x) { return $x; };
        $arrow = fn($x) => $x;
    }
}
"#;
        let mut expected = vec![None; 16];
        // the first call, the variable as it is passed to preg_match(), and the one the closure imports
        for read in [2, 6, 13] {
            expected[read] = Some("Foo".to_string());
        }
        assert_eq!(narrowed_reads(source), expected);
    }

    #[test]
    fn knows_no_variable_of_a_function_calling_extract() {
        let source = r"<?php function run($x) { if ($x instanceof \Foo) { extract([]); $x->run(); } }";
        assert!(narrowed_reads(source).iter().all(Option::is_none));
    }

    #[test]
    fn leaves_a_variable_bound_by_reference() {
        let source = r#"<?php
function run($x) {
    $alias = &$x;
    if ($x instanceof \Foo) {
        $alias = 1;
        $x->run();
    }
}
"#;
        assert!(narrowed_reads(source).iter().all(Option::is_none));
    }
}
