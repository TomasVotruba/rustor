//! Narrows a declared class return type to the class every return
//! instantiates, on a method no subclass can override. Requires PHP 7.4+ for
//! return type covariance.
//!
//! An interface return type is a deliberate abstraction, so like Rector's
//! NarrowObjectReturnTypeRector only a class return type is narrowed. An
//! `@return` tag restating the declared type is narrowed along with it, one
//! already naming the created class is kept; any other tag leaves the method
//! alone.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClassMethod};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{self, method_leading_token, method_leading_token_mut};
use rustor_base::rule::internal::docclass::is_class_name;
use rustor_base::rule::internal::methodreturn::{add_type, file_registry};
use rustor_base::rule::internal::narrowreturn::methods_with_return_docblock;
use rustor_base::rule::internal::nodeutil::{has_return_docblock, text};
use rustor_base::rule::internal::nodewalk::inspect_mut;

/// Narrows class return types to the created class.
#[derive(Default)]
pub struct NarrowObjectReturnType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl NarrowObjectReturnType {
    pub fn new() -> Self {
        Self::default()
    }

    /// Sees interfaces declared in other scanned files, so a return type naming
    /// one is left alone.
    pub fn with_registry(php_version: Option<Version>, class_registry: Option<Arc<Registry>>) -> Self {
        NarrowObjectReturnType {
            php_version,
            class_registry,
        }
    }
}

/// The class to declare, with the rewritten docblock when its tag changes.
struct Narrowing {
    created: String,
    docblock: Option<(usize, String)>,
}

impl Rule for NarrowObjectReturnType {
    fn name(&self) -> &'static str {
        "narrow-object-return-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["new"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 4)))
        {
            return false;
        }

        let own_registry;
        let class_registry = match &self.class_registry {
            Some(class_registry) => class_registry.as_ref(),
            None => {
                own_registry = file_registry(root);
                &own_registry
            }
        };

        let mut narrowings: HashMap<usize, Narrowing> = HashMap::new();
        methods_with_return_docblock(root, &mut |node, method, returns| {
            if let Some(narrowing) = narrowing(method, returns, class_registry) {
                narrowings.insert(address(node), narrowing);
            }
        });
        if narrowings.is_empty() {
            return false;
        }

        inspect_mut(root, &mut |node| {
            let Some(narrowing) = narrowings.get(&address(node)) else {
                return true;
            };
            if let Node::StmtClassMethod(method) = node {
                if let Some((doc_index, comment)) = &narrowing.docblock
                    && let Some(carrier) = method_leading_token_mut(method)
                {
                    docblock::update(context.arena, carrier, *doc_index, comment);
                }
                add_type(context.arena, method, &format!("\\{}", narrowing.created));
            }
            true
        });
        true
    }
}

