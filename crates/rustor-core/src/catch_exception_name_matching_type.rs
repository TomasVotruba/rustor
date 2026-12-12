//! Renames a catch variable after the type it catches - `catch (SomeException
//! $e)` becomes `catch (SomeException $someException)` - along with its reads
//! in the catch body and in the statements after the try, up to a plain
//! reassignment or a later catch of the same name. Only a try sitting straight
//! in a file, namespace, function, method or closure body is renamed.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Arena, Node, StmtCatch, StmtTry, Vec};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::tokens;

/// Renames catch variables to match their caught type.
#[derive(Default)]
pub struct CatchExceptionNameMatchingType;

impl CatchExceptionNameMatchingType {
    pub fn new() -> Self {
        CatchExceptionNameMatchingType
    }
}

impl Rule for CatchExceptionNameMatchingType {
    fn name(&self) -> &'static str {
        "catch-exception-name-matching-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let bound = match &*node {
                Node::Root(file) => Some(bound_names(&[], &[], slice(&file.stmts))),
                Node::StmtNamespace(namespace) => Some(bound_names(&[], &[], slice(&namespace.stmts))),
                Node::StmtFunction(function) => Some(bound_names(slice(&function.params), &[], slice(&function.stmts))),
                Node::StmtClassMethod(method) => match &method.stmt {
                    Some(Node::StmtStmtList(list)) => Some(bound_names(slice(&method.params), &[], slice(&list.stmts))),
                    _ => None,
                },
                Node::ExprClosure(closure) => Some(bound_names(
                    slice(&closure.params),
                    slice(&closure.uses),
                    slice(&closure.stmts),
                )),
                _ => None,
            };
            let Some(bound) = bound else {
                return true;
            };
            let body = match node {
                Node::Root(file) => file.stmts.as_mut(),
                Node::StmtNamespace(namespace) => namespace.stmts.as_mut(),
                Node::StmtFunction(function) => function.stmts.as_mut(),
                Node::StmtClassMethod(method) => match &mut method.stmt {
                    Some(Node::StmtStmtList(list)) => list.stmts.as_mut(),
                    _ => None,
                },
                Node::ExprClosure(closure) => closure.stmts.as_mut(),
                _ => None,
            };
            if let Some(body) = body {
                changed |= rename_in_body(context.arena, body, &bound);
            }
            true
        });
        changed
    }
}

fn slice<'t, 'a>(nodes: &'t Option<Vec<'a, Node<'a>>>) -> &'t [Node<'a>] {
    nodes.as_deref().unwrap_or_default()
}

fn rename_in_body<'a>(arena: &'a Arena, body: &mut Vec<'a, Node<'a>>, bound: &HashSet<String>) -> bool {
    let mut changed = false;
    // the variables renamed so far, keyed by the name they had
    let mut renamed_from: HashMap<String, HashSet<usize>> = HashMap::new();
    let empty = HashSet::new();

    for index in 0..body.len() {
        let Some((try_statement, catch, old_name)) = single_catch(&body[index]) else {
            continue;
        };
        if bound.contains(old_name) {
            continue;
        }
        let Some(new_name) = catch.types.as_deref().and_then(<[_]>::first).and_then(matching_name) else {
            continue;
        };
        if new_name == old_name {
            continue;
        }
        let besides = renamed_from.get(old_name).unwrap_or(&empty);
        // the new name is already defined before the try
        if mentions_besides(&body[..index], &new_name, besides) {
            return changed;
        }
        if mentions_besides(body, &new_name, besides) || bound.contains(&new_name) {
            continue;
        }
        // a value the old name held before the catch could flow past it
        if mentions_besides(&body[..index], old_name, &empty)
            || mentions_besides(slice(&try_statement.stmts), old_name, &empty)
            || try_statement
                .finally
                .as_ref()
                .is_some_and(|finally| mentions_besides(std::slice::from_ref(finally), old_name, &empty))
        {
            continue;
        }

        changed = true;
        let old_name = old_name.to_string();
        let renamed = renamed_from.entry(old_name.clone()).or_default();
        if let Node::StmtTry(try_statement) = &mut body[index]
            && let Some(Node::StmtCatch(catch)) = try_statement.catches.as_mut().and_then(|catches| catches.first_mut())
        {
            if let Some(variable) = &mut catch.var {
                rename(arena, variable, &old_name, &new_name, renamed);
            }
            for statement in catch.stmts.iter_mut().flatten() {
                if rename(arena, statement, &old_name, &new_name, renamed) {
                    break;
                }
            }
        }
        for following in body[index + 1..].iter_mut() {
            if is_reassignment(following, &old_name) || rename(arena, following, &old_name, &new_name, renamed) {
                break;
            }
        }
    }
    changed
}

