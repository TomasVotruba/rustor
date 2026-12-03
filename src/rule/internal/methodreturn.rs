//! Return-statement analysis for the rules that add a return type to a method:
//! own returns, the always-returns guard, syntax-fixed expression types and
//! override safety.

use std::collections::HashSet;

use php_parser::ast::{Arena, ExprNew, Identifier, IntoNode, Node, StmtClassMethod, StmtReturn, StmtSwitch};
use php_parser::token::TokenId;
use php_parser::visitor::classresolver::Registry;
use php_parser::visitor::nsresolver::attributes_resolved_name;

use super::nodeutil::{has_modifier, identifier_name, is_boolean_constant, text};
use super::nodewalk::inspect;
use super::tokens;

/// The type an expression evaluates to whenever its syntax alone fixes it: a
/// literal, a cast, a comparison or boolean operator, a concatenation, or `new`
/// of a plainly named class.
pub fn expression_type<'a>(expr: &Node<'a>) -> Option<&'a str> {
    match expr {
        Node::ScalarString(_)
        | Node::ScalarEncapsed(_)
        | Node::ScalarHeredoc(_)
        | Node::ExprBinaryConcat(_)
        | Node::ExprCastString(_) => Some("string"),
        Node::ScalarLnumber(_) | Node::ExprCastInt(_) | Node::ExprBinarySpaceship(_) => Some("int"),
        Node::ScalarDnumber(_) | Node::ExprCastDouble(_) => Some("float"),
        Node::ExprArray(_) | Node::ExprCastArray(_) => Some("array"),
        Node::ExprCastObject(_) => Some("object"),
        Node::ExprConstFetch(node) => is_boolean_constant(node).then_some("bool"),
        Node::ExprCastBool(_)
        | Node::ExprBooleanNot(_)
        | Node::ExprInstanceOf(_)
        | Node::ExprIsset(_)
        | Node::ExprEmpty(_)
        | Node::ExprBinaryEqual(_)
        | Node::ExprBinaryNotEqual(_)
        | Node::ExprBinaryIdentical(_)
        | Node::ExprBinaryNotIdentical(_)
        | Node::ExprBinarySmaller(_)
        | Node::ExprBinarySmallerOrEqual(_)
        | Node::ExprBinaryGreater(_)
        | Node::ExprBinaryGreaterOrEqual(_)
        | Node::ExprBinaryBooleanAnd(_)
        | Node::ExprBinaryBooleanOr(_)
        | Node::ExprBinaryLogicalAnd(_)
        | Node::ExprBinaryLogicalOr(_)
        | Node::ExprBinaryLogicalXor(_) => Some("bool"),
        Node::ExprNew(node) => classify_new(node),
        _ => None,
    }
}

/// Resolves `new Foo()` to `Foo`; only a single-part name other than `self`,
/// `static` or `parent` resolves the same in the return type.
fn classify_new<'a>(node: &ExprNew<'a>) -> Option<&'a str> {
    let Some(Node::Name(name)) = &node.class else {
        return None;
    };
    let [Node::NamePart(part)] = name.parts.as_deref().unwrap_or_default() else {
        return None;
    };
    let class_name = text(part.value);
    if ["self", "static", "parent"]
        .iter()
        .any(|keyword| class_name.eq_ignore_ascii_case(keyword))
    {
        return None;
    }
    Some(class_name)
}

/// Declares `): <type_name>` on the method.
pub fn add_type<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>, type_name: &str) {
    method.return_type = Some(type_identifier(arena, type_name));
}

/// A return type identifier carrying its leading space, for any function-like
/// node.
pub fn type_identifier<'a>(arena: &'a Arena, type_name: &str) -> Node<'a> {
    let token = tokens::with_trivia(
        arena,
        tokens::token(arena, TokenId::T_STRING, type_name),
        tokens::whitespace(arena, " "),
    );
    Identifier {
        identifier_tkn: Some(token),
        value: token.value,
        ..Default::default()
    }
    .node(arena)
}

