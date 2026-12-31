use std::collections::HashSet;

use php_parser::ast::{Node, StmtClass, StmtClassMethod};
use php_parser::visitor::nsresolver::resolved_name;

use crate::rule::internal::classmember;
use crate::rule::internal::docblock::method_leading_token;
use crate::rule::internal::funccall::plain_string;
use crate::rule::internal::nodeutil::identifier_name;
use crate::rule::internal::nodewalk::token_comments;

const DATA_PROVIDER_ATTRIBUTES: [&str; 2] = [
    "phpunit\\framework\\attributes\\dataprovider",
    "codeception\\attribute\\dataprovider",
];

/// The lowercased names of the methods the class's `@dataProvider` tags and
/// `#[DataProvider]` attributes point at.
pub fn data_provider_names(class: &StmtClass<'_>) -> HashSet<String> {
    classmember::methods(class)
        .into_iter()
        .flat_map(method_data_provider_names)
        .collect()
}

/// Like [`data_provider_names`], of a single test method.
pub fn method_data_provider_names(method: &StmtClassMethod<'_>) -> HashSet<String> {
    let mut names = HashSet::new();
    for name in tagged_providers(&token_comments(method_leading_token(method))) {
        names.insert(name.to_lowercase());
    }
    for group in method.attr_groups.iter().flatten() {
        let Node::AttributeGroup(group) = group else {
            continue;
        };
        for attribute in group.attrs.iter().flatten() {
            let Node::Attribute(attribute) = attribute else {
                continue;
            };
            let resolved = attribute.name.as_ref().and_then(resolved_name).unwrap_or_default();
            let resolved = resolved.strip_prefix('\\').unwrap_or(resolved).to_lowercase();
            if !DATA_PROVIDER_ATTRIBUTES.contains(&resolved.as_str()) {
                continue;
            }
            if let Some(Node::Argument(argument)) = attribute.args.as_deref().unwrap_or_default().first()
                && let Some(name) = argument.expr.as_ref().and_then(plain_string)
            {
                names.insert(name.to_lowercase());
            }
        }
    }
    names
}

/// The methods of the class that [`data_provider_names`] names, in
/// declaration order.
pub fn data_provider_methods<'t, 'a>(class: &'t StmtClass<'a>) -> std::vec::Vec<&'t StmtClassMethod<'a>> {
    let names = data_provider_names(class);
    classmember::methods(class)
        .into_iter()
        .filter(|method| identifier_name(method.name.as_ref()).is_some_and(|name| names.contains(&name.to_lowercase())))
        .collect()
}

/// The methods `@dataProvider name`, `@dataProvider name()` tags in the
/// comments name, as `@dataProvider\s+(\w+)(?:\(\))?(?:\s|\*|$)` captures them.
fn tagged_providers(comments: &str) -> std::vec::Vec<&str> {
    const TAG: &str = "@dataProvider";
    let bytes = comments.as_bytes();
    let mut names = std::vec::Vec::new();
    let mut from = 0;
    while let Some(found) = comments[from..].find(TAG) {
        let start = from + found;
        from = start + 1;
        let mut position = start + TAG.len();
        let spaces = bytes[position..].iter().take_while(|byte| is_space(**byte)).count();
        if spaces == 0 {
            continue;
        }
        position += spaces;
        let name_start = position;
        if !bytes
            .get(position)
            .is_some_and(|byte| byte.is_ascii_alphabetic() || *byte == b'_')
        {
            continue;
        }
        position += bytes[position..]
            .iter()
            .take_while(|byte| byte.is_ascii_alphanumeric() || **byte == b'_')
            .count();
        let name_end = position;
        if bytes[position..].starts_with(b"()") {
            position += 2;
        }
        match bytes.get(position) {
            None => {}
            Some(byte) if is_space(*byte) || *byte == b'*' => position += 1,
            Some(_) => continue,
        }
        names.push(&comments[name_start..name_end]);
        from = position;
    }
    names
}

/// `\s` of Go's regexp.
fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\x0c' | b'\r')
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Node;

    use super::{data_provider_methods, tagged_providers};
    use crate::rule::internal::nodeutil::identifier_name;
    use crate::testing::with_root;

    #[test]
    fn finds_data_provider_methods() {
        let source = r"<?php
use PHPUnit\Framework\Attributes\DataProvider;
class FooTest extends TestCase {
    /**
     * @dataProvider provideTagged()
     * @dataProvider Other::provideExternal
     */
    public function test() {}
    #[DataProvider('provideAttributed')]
    public function testOther() {}
    public function provideTagged() {}
    public function provideAttributed() {}
    public function provideExternal() {}
    public function unrelated() {}
}";
        let names = with_root(source, |_, root| {
            let Node::Root(file) = root else { panic!("root") };
            let Some(Node::StmtClass(class)) = file.stmts.as_deref().unwrap_or_default().get(1) else {
                panic!("class");
            };
            data_provider_methods(class)
                .iter()
                .map(|method| identifier_name(method.name.as_ref()).unwrap_or_default().to_string())
                .collect::<Vec<_>>()
        });
        assert_eq!(names, ["provideTagged", "provideAttributed"]);
    }

    #[test]
    fn reads_tagged_providers() {
        assert_eq!(tagged_providers("/** @dataProvider first */"), ["first"]);
        assert_eq!(tagged_providers("@dataProvider a @dataProvider b()"), ["a", "b"]);
        assert!(tagged_providers("@dataProvider a-b @dataProviderx").is_empty());
    }
}