/// A try with one catch of one type into a variable, and that variable's name.
fn single_catch<'t, 'a>(statement: &'t Node<'a>) -> Option<(&'t StmtTry<'a>, &'t StmtCatch<'a>, &'a str)> {
    let Node::StmtTry(try_statement) = statement else {
        return None;
    };
    let [Node::StmtCatch(catch)] = slice(&try_statement.catches) else {
        return None;
    };
    if slice(&catch.types).len() != 1 {
        return None;
    }
    let Some(Node::ExprVariable(variable)) = &catch.var else {
        return None;
    };
    let name = identifier_name(variable.name.as_ref())?;
    Some((try_statement, catch, name))
}

/// The parameters, closure uses, and global and static variables.
fn bound_names(params: &[Node<'_>], uses: &[Node<'_>], body: &[Node<'_>]) -> HashSet<String> {
    let mut bound = HashSet::new();
    let mut add_variable = |node: Option<&Node<'_>>| {
        if let Some(Node::ExprVariable(variable)) = node
            && let Some(name) = identifier_name(variable.name.as_ref())
        {
            bound.insert(name.to_string());
        }
    };
    for param in params {
        if let Node::Parameter(param) = param {
            add_variable(param.var.as_ref());
        }
    }
    for closure_use in uses {
        if let Node::ExprClosureUse(closure_use) = closure_use {
            add_variable(closure_use.var.as_ref());
        }
    }
    for statement in body {
        inspect(statement, &mut |node| {
            match node {
                Node::StmtGlobal(global) => global
                    .vars
                    .iter()
                    .flatten()
                    .for_each(|variable| add_variable(Some(variable))),
                Node::StmtStatic(statement) => {
                    for variable in statement.vars.iter().flatten() {
                        if let Node::StmtStaticVar(static_var) = variable {
                            add_variable(static_var.var.as_ref());
                        }
                    }
                }
                _ => {}
            }
            true
        });
    }
    bound
}

/// Whether the nodes name the variable anywhere but in the given variables.
fn mentions_besides(nodes: &[Node<'_>], name: &str, besides: &HashSet<usize>) -> bool {
    let mut found = false;
    for root in nodes {
        inspect(root, &mut |node| {
            if let Node::ExprVariable(variable) = node
                && !besides.contains(&node_id(node))
                && identifier_name(variable.name.as_ref()) == Some(name)
            {
                found = true;
            }
            !found
        });
        if found {
            return true;
        }
    }
    false
}

/// Whether a statement is `$name = <expr>;` whose value does not read the
/// variable, after which the variable holds a fresh value.
fn is_reassignment(statement: &Node<'_>, name: &str) -> bool {
    let Node::StmtExpression(expression) = statement else {
        return false;
    };
    let Some(Node::ExprAssign(assign)) = &expression.expr else {
        return false;
    };
    let Some(Node::ExprVariable(variable)) = &assign.var else {
        return false;
    };
    identifier_name(variable.name.as_ref()) == Some(name)
        && !assign
            .expr
            .as_ref()
            .is_some_and(|value| mentions_besides(std::slice::from_ref(value), name, &HashSet::new()))
}

/// Renames the variable, leaving out declarations with their own scope and
/// stopping at a catch that binds the old name anew; returns whether it stopped.
fn rename<'a>(
    arena: &'a Arena,
    root: &mut Node<'a>,
    old_name: &str,
    new_name: &str,
    renamed: &mut HashSet<usize>,
) -> bool {
    let mut stopped = false;
    inspect_mut(root, &mut |node| {
        if stopped
            || matches!(
                node,
                Node::StmtFunction(_)
                    | Node::StmtClass(_)
                    | Node::StmtInterface(_)
                    | Node::StmtTrait(_)
                    | Node::StmtEnum(_)
            )
        {
            return false;
        }
        if let Node::StmtCatch(catch) = node
            && let Some(Node::ExprVariable(variable)) = &catch.var
            && identifier_name(variable.name.as_ref()) == Some(old_name)
        {
            stopped = true;
            return false;
        }
        let id = node_id(node);
        if let Node::ExprVariable(variable) = node
            && let Some(Node::Identifier(identifier)) = &mut variable.name
            && text(identifier.value) == old_name
        {
            let value: &'a str = arena.alloc_str(new_name);
            identifier.value = Some(value.as_bytes());
            if let Some(token) = identifier.identifier_tkn {
                identifier.identifier_tkn = Some(tokens::with_value(arena, token, new_name));
            }
            renamed.insert(id);
        }
        true
    });
    stopped
}

