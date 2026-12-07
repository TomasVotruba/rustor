//! Reads and removes the interfaces of a class's own implements clause.

use php_parser::ast::{Arena, StmtClass};
use php_parser::visitor::nsresolver::resolved_name;

use crate::rule::internal::nodewalk::{leading_token, set_leading_trivia};

/// Whether the class lists the interface in its own implements clause.
pub fn implements_directly(class: &StmtClass<'_>, interface_name: &str) -> bool {
    implements_index(class, interface_name).is_some()
}

/// Drops the interface from the implements clause, dropping the `implements` keyword with the last one.
pub fn remove_implements<'a>(arena: &'a Arena, class: &mut StmtClass<'a>, interface_name: &str) -> bool {
    let Some(index) = implements_index(class, interface_name) else {
        return false;
    };
    let Some(implements) = class.implements.as_mut() else {
        return false;
    };
    if implements.len() == 1 {
        class.implements = None;
        class.implements_separator_tkns = None;
        class.implements_tkn = None;
        return true;
    }
    let mut separator_index = index;
    if index == implements.len() - 1 {
        separator_index = index - 1;
    } else if let Some(removed_leading) = leading_token(&implements[index])
        && leading_token(&implements[index + 1]).is_some()
    {
        set_leading_trivia(arena, &mut implements[index + 1], removed_leading.free_floating);
    }
    implements.remove(index);
    if let Some(separators) = class.implements_separator_tkns.as_mut()
        && separator_index < separators.len()
    {
        separators.remove(separator_index);
    }
    true
}

fn implements_index(class: &StmtClass<'_>, interface_name: &str) -> Option<usize> {
    class.implements.iter().flatten().position(|implemented| {
        let resolved = resolved_name(implemented).unwrap_or_default();
        resolved
            .strip_prefix('\\')
            .unwrap_or(resolved)
            .eq_ignore_ascii_case(interface_name)
    })
}