/// Whether a statement is guaranteed to return or throw on every path, so
/// control never falls through to an implicit `return null`. Loops may run
/// zero times, so they never count.
pub fn always_returns(stmt: &Node<'_>) -> bool {
    match stmt {
        Node::StmtReturn(node) => node.expr.is_some(),
        Node::StmtThrow(_) => true,
        Node::StmtStmtList(node) => last_always_returns(node.stmts.as_deref()),
        Node::StmtIf(node) => {
            let (Some(body), Some(otherwise)) = (&node.stmt, &node.r#else) else {
                return false;
            };
            always_returns(body) && always_returns(otherwise) && node.else_if.iter().flatten().all(always_returns)
        }
        Node::StmtElseIf(node) => node.stmt.as_ref().is_some_and(always_returns),
        Node::StmtElse(node) => node.stmt.as_ref().is_some_and(always_returns),
        Node::StmtTry(node) => {
            last_always_returns(node.stmts.as_deref()) && node.catches.iter().flatten().all(always_returns)
        }
        Node::StmtCatch(node) => last_always_returns(node.stmts.as_deref()),
        Node::StmtSwitch(node) => switch_always_returns(stmt, node),
        _ => false,
    }
}

/// A switch returns on every path when a default case catches every unmatched
/// value and, with no break, continue or goto, the last case decides.
fn switch_always_returns(stmt: &Node<'_>, node: &StmtSwitch<'_>) -> bool {
    let cases = node.cases.as_deref().unwrap_or_default();
    let Some(last_case) = cases.last() else {
        return false;
    };
    if !cases.iter().any(|case| matches!(case, Node::StmtDefault(_))) || contains_jump(stmt) {
        return false;
    }
    match last_case {
        Node::StmtCase(case) => last_always_returns(case.stmts.as_deref()),
        Node::StmtDefault(case) => last_always_returns(case.stmts.as_deref()),
        _ => false,
    }
}

/// Whether a break, continue or goto appears anywhere under the node, nested
/// loops included, to stay on the safe side.
fn contains_jump(node: &Node<'_>) -> bool {
    let mut found = false;
    inspect(node, &mut |node| {
        found |= matches!(node, Node::StmtBreak(_) | Node::StmtContinue(_) | Node::StmtGoto(_));
        !found
    });
    found
}