/// The variable name, with its `$`, for a caught type as written, the way
/// Rector's PropertyNaming derives it.
fn matching_name(type_node: &Node<'_>) -> Option<String> {
    let written = written_name(type_node)?;
    let class_name = lower_abbreviation(&lower_first(&written));
    let mut short_name = match class_name.rfind('\\') {
        Some(separator) => &class_name[separator + 1..],
        None => &class_name[..],
    }
    .to_string();
    short_name = remove_affix(&short_name, "interface");
    short_name = remove_affix(&short_name, "abstract");
    short_name = short_name.replace('_', "");
    // Rector prolongs these with the namespace above
    if short_name == "Factory" || short_name == "Repository" {
        return None;
    }
    let variable_name = lower_first(&short_name);
    is_identifier(&variable_name).then(|| format!("${variable_name}"))
}

fn written_name(type_node: &Node<'_>) -> Option<String> {
    let parts = match type_node {
        Node::Name(name) => slice(&name.parts),
        Node::NameFullyQualified(name) => slice(&name.parts),
        Node::NameRelative(name) => slice(&name.parts),
        _ => return None,
    };
    let mut names = std::vec::Vec::new();
    for part in parts {
        let Node::NamePart(part) = part else {
            return None;
        };
        names.push(text(part.value));
    }
    (!names.is_empty()).then(|| names.join("\\"))
}

/// Lowercases a leading abbreviation such as `pDO` in `pDOException`: the
/// shortest run of letters followed by an uppercase and a lowercase letter.
fn lower_abbreviation(name: &str) -> String {
    let bytes = name.as_bytes();
    for end in 1..bytes.len() {
        if !bytes[end - 1].is_ascii_alphabetic() {
            break;
        }
        if bytes[end].is_ascii_uppercase() && bytes.get(end + 1).is_some_and(u8::is_ascii_lowercase) {
            return name[..end].to_ascii_lowercase() + &name[end..];
        }
    }
    name.to_string()
}

/// Drops a category word as a suffix or prefix, in any case, or else an `I`
/// prefix such as in `IFoo`.
fn remove_affix(name: &str, category: &str) -> String {
    let lowered = name.to_ascii_lowercase();
    if lowered.ends_with(category) {
        return name[..name.len() - category.len()].to_string();
    }
    if lowered.starts_with(category) {
        return name[category.len()..].to_string();
    }
    let bytes = name.as_bytes();
    if bytes.len() >= 2 && bytes[0] == b'I' && bytes[1].is_ascii_uppercase() {
        return name[1..].to_string();
    }
    name.to_string()
}

fn lower_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) if first.is_ascii() => first.to_ascii_lowercase().to_string() + chars.as_str(),
        _ => text.to_string(),
    }
}

/// Matches `^[a-zA-Z_\x80-\xff][a-zA-Z0-9_\x80-\xff]*$`.
fn is_identifier(name: &str) -> bool {
    let wide = |character: char| ('\u{80}'..='\u{ff}').contains(&character);
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_' || wide(first))
        && chars.all(|character| character.is_ascii_alphanumeric() || character == '_' || wide(character))
}

