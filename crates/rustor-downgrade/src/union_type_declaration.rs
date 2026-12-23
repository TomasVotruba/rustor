//! Downgrades union parameter and return types, which PHP 8.0 added: a union with null becomes a nullable type, any
//! other one moves into a `@param` or `@return` tag.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClassMethod};

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{
    FunctionLike, add_return_type_will_change, each_function_like, is_function_like, needs_return_type_will_change,
    node_id, nullable_of, remove_param_type, set_param_type, union_doc,
};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::scope::{self, Scope};

/// Replaces union types.
#[derive(Default)]
pub struct UnionTypeDeclaration {
    class_registry: Option<Arc<Registry>>,
    collector: Option<Arc<Collector>>,
}

impl UnionTypeDeclaration {
    /// Reads class hierarchies and the methods of ancestors declared in other files.
    pub fn with_collector(class_registry: Arc<Registry>, collector: Arc<Collector>) -> Self {
        UnionTypeDeclaration {
            class_registry: Some(class_registry),
            collector: Some(collector),
        }
    }
}

/// What a method dropping a union return type keeps or gains, read before any change.
#[derive(Default)]
struct MethodReturn {
    inherited: Option<String>,
    return_type_will_change: bool,
}

impl Rule for UnionTypeDeclaration {
    fn name(&self) -> &'static str {
        "downgrade-union-type-declaration"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["|"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut visited: HashMap<usize, MethodReturn> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = context.object_types(tree, self.class_registry.as_deref());
            scope::walk(tree, &mut |node, scope| {
                if !is_function_like(node) {
                    return;
                }
                let mut method_return = MethodReturn::default();
                if let Node::StmtClassMethod(method) = node {
                    method_return.inherited = self.inherited_class_return_type(method, scope);
                    method_return.return_type_will_change = needs_return_type_will_change(method, scope, &resolver);
                }
                visited.insert(node_id(node), method_return);
            });
        }
        let arena = context.arena;
        let mut changed = false;
        each_function_like(root, &mut |function| {
            let Some(method_return) = visited.get(&node_id(function.node)) else {
                return;
            };
            for index in 0..function.params().len() {
                let Some(Node::Parameter(param)) = function.params().get(index) else {
                    continue;
                };
                let Some(union @ Node::Union(_)) = &param.r#type else {
                    continue;
                };
                if let Some(nullable) = nullable_of(union) {
                    if let Some(param) = function.param_mut(index) {
                        changed |= set_param_type(arena, param, &nullable);
                    }
                    continue;
                }
                let Some(doc) = union_doc(union) else {
                    continue;
                };
                if let Some(param) = function.param_mut(index) {
                    remove_param_type(arena, param);
                    changed = true;
                }
                function.document_param(index, &doc);
            }
            if let Some(union @ Node::Union(_)) = function.return_type() {
                let nullable = nullable_of(union);
                let doc = union_doc(union);
                changed |= downgrade_return(arena, function, nullable, doc, method_return);
            }
            function.write_tags(arena);
        });
        changed
    }
}

/// Reports whether it changed the return type.
fn downgrade_return<'a>(
    arena: &'a php_parser::ast::Arena,
    function: &mut FunctionLike<'_, 'a>,
    nullable: Option<String>,
    doc: Option<String>,
    method_return: &MethodReturn,
) -> bool {
    if let Some(nullable) = nullable {
        return function.set_return_type(arena, &nullable);
    }
    let Some(doc) = doc else {
        return false;
    };
    function.document_return(&doc);
    function.remove_return_type();
    if function.method().is_none() {
        return true;
    }
    if let Some(inherited) = &method_return.inherited {
        function.set_return_type(arena, inherited);
    }
    if method_return.return_type_will_change
        && let Some(method) = function.method_mut()
    {
        add_return_type_will_change(arena, method);
    }
    true
}

impl UnionTypeDeclaration {
    /// The single class an ancestor declares the method to return, which the method may keep as its own return
    /// type.
    fn inherited_class_return_type(&self, method: &StmtClassMethod<'_>, scope: &Scope<'_, '_>) -> Option<String> {
        let collector = self.collector.as_ref()?;
        if scope.class_name.is_empty() {
            return None;
        }
        let method_name = identifier_name(method.name.as_ref())?;
        let ancestry = collector.ancestry(&scope.class_name)?;
        let mut found = String::new();
        for ancestor in &ancestry {
            if ancestor.eq_ignore_ascii_case(&scope.class_name) {
                continue;
            }
            let Some(declared) = collector.declared_method(ancestor, method_name) else {
                continue;
            };
            let source = &declared.return_type.source;
            if !source.starts_with('\\') || source.contains(['|', '&', '?', '(', ')']) {
                continue;
            }
            if !found.is_empty() && !found.eq_ignore_ascii_case(source) {
                return None;
            }
            found.clone_from(source);
        }
        (!found.is_empty()).then_some(found)
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::UnionTypeDeclaration;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&UnionTypeDeclaration::default(), Version::new(8, 0), source, expected);
    }

    #[test]
    fn moves_a_union_parameter_into_the_docblock() {
        check(
            "<?php\nfinal class ParamUnion\n{\n    public function run(int|string $value)\n    {\n    }\n}\n",
            "<?php\nfinal class ParamUnion\n{\n    /**\n     * @param int|string $value\n     */\n    public function run($value)\n    {\n    }\n}\n",
        );
    }

    #[test]
    fn turns_a_union_with_null_into_a_nullable_type() {
        check(
            "<?php\nfinal class ParamNullableUnion\n{\n    public function run(int|null $value): int|null\n    {\n    }\n}\n",
            "<?php\nfinal class ParamNullableUnion\n{\n    public function run(?int $value): ?int\n    {\n    }\n}\n",
        );
    }

    #[test]
    fn orders_the_documented_members_as_phpstan_does() {
        check(
            "<?php\nuse PhpParser\\Node\\Name;\nfunction some_helper(Name|array $item): int|null|string\n{\n}\n",
            "<?php\nuse PhpParser\\Node\\Name;\n/**\n * @param mixed[]|\\PhpParser\\Node\\Name $item\n * @return int|string|null\n */\nfunction some_helper($item)\n{\n}\n",
        );
    }

    #[test]
    fn keeps_an_existing_tag() {
        check(
            "<?php\nfinal class Keep\n{\n    /**\n     * @return \\stdClass[]|null\n     */\n    public function run($value): int|null|array\n    {\n    }\n}\n",
            "<?php\nfinal class Keep\n{\n    /**\n     * @return \\stdClass[]|null\n     */\n    public function run($value)\n    {\n    }\n}\n",
        );
    }

    #[test]
    fn resolves_a_class_of_a_nullable_union() {
        check(
            "<?php\nnamespace App;\n$fn = fn (stdClass|null $obj): stdClass|null => $obj;\n",
            "<?php\nnamespace App;\n$fn = fn (?\\App\\stdClass $obj): ?\\App\\stdClass => $obj;\n",
        );
    }

    #[test]
    fn drops_a_closure_union_without_a_docblock() {
        check(
            "<?php\n$ids = array_map(function (int | string $id) {}, $ids);\n",
            "<?php\n$ids = array_map(function ($id) {}, $ids);\n",
        );
    }
}