fn narrowing(
    method: &StmtClassMethod<'_>,
    returns: &[Option<&Node<'_>>],
    class_registry: &Registry,
) -> Option<Narrowing> {
    let return_type = method.return_type.as_ref()?;
    let declared = class_name(return_type)?;
    if is_interface(declared, class_registry) {
        return None;
    }

    let (mut created, mut written) = (String::new(), String::new());
    for expr in returns {
        let Some(Node::ExprNew(new_expr)) = expr else {
            return None;
        };
        let class = new_expr.class.as_ref()?;
        let resolved = class_name(class)?;
        if !created.is_empty() && !created.eq_ignore_ascii_case(resolved) {
            return None;
        }
        created = resolved.to_string();
        written = written_name(class);
    }

    if created.eq_ignore_ascii_case(declared) {
        return None;
    }
    let mut docblock = None;
    if has_return_docblock(method) {
        docblock = Some(narrow_return_tag(
            method,
            &written_name(return_type),
            declared,
            &created,
            &written,
        )?);
    }
    Some(Narrowing {
        created,
        docblock: docblock.flatten(),
    })
}

/// Reconciles a method's `@return` tag with the narrowed type: none when the
/// method may not be narrowed, else the rewritten docblock if the tag changes.
/// A tag already naming the created class stays; a tag restating the declared
/// type is rewritten to the created class. Any other tag - a generic, a union,
/// another class, an analyser-specific variant or a second return tag - may
/// say more than the native type.
fn narrow_return_tag(
    method: &StmtClassMethod<'_>,
    declared_written: &str,
    declared: &str,
    created: &str,
    written: &str,
) -> Option<Option<(usize, String)>> {
    let (doc_index, comment) = docblock::doc_comment(method_leading_token(method))?;

    let mut lines: Vec<String> = comment.split('\n').map(str::to_string).collect();
    let mut found = None;
    for (index, line) in lines.iter().enumerate() {
        let Some(tag) = docblock::parse_tag_line(line) else {
            continue;
        };
        if !tag.name.ends_with("return") {
            continue;
        }
        if tag.name != "@return" || found.is_some() {
            return None;
        }
        found = Some((index, tag));
    }
    let (tag_index, return_tag) = found?;
    if !is_class_name(&return_tag.r#type) {
        return None;
    }

    let tag_name = return_tag.r#type.strip_prefix('\\').unwrap_or(&return_tag.r#type);
    let trim = |name: &str| name.strip_prefix('\\').unwrap_or(name).to_string();
    if tag_name.eq_ignore_ascii_case(&trim(written)) || tag_name.eq_ignore_ascii_case(created) {
        return Some(None);
    }
    if tag_name.eq_ignore_ascii_case(&trim(declared_written)) || tag_name.eq_ignore_ascii_case(declared) {
        let line = &lines[tag_index];
        let tag_start = line.find("@return")?;
        let type_start = tag_start + line[tag_start..].find(&return_tag.r#type)?;
        let rewritten = format!(
            "{}\\{created}{}",
            &line[..type_start],
            &line[type_start + return_tag.r#type.len()..]
        );
        lines[tag_index] = rewritten;
        return Some(Some((doc_index, lines.join("\n"))));
    }
    None
}

/// The fully qualified name of a plain class name node. Special names (self,
/// static, parent), built-in types and anything that is not a written class
/// name give none.
fn class_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    if !matches!(
        node,
        Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)
    ) {
        return None;
    }
    if matches!(written_name(node).to_lowercase().as_str(), "self" | "static" | "parent") {
        return None;
    }
    let resolved = resolved_name(node)?;
    let resolved = resolved.strip_prefix('\\').unwrap_or(resolved);
    (!resolved.is_empty()).then_some(resolved)
}

/// A name node as written in the source, so the new return type resolves
/// through the same imports as the `new` expression.
fn written_name(node: &Node<'_>) -> String {
    let (parts, prefix) = match node {
        Node::Name(name) => (name.parts.as_deref(), ""),
        Node::NameFullyQualified(name) => (name.parts.as_deref(), "\\"),
        Node::NameRelative(name) => (name.parts.as_deref(), "namespace\\"),
        _ => (None, ""),
    };
    let values: Vec<&str> = parts
        .unwrap_or_default()
        .iter()
        .filter_map(|part| match part {
            Node::NamePart(part) => Some(text(part.value)),
            _ => None,
        })
        .collect();
    format!("{prefix}{}", values.join("\\"))
}

/// Whether a type names an interface: one declared in the scanned files, or
/// an unscanned one following the `*Interface` naming convention.
fn is_interface(type_name: &str, class_registry: &Registry) -> bool {
    if class_registry.is_interface(type_name) {
        return true;
    }
    let short_name = type_name.rsplit('\\').next().unwrap_or(type_name);
    short_name.ends_with("Interface")
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

#[cfg(test)]
mod tests {
    use super::NarrowObjectReturnType;
    use rustor_base::testing::assert_rule;

    fn method(class_declaration: &str, signature: &str, body: &str) -> String {
        format!(
            "<?php\nnamespace App;\n\nuse Security\\Passport;\nuse Security\\SelfValidatingPassport;\n\n{class_declaration} Authenticator\n{{\n    {signature}\n    {{\n        {body}\n    }}\n}}"
        )
    }

    fn check(source: &str, expected: &str) {
        assert_rule(&NarrowObjectReturnType::new(), source, expected);
    }

    #[test]
    fn narrows_a_final_class_method_to_the_created_class() {
        check(
            &method(
                "final class",
                "public function authenticate(): Passport",
                "return new SelfValidatingPassport(1);",
            ),
            &method(
                "final class",
                "public function authenticate(): \\Security\\SelfValidatingPassport",
                "return new SelfValidatingPassport(1);",
            ),
        );
    }

    #[test]
    fn narrows_a_private_method_with_several_returns_of_one_class() {
        let body = "if ($x) { return new SelfValidatingPassport(1); }\n        return new SelfValidatingPassport(2);";
        check(
            &method("class", "private function create($x): Passport", body),
            &method(
                "class",
                "private function create($x): \\Security\\SelfValidatingPassport",
                body,
            ),
        );
    }

    #[test]
    fn keeps_a_fully_qualified_created_name_as_written() {
        let body = "return new \\Security\\SelfValidatingPassport(1);";
        check(
            &method("final class", "public function create(): Passport", body),
            &method(
                "final class",
                "public function create(): \\Security\\SelfValidatingPassport",
                body,
            ),
        );
    }

    #[test]
    fn leaves_an_interface_return_type_by_naming_convention() {
        let source = method(
            "final class",
            "public function create(): PassportInterface",
            "return new SelfValidatingPassport(1);",
        );
        check(&source, &source);
    }

    #[test]
    fn leaves_an_interface_return_type_declared_in_the_file() {
        let source = "<?php\ninterface Contract {}\nfinal class Factory\n{\n    public function create(): Contract\n    {\n        return new Service();\n    }\n}";
        check(source, source);
    }

    #[test]
    fn leaves_a_method_of_a_class_that_can_be_extended() {
        let source = method(
            "class",
            "public function create(): Passport",
            "return new SelfValidatingPassport(1);",
        );
        check(&source, &source);
    }

    #[test]
    fn leaves_returns_of_different_classes() {
        let source = method(
            "final class",
            "public function create($x): Passport",
            "if ($x) { return new SelfValidatingPassport(1); }\n        return new OtherPassport(2);",
        );
        check(&source, &source);
    }

    #[test]
    fn leaves_a_return_that_is_not_a_new_expression() {
        let source = method(
            "final class",
            "public function create($x): Passport",
            "if ($x) { return new SelfValidatingPassport(1); }\n        return $this->passport;",
        );
        check(&source, &source);
    }

    #[test]
    fn leaves_a_type_that_already_names_the_created_class() {
        let source = method(
            "final class",
            "public function create(): Passport",
            "return new Passport(1);",
        );
        check(&source, &source);
    }

    #[test]
    fn leaves_new_static() {
        let source = method(
            "final class",
            "public function create(): Passport",
            "return new static(1);",
        );
        check(&source, &source);
    }

    #[test]
    fn leaves_a_nullable_type() {
        let source = method(
            "final class",
            "public function create(): ?Passport",
            "return new SelfValidatingPassport(1);",
        );
        check(&source, &source);
    }

    #[test]
    fn narrows_an_object_return_type() {
        check(
            &method(
                "final class",
                "protected function create(): object",
                "return new SelfValidatingPassport(1);",
            ),
            &method(
                "final class",
                "protected function create(): \\Security\\SelfValidatingPassport",
                "return new SelfValidatingPassport(1);",
            ),
        );
    }

    #[test]
    fn rewrites_a_return_tag_restating_the_declared_type() {
        check(
            &method(
                "final class",
                "/**\n     * @return object the passport\n     */\n    public function create(): object",
                "return new SelfValidatingPassport(1);",
            ),
            &method(
                "final class",
                "/**\n     * @return \\Security\\SelfValidatingPassport the passport\n     */\n    public function create(): \\Security\\SelfValidatingPassport",
                "return new SelfValidatingPassport(1);",
            ),
        );
    }

    #[test]
    fn rewrites_a_return_tag_restating_the_declared_class() {
        check(
            &method(
                "final class",
                "/** @return \\Security\\Passport */\n    public function create(): Passport",
                "return new SelfValidatingPassport(1);",
            ),
            &method(
                "final class",
                "/** @return \\Security\\SelfValidatingPassport */\n    public function create(): \\Security\\SelfValidatingPassport",
                "return new SelfValidatingPassport(1);",
            ),
        );
    }

    #[test]
    fn keeps_a_return_tag_already_naming_the_created_class() {
        check(
            &method(
                "final class",
                "/** @return SelfValidatingPassport */\n    public function create(): object",
                "return new SelfValidatingPassport(1);",
            ),
            &method(
                "final class",
                "/** @return SelfValidatingPassport */\n    public function create(): \\Security\\SelfValidatingPassport",
                "return new SelfValidatingPassport(1);",
            ),
        );
    }

    #[test]
    fn leaves_a_method_whose_return_tag_names_another_class() {
        let source = method(
            "final class",
            "/** @return OtherPassport */\n    public function create(): Passport",
            "return new SelfValidatingPassport(1);",
        );
        check(&source, &source);
    }

    #[test]
    fn leaves_a_method_with_a_generic_return_tag() {
        let source = method(
            "final class",
            "/** @return Passport<int> */\n    public function create(): Passport",
            "return new SelfValidatingPassport(1);",
        );
        check(&source, &source);
    }

    #[test]
    fn leaves_a_method_with_an_analyser_specific_return_tag() {
        let source = method(
            "final class",
            "/**\n     * @return Passport\n     * @phpstan-return Passport<int>\n     */\n    public function create(): Passport",
            "return new SelfValidatingPassport(1);",
        );
        check(&source, &source);
    }
}