fn node_id(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn assert_default(source: &str, expected: &str) {
        assert_rule(&CatchExceptionNameMatchingType, source, expected);
    }

    #[test]
    fn renames_the_catch_variable_and_its_reads() {
        assert_default(
            "<?php\nfunction run() {\n    try {\n    } catch (SomeException $e) {\n        echo $e->getMessage();\n    }\n    report($e);\n}",
            "<?php\nfunction run() {\n    try {\n    } catch (SomeException $someException) {\n        echo $someException->getMessage();\n    }\n    report($someException);\n}",
        );
    }

    #[test]
    fn lowercases_a_leading_abbreviation() {
        assert_default(
            "<?php\nfunction run() {\n    try {\n    } catch (PDOException $e) {\n    }\n}",
            "<?php\nfunction run() {\n    try {\n    } catch (PDOException $pdoException) {\n    }\n}",
        );
    }

    #[test]
    fn drops_an_interface_suffix() {
        assert_default(
            "<?php\nfunction run() {\n    try {\n    } catch (\\Foo\\ExceptionInterface $e) {\n    }\n}",
            "<?php\nfunction run() {\n    try {\n    } catch (\\Foo\\ExceptionInterface $exception) {\n    }\n}",
        );
    }

    #[test]
    fn stops_at_a_reassignment() {
        assert_default(
            "<?php\nfunction run() {\n    try {\n    } catch (Throwable $e) {\n    }\n    $e = 1;\n    echo $e;\n}",
            "<?php\nfunction run() {\n    try {\n    } catch (Throwable $throwable) {\n    }\n    $e = 1;\n    echo $e;\n}",
        );
    }

    #[test]
    fn keeps_a_name_already_used() {
        let source = "<?php\nfunction run() {\n    $throwable = 1;\n    try {\n    } catch (Throwable $e) {\n    }\n}";
        assert_default(source, source);
    }

    #[test]
    fn keeps_a_variable_read_before_the_catch() {
        let source = "<?php\nfunction run() {\n    $e = null;\n    try {\n    } catch (Throwable $e) {\n    }\n    return $e;\n}";
        assert_default(source, source);
    }

    #[test]
    fn keeps_a_parameter() {
        let source = "<?php\nfunction run($e) {\n    try {\n    } catch (Throwable $e) {\n    }\n}";
        assert_default(source, source);
    }

    #[test]
    fn keeps_a_catch_of_several_types() {
        let source = "<?php\nfunction run() {\n    try {\n    } catch (A|B $e) {\n    }\n}";
        assert_default(source, source);
    }

    #[test]
    fn keeps_a_try_nested_in_a_block() {
        let source = "<?php\nfunction run() {\n    if (true) {\n        try {\n        } catch (Throwable $e) {\n        }\n    }\n}";
        assert_default(source, source);
    }

    #[test]
    fn renames_in_the_file_scope() {
        assert_default(
            "<?php\ntry {\n    $data = json_app_get($device);\n} catch (JsonAppException $e) {\n    Log::info($e->getMessage());\n    return;\n}\nfunction run($e) {\n    return $e;\n}",
            "<?php\ntry {\n    $data = json_app_get($device);\n} catch (JsonAppException $jsonAppException) {\n    Log::info($jsonAppException->getMessage());\n    return;\n}\nfunction run($e) {\n    return $e;\n}",
        );
    }

    #[test]
    fn renames_in_a_namespace() {
        assert_default(
            "<?php\nnamespace App {\n    try {\n    } catch (Throwable $e) {\n        echo $e;\n    }\n}",
            "<?php\nnamespace App {\n    try {\n    } catch (Throwable $throwable) {\n        echo $throwable;\n    }\n}",
        );
    }

    #[test]
    fn renames_beside_an_include() {
        assert_default(
            "<?php\nfunction run() {\n    @include 'config.php';\n    try {\n    } catch (FileWriteFailedException $exception) {\n        echo $exception->getMessage();\n    }\n}",
            "<?php\nfunction run() {\n    @include 'config.php';\n    try {\n    } catch (FileWriteFailedException $fileWriteFailedException) {\n        echo $fileWriteFailedException->getMessage();\n    }\n}",
        );
    }

    #[test]
    fn stops_at_a_later_catch_of_the_same_name() {
        assert_default(
            "<?php\nfunction run() {\n    try {\n    } catch (InvalidModuleException $e) {\n        return $e;\n    }\n    try {\n    } catch (RuntimeException $e) {\n        return $e;\n    }\n}",
            "<?php\nfunction run() {\n    try {\n    } catch (InvalidModuleException $invalidModuleException) {\n        return $invalidModuleException;\n    }\n    try {\n    } catch (RuntimeException $runtimeException) {\n        return $runtimeException;\n    }\n}",
        );
    }
}
