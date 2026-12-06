//! Tells a Doctrine-mapped class or property, whose values Doctrine hydrates
//! through reflection rather than through the class's own code.

use php_parser::ast::{Node, StmtClass};

use super::nodeutil::{identifier_name, text};

const MAPPING_MARKERS: [&str; 3] = ["Entity", "MappedSuperclass", "Embeddable"];

/// Whether the class is mapped by an attribute, a docblock annotation or a
/// static `loadMetadata()` method.
pub fn is_mapped(class: &StmtClass<'_>) -> bool {
    has_attribute(class.attr_groups.as_deref(), &MAPPING_MARKERS)
        || class.class_tkn.is_some_and(|class_tkn| {
            class_tkn
                .free_floating
                .unwrap_or_default()
                .iter()
                .any(|token| has_annotation(text(token.value), &MAPPING_MARKERS))
        })
        || class.stmts.iter().flatten().any(|statement| {
            matches!(statement, Node::StmtClassMethod(method) if identifier_name(method.name.as_ref()) == Some("loadMetadata"))
        })
}

/// Whether an attribute of the groups is named, by its last name part, one of
/// the markers.
pub fn has_attribute(attr_groups: Option<&[Node<'_>]>, markers: &[&str]) -> bool {
    attr_groups.unwrap_or_default().iter().any(|group| {
        let Node::AttributeGroup(group) = group else {
            return false;
        };
        group.attrs.iter().flatten().any(
            |attribute| matches!(attribute, Node::Attribute(attribute) if markers.contains(&last_name_part(attribute.name.as_ref()))),
        )
    })
}

/// Whether the text holds `@(?:[A-Za-z_][A-Za-z0-9_]*\\)*(?:marker)\b` for one
/// of the markers: an annotation with or without a namespace prefix.
pub fn has_annotation(text: &str, markers: &[&str]) -> bool {
    let bytes = text.as_bytes();
    let is_word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    text.match_indices('@').any(|(at, _)| {
        let mut position = at + 1;
        loop {
            let rest = &text[position..];
            if markers.iter().any(|marker| {
                rest.starts_with(marker) && !bytes.get(position + marker.len()).is_some_and(|&next| is_word(next))
            }) {
                return true;
            }
            // consume a `Segment\` namespace prefix
            if !bytes
                .get(position)
                .is_some_and(|&first| first.is_ascii_alphabetic() || first == b'_')
            {
                return false;
            }
            let mut end = position + 1;
            while bytes.get(end).is_some_and(|&byte| is_word(byte)) {
                end += 1;
            }
            if bytes.get(end) != Some(&b'\\') {
                return false;
            }
            position = end + 1;
        }
    })
}

/// The final segment of a name node, or empty for anything else.
pub fn last_name_part<'a>(node: Option<&Node<'a>>) -> &'a str {
    let parts = match node {
        Some(Node::Name(name)) => name.parts.as_deref(),
        Some(Node::NameFullyQualified(name)) => name.parts.as_deref(),
        Some(Node::NameRelative(name)) => name.parts.as_deref(),
        _ => None,
    };
    match parts.unwrap_or_default().last() {
        Some(Node::NamePart(part)) => text(part.value),
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Node;

    use super::{has_annotation, is_mapped};
    use crate::testing::with_root;

    fn class_is_mapped(source: &str) -> bool {
        with_root(source, |_, root| {
            let Node::Root(file) = root else {
                panic!("root node");
            };
            match file.stmts.as_deref() {
                Some([Node::StmtClass(class)]) => is_mapped(class),
                _ => panic!("one class"),
            }
        })
    }

    #[test]
    fn detects_mapped_classes() {
        assert!(class_is_mapped("<?php\n#[ORM\\Entity]\nclass Product\n{\n}"));
        assert!(class_is_mapped("<?php\n#[Entity]\nclass Product\n{\n}"));
        assert!(class_is_mapped(
            "<?php\n/**\n * @ORM\\Entity\n */\nclass Customer\n{\n}"
        ));
        assert!(class_is_mapped(
            "<?php\n#[ORM\\MappedSuperclass]\nclass BaseEntity\n{\n}"
        ));
        assert!(class_is_mapped("<?php\n/** @Embeddable */\nclass Money\n{\n}"));
        assert!(class_is_mapped(
            "<?php\nclass Legacy\n{\n    public static function loadMetadata($metadata)\n    {\n    }\n}"
        ));
        assert!(!class_is_mapped(
            "<?php\nclass PlainService\n{\n    public function run()\n    {\n    }\n}"
        ));
        assert!(!class_is_mapped(
            "<?php\n#[Route(\"/home\")]\nclass HomeController\n{\n}"
        ));
    }

    #[test]
    fn matches_annotations() {
        let markers = ["Column", "Id"];
        assert!(has_annotation("/** @Column(type=\"string\") */", &markers));
        assert!(has_annotation("/** @ORM\\Column */", &markers));
        assert!(has_annotation("/** @Doctrine\\ORM\\Mapping\\Id */", &markers));
        assert!(has_annotation("/** @IdFoo\\Column */", &markers));
        assert!(!has_annotation("/** @Columns */", &markers));
        assert!(!has_annotation("/** @var int */", &markers));
    }
}
