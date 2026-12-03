use php_parser::ast::{ExprArray, Node};

/// The items of an array literal without the empty one a trailing comma leaves.
pub fn array_items<'t, 'a>(array: &'t ExprArray<'a>) -> &'t [Node<'a>] {
    let items = array.items.as_deref().unwrap_or_default();
    match items.split_last() {
        Some((last, rest)) if is_empty_item(last) => rest,
        _ => items,
    }
}

/// Like [`array_items`], for items to change.
pub fn array_items_mut<'t, 'a>(array: &'t mut ExprArray<'a>) -> &'t mut [Node<'a>] {
    let items = array.items.as_deref_mut().unwrap_or_default();
    let count = match items.last() {
        Some(last) if is_empty_item(last) => items.len() - 1,
        _ => items.len(),
    };
    &mut items[..count]
}

fn is_empty_item(item: &Node<'_>) -> bool {
    matches!(item, Node::ExprArrayItem(item) if item.val.is_none() && item.key.is_none())
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Node;

    use super::array_items;
    use crate::testing::with_expression;

    #[test]
    fn drops_the_trailing_comma_item() {
        for (source, count) in [("[1, 2,]", 2), ("[1, 2]", 2), ("[]", 0)] {
            with_expression(source, |array| {
                let Node::ExprArray(array) = array else { panic!("array") };
                assert_eq!(array_items(array).len(), count, "{source}");
            });
        }
    }
}