fn last_always_returns(statements: Option<&[Node<'_>]>) -> bool {
    statements.and_then(<[Node<'_>]>::last).is_some_and(always_returns)
}

/// The method's own return statements, walking only the statement tree so
/// returns of nested closures, functions or classes are never collected.
pub fn collect_returns<'t, 'a>(stmt: &'t Node<'a>) -> Vec<&'t StmtReturn<'a>> {
    let mut returns = Vec::new();
    walk_statements(Some(stmt), &mut returns);
    returns
}

fn walk_statements<'t, 'a>(stmt: Option<&'t Node<'a>>, returns: &mut Vec<&'t StmtReturn<'a>>) {
    let Some(stmt) = stmt else {
        return;
    };
    match stmt {
        Node::StmtReturn(node) => returns.push(node),
        Node::StmtStmtList(node) => walk_statement_list(node.stmts.as_deref(), returns),
        Node::StmtIf(node) => {
            walk_statements(node.stmt.as_ref(), returns);
            walk_statement_list(node.else_if.as_deref(), returns);
            walk_statements(node.r#else.as_ref(), returns);
        }
        Node::StmtElseIf(node) => walk_statements(node.stmt.as_ref(), returns),
        Node::StmtElse(node) => walk_statements(node.stmt.as_ref(), returns),
        Node::StmtFor(node) => walk_statements(node.stmt.as_ref(), returns),
        Node::StmtForeach(node) => walk_statements(node.stmt.as_ref(), returns),
        Node::StmtWhile(node) => walk_statements(node.stmt.as_ref(), returns),
        Node::StmtDo(node) => walk_statements(node.stmt.as_ref(), returns),
        Node::StmtSwitch(node) => walk_statement_list(node.cases.as_deref(), returns),
        Node::StmtCase(node) => walk_statement_list(node.stmts.as_deref(), returns),
        Node::StmtDefault(node) => walk_statement_list(node.stmts.as_deref(), returns),
        Node::StmtTry(node) => {
            walk_statement_list(node.stmts.as_deref(), returns);
            walk_statement_list(node.catches.as_deref(), returns);
            walk_statements(node.finally.as_ref(), returns);
        }
        Node::StmtCatch(node) => walk_statement_list(node.stmts.as_deref(), returns),
        Node::StmtFinally(node) => walk_statement_list(node.stmts.as_deref(), returns),
        _ => {}
    }
}

fn walk_statement_list<'t, 'a>(statements: Option<&'t [Node<'a>]>, returns: &mut Vec<&'t StmtReturn<'a>>) {
    for statement in statements.unwrap_or_default() {
        walk_statements(Some(statement), returns);
    }
}

/// Whether a `yield` or `yield from` appears anywhere in a method body, nested
/// closures included, which is safe.
pub fn contains_yield(method_body: &Node<'_>) -> bool {
    let mut found = false;
    inspect(method_body, &mut |node| {
        found |= matches!(node, Node::ExprYield(_) | Node::ExprYieldFrom(_));
        !found
    });
    found
}

/// Whether the variable, named with its `$`, may be rebound anywhere in the
/// body: any assignment, increment, destructuring, foreach or catch target,
/// reference binding, unset, global or static. Closures count too.
pub fn is_written(body: &Node<'_>, name: &str) -> bool {
    let mut count = 0;
    inspect(body, &mut |node| {
        let mut mark = |target: Option<&Node<'_>>| count += write_count(target, name);
        match node {
            Node::ExprAssign(node) => mark(node.var.as_ref()),
            Node::ExprAssignReference(node) => {
                mark(node.var.as_ref());
                mark(node.expr.as_ref());
            }
            Node::ExprArrayItem(node) if node.ampersand_tkn.is_some() => mark(node.val.as_ref()),
            Node::ExprClosureUse(node) if node.ampersand_tkn.is_some() => mark(node.var.as_ref()),
            Node::StmtForeach(node) => {
                mark(node.key.as_ref());
                mark(node.var.as_ref());
            }
            Node::StmtCatch(node) => mark(node.var.as_ref()),
            Node::StmtGlobal(node) => node.vars.iter().flatten().for_each(|variable| mark(Some(variable))),
            Node::StmtStaticVar(node) => mark(node.var.as_ref()),
            Node::StmtUnset(node) => node.vars.iter().flatten().for_each(|variable| mark(Some(variable))),
            Node::ExprPreInc(node) => mark(node.var.as_ref()),
            Node::ExprPreDec(node) => mark(node.var.as_ref()),
            Node::ExprPostInc(node) => mark(node.var.as_ref()),
            Node::ExprPostDec(node) => mark(node.var.as_ref()),
            Node::ExprAssignBitwiseAnd(node) => mark(node.var.as_ref()),
            Node::ExprAssignBitwiseOr(node) => mark(node.var.as_ref()),
            Node::ExprAssignBitwiseXor(node) => mark(node.var.as_ref()),
            Node::ExprAssignCoalesce(node) => mark(node.var.as_ref()),
            Node::ExprAssignConcat(node) => mark(node.var.as_ref()),
            Node::ExprAssignDiv(node) => mark(node.var.as_ref()),
            Node::ExprAssignMinus(node) => mark(node.var.as_ref()),
            Node::ExprAssignMod(node) => mark(node.var.as_ref()),
            Node::ExprAssignMul(node) => mark(node.var.as_ref()),
            Node::ExprAssignPlus(node) => mark(node.var.as_ref()),
            Node::ExprAssignPow(node) => mark(node.var.as_ref()),
            Node::ExprAssignShiftLeft(node) => mark(node.var.as_ref()),
            Node::ExprAssignShiftRight(node) => mark(node.var.as_ref()),
            _ => {}
        }
        true
    });
    count > 0
}

/// Writes of the named variable a write target holds; a variable-variable
/// (`$$name`) may write any variable.
fn write_count(target: Option<&Node<'_>>, name: &str) -> usize {
    let items = match target {
        Some(Node::ExprVariable(variable)) => {
            return match identifier_name(variable.name.as_ref()) {
                Some(own) if own != name => 0,
                _ => 1,
            };
        }
        Some(Node::ExprList(list)) => list.items.as_deref(),
        Some(Node::ExprArray(array)) => array.items.as_deref(),
        _ => return 0,
    };
    items
        .unwrap_or_default()
        .iter()
        .map(|item| match item {
            Node::ExprArrayItem(item) => write_count(item.val.as_ref(), name),
            _ => 0,
        })
        .sum()
}

/// Renders a declared type node back to source text: identifiers, class
/// names, nullable, union and intersection types.
pub fn type_text(type_node: &Node<'_>) -> Option<String> {
    match type_node {
        Node::Identifier(node) => Some(text(node.value).to_string()),
        Node::Name(node) => join_name_parts(node.parts.as_deref(), ""),
        Node::NameFullyQualified(node) => join_name_parts(node.parts.as_deref(), "\\"),
        Node::Nullable(node) => Some(format!("?{}", type_text(node.expr.as_ref()?)?)),
        Node::Union(node) => join_types(node.types.as_deref(), "|", "", ""),
        // a DNF member like `(A&B)|null` keeps its parentheses
        Node::Intersection(node) if node.open_parenthesis_tkn.is_some() => {
            join_types(node.types.as_deref(), "&", "(", ")")
        }
        Node::Intersection(node) => join_types(node.types.as_deref(), "&", "", ""),
        _ => None,
    }
}

fn join_types(types: Option<&[Node<'_>]>, separator: &str, prefix: &str, suffix: &str) -> Option<String> {
    let parts = types
        .unwrap_or_default()
        .iter()
        .map(type_text)
        .collect::<Option<Vec<_>>>()?;
    (!parts.is_empty()).then(|| format!("{prefix}{}{suffix}", parts.join(separator)))
}

fn join_name_parts(parts: Option<&[Node<'_>]>, prefix: &str) -> Option<String> {
    let segments = parts
        .unwrap_or_default()
        .iter()
        .map(|part| match part {
            Node::NamePart(part) => Some(text(part.value)),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    (!segments.is_empty()).then(|| format!("{prefix}{}", segments.join("\\")))
}

/// The public and protected methods that must keep no return type: any a
/// subclass overrides, any whose subclasses cannot be proven, and any a trait
/// declares. Without a registry one is built from root alone. Compare with
/// `std::ptr::from_ref(method)`.
pub fn overridden_methods<'a>(
    root: &Node<'a>,
    class_registry: Option<&Registry<'_, 'a>>,
) -> HashSet<*const StmtClassMethod<'a>> {
    let mut own_registry = Registry::new();
    let class_registry = match class_registry {
        Some(class_registry) => class_registry,
        None => {
            own_registry.collect_with_resolved_names(root);
            &own_registry
        }
    };

    let mut overridden = HashSet::new();
    inspect(root, &mut |node| {
        match node {
            // the classes composing a trait, and their subclasses, are not tracked
            Node::StmtTrait(node) => {
                for method in public_methods(node.stmts.as_deref()) {
                    overridden.insert(std::ptr::from_ref(method));
                }
            }
            // an anonymous class cannot be extended
            Node::StmtClass(node) if node.name.is_some() => {
                let class_fqn = attributes_resolved_name(&node.attributes);
                for method in public_methods(node.stmts.as_deref()) {
                    // an unscanned trait may declare the method abstract with its own return type
                    let resolvable = match (class_fqn, identifier_name(method.name.as_ref())) {
                        (Some(class_fqn), Some(method_name)) if !class_registry.uses_unresolved_trait(class_fqn) => {
                            class_registry
                                .descendant_overrides(class_fqn, method_name)
                                .is_some_and(|overrides| overrides.is_empty())
                        }
                        _ => false,
                    };
                    if !resolvable {
                        overridden.insert(std::ptr::from_ref(method));
                    }
                }
            }
            _ => {}
        }
        true
    });
    overridden
}

fn public_methods<'t, 'a>(statements: Option<&'t [Node<'a>]>) -> impl Iterator<Item = &'t StmtClassMethod<'a>> {
    statements
        .unwrap_or_default()
        .iter()
        .filter_map(|statement| match statement {
            Node::StmtClassMethod(method) if !has_modifier(method, "private") => Some(&**method),
            _ => None,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{print, with_expression, with_root};

    fn first_method<'t, 'a>(root: &'t Node<'a>) -> &'t StmtClassMethod<'a> {
        let mut found = None;
        inspect(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node {
                found.get_or_insert(&**method);
            }
            found.is_none()
        });
        found.expect("method")
    }

    fn method_body(source: &str, f: impl FnOnce(&Node<'_>)) {
        with_root(source, |_, root| f(first_method(root).stmt.as_ref().expect("body")));
    }

    #[test]
    fn expression_types() {
        for (expression, expected) in [
            ("'a'", Some("string")),
            ("$a . 'b'", Some("string")),
            ("1", Some("int")),
            ("$a <=> $b", Some("int")),
            ("1.5", Some("float")),
            ("[]", Some("array")),
            ("(object) []", Some("object")),
            ("TRUE", Some("bool")),
            ("null", None),
            ("$a === $b", Some("bool")),
            ("isset($a)", Some("bool")),
            ("new Foo()", Some("Foo")),
            ("new self()", None),
            ("new Foo\\Bar()", None),
            ("new \\Foo()", None),
            ("$a + 1", None),
        ] {
            let actual = with_expression(expression, |expr| expression_type(expr).map(str::to_string));
            assert_eq!(actual.as_deref(), expected, "{expression}");
        }
    }

    #[test]
    fn always_returns_cases() {
        for (body, expected) in [
            ("return 1;", true),
            ("return;", false),
            ("throw new E();", true),
            ("if ($a) { return 1; }", false),
            (
                "if ($a) { return 1; } elseif ($b) { return 2; } else { return 3; }",
                true,
            ),
            (
                "if ($a) { return 1; } elseif ($b) { $c = 1; } else { return 3; }",
                false,
            ),
            ("try { return 1; } catch (E $e) { return 2; }", true),
            ("try { return 1; } catch (E $e) { }", false),
            ("foreach ($a as $b) { return 1; }", false),
            ("switch ($a) { case 1: $b = 1; default: return 2; }", true),
            ("switch ($a) { case 1: return 1; }", false),
            ("switch ($a) { case 1: break; default: return 2; }", false),
            ("exit;", false),
        ] {
            let source = format!("<?php class A {{ function f() {{ {body} }} }}");
            method_body(&source, |stmt| assert_eq!(always_returns(stmt), expected, "{body}"));
        }
    }

    #[test]
    fn collects_own_returns_only() {
        let source = "<?php class A { function f() {
            if ($a) { return 1; }
            foreach ($b as $c) { try { return 2; } finally { return 3; } }
            $d = function () { return 4; };
            $e = fn () => 5;
            return 6;
        } }";
        method_body(source, |stmt| {
            let printed: Vec<String> = collect_returns(stmt)
                .into_iter()
                .map(|node| {
                    print(node.expr.as_ref().expect("expr"))
                        .trim_start_matches("<?php")
                        .trim()
                        .to_string()
                })
                .collect();
            assert_eq!(printed, ["1", "2", "3", "6"]);
        });
    }

    #[test]
    fn detects_yield() {
        method_body("<?php class A { function f() { yield 1; } }", |stmt| {
            assert!(contains_yield(stmt))
        });
        method_body("<?php class A { function f() { $a = yield from g(); } }", |stmt| {
            assert!(contains_yield(stmt))
        });
        method_body("<?php class A { function f() { return 1; } }", |stmt| {
            assert!(!contains_yield(stmt))
        });
    }

    #[test]
    fn written_variables() {
        for (body, expected) in [
            ("return $a;", false),
            ("$a = 1;", true),
            ("$b = 1;", false),
            ("$a .= 'x';", true),
            ("$a++;", true),
            ("[$b, [$a]] = $c;", true),
            ("list($b) = $c;", false),
            ("foreach ($c as $a) {}", true),
            ("foreach ($c as $a => $b) {}", true),
            ("try {} catch (E $a) {}", true),
            ("unset($a);", true),
            ("global $a;", true),
            ("static $a;", true),
            ("$b = &$a;", true),
            ("$b = [&$a];", true),
            ("$f = function () use (&$a) {};", true),
            ("$f = function () use ($a) {};", false),
            ("$$b = 1;", true),
        ] {
            let source = format!("<?php class A {{ function f($a) {{ {body} }} }}");
            method_body(&source, |stmt| assert_eq!(is_written(stmt, "$a"), expected, "{body}"));
        }
    }

    #[test]
    fn renders_type_text() {
        for (declared, expected) in [
            ("int", Some("int")),
            ("?Foo", Some("?Foo")),
            ("Foo\\Bar", Some("Foo\\Bar")),
            ("\\Foo\\Bar", Some("\\Foo\\Bar")),
            ("int|string|null", Some("int|string|null")),
            ("A&B", Some("A&B")),
            ("(A&B)|null", Some("(A&B)|null")),
            ("namespace\\Foo", None),
        ] {
            let source = format!("<?php function f({declared} $a) {{}}");
            with_root(&source, |_, root| {
                let mut found = None;
                inspect(root, &mut |node| {
                    if let Node::Parameter(parameter) = node {
                        found = parameter.r#type.as_ref().map(type_text);
                    }
                    true
                });
                assert_eq!(found.flatten().as_deref(), expected, "{declared}");
            });
        }
    }

    #[test]
    fn adds_return_type() {
        with_root("<?php class A { private function f() { return 1; } }", |arena, root| {
            inspect_method_mut(root, &mut |method| add_type(arena, method, "int"));
            assert_eq!(print(root), "<?php class A { private function f(): int { return 1; } }");
        });
    }

    fn inspect_method_mut<'a>(root: &mut Node<'a>, edit: &mut dyn FnMut(&mut StmtClassMethod<'a>)) {
        super::super::nodewalk::inspect_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node {
                edit(method);
            }
            true
        });
    }

    #[test]
    fn overridden_methods_cases() {
        let source = "<?php
            class Base { public function kept() {} public function overridden() {} private function own() {} }
            class Child extends Base { public function overridden() {} }
            class Unknown extends Missing { public function a() {} }
            trait T { public function fromTrait() {} private function own() {} }
            class UsesTrait { use Other; public function b() {} }
            $x = new class { public function anonymous() {} };";
        with_root(source, |_, root| {
            let overridden = overridden_methods(root, None);
            let mut names = Vec::new();
            inspect(root, &mut |node| {
                if let Node::StmtClassMethod(method) = node
                    && overridden.contains(&std::ptr::from_ref(&**method))
                {
                    names.push(identifier_name(method.name.as_ref()).unwrap_or_default());
                }
                true
            });
            assert_eq!(names, ["overridden", "fromTrait", "b"]);
        });
    }
}
