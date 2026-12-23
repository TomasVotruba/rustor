//! Turns a `@var` tag in a method docblock, which has no effect there, into the
//! tag it was meant to be: a `@var` naming one of the method's parameters
//! becomes `@param`, and a nameless `@var` becomes `@return`. A `@var` naming
//! no parameter, or a conversion duplicating a tag already there, is left alone.

use std::collections::HashSet;

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk;

/// Rewrites the `@var` tags of each method docblock.
pub struct VarTagAboveMethodToParamReturn;

impl Rule for VarTagAboveMethodToParamReturn {
    fn name(&self) -> &'static str {
        "var-tag-above-method-to-param-return"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let Node::StmtClassMethod(method) = node else {
                return true;
            };
            // an attributed method keeps its docblock ahead of the attribute
            if method.attr_groups.as_ref().is_some_and(|groups| !groups.is_empty()) {
                return true;
            }
            let parameter_names = parameter_names(method.params.as_deref().unwrap_or_default());
            let Some(carrier) = docblock::method_leading_token_mut(method) else {
                return true;
            };
            let Some(free_floating) = carrier.free_floating else {
                return true;
            };
            let Some(doc_index) = docblock::comment_index(free_floating) else {
                return true;
            };
            if let Some(new_value) = convert_var_tags(text(free_floating[doc_index].value), &parameter_names) {
                docblock::update(context.arena, carrier, doc_index, &new_value);
                changed = true;
            }
            true
        });
        changed
    }
}

/// Rewrites each `@var` line of a method docblock to `@param` when it names
/// one of the parameters, or to `@return` when it names no variable; none when
/// nothing changed.
fn convert_var_tags(comment: &str, parameter_names: &HashSet<&str>) -> Option<String> {
    let mut lines: Vec<String> = comment.split('\n').map(str::to_string).collect();
    let parsed = docblock::parse(comment);
    let mut documented_names: HashSet<String> = parsed.params.into_iter().map(|param| param.name).collect();
    let mut has_return = parsed.return_tag.is_some();

    let mut changed = false;
    for line in &mut lines {
        let Some(tag_text) = var_tag_text(line) else {
            continue;
        };
        let fields: Vec<&str> = tag_text.split_whitespace().collect();
        let Some(first) = fields.first() else {
            continue;
        };
        let Some(name) = fields.iter().find(|field| field.starts_with('$')) else {
            if has_return {
                continue;
            }
            *line = replace_var_tag(line, "@return");
            has_return = true;
            changed = true;
            continue;
        };
        if first.starts_with('$') || !parameter_names.contains(name) || documented_names.contains(*name) {
            continue;
        }
        let name = name.to_string();
        *line = replace_var_tag(line, "@param");
        documented_names.insert(name);
        changed = true;
    }
    changed.then(|| lines.join("\n"))
}

/// The text after the `@var` tag of a docblock line opening one, without any
/// closing `*/` of a single-line docblock.
fn var_tag_text(line: &str) -> Option<&str> {
    let rest = line.trim_start_matches(is_space);
    let rest = rest
        .strip_prefix("/**")
        .or_else(|| rest.strip_prefix('*'))
        .unwrap_or(rest);
    let rest = rest.trim_start_matches(is_space).strip_prefix("@var")?;
    if !rest.starts_with(is_space) {
        return None;
    }
    let rest = rest.trim_end_matches(is_space);
    let rest = rest.strip_suffix("*/").unwrap_or(rest);
    Some(rest.trim_matches(is_space))
}

/// Whitespace as a regular expression's `\s` reads it.
fn is_space(character: char) -> bool {
    matches!(character, ' ' | '\t' | '\n' | '\r' | '\x0c')
}

/// The line with every `@var` tag word replaced.
fn replace_var_tag(line: &str, replacement: &str) -> String {
    let mut result = String::new();
    let mut rest = line;
    while let Some(position) = rest.find("@var") {
        let after = &rest[position + 4..];
        let at_boundary = !after
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
        result.push_str(&rest[..position]);
        result.push_str(if at_boundary { replacement } else { "@var" });
        rest = after;
    }
    result.push_str(rest);
    result
}

/// The method's parameter names, each including its leading `$`.
fn parameter_names<'a>(params: &[Node<'a>]) -> HashSet<&'a str> {
    params
        .iter()
        .filter_map(|param| match param {
            Node::Parameter(parameter) => match &parameter.var {
                Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&VarTagAboveMethodToParamReturn, source, expected);
    }

    #[test]
    fn turns_a_nameless_single_line_var_into_return() {
        check(
            "<?php\nclass Service\n{\n    /** @var ?Rate */\n    public function getRate()\n    {\n    }\n}",
            "<?php\nclass Service\n{\n    /** @return ?Rate */\n    public function getRate()\n    {\n    }\n}",
        );
    }

    #[test]
    fn turns_a_var_naming_a_parameter_into_param() {
        check(
            "<?php\nclass Service\n{\n    /**\n     * @var string $key\n     */\n    public function getPermission($key)\n    {\n    }\n}",
            "<?php\nclass Service\n{\n    /**\n     * @param string $key\n     */\n    public function getPermission($key)\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_union_type_and_a_native_return_type() {
        check(
            "<?php\nclass Service\n{\n    /**\n     * @var bool|null $flag\n     */\n    public function setFlag($flag): self\n    {\n    }\n}",
            "<?php\nclass Service\n{\n    /**\n     * @param bool|null $flag\n     */\n    public function setFlag($flag): self\n    {\n    }\n}",
        );
    }

    #[test]
    fn turns_every_var_naming_a_parameter_into_param() {
        check(
            "<?php\nclass Service\n{\n    /**\n     * @var float $sum\n     * @var Account $account\n     */\n    public function transfer(float $sum, Account $account)\n    {\n    }\n}",
            "<?php\nclass Service\n{\n    /**\n     * @param float $sum\n     * @param Account $account\n     */\n    public function transfer(float $sum, Account $account)\n    {\n    }\n}",
        );
    }

    #[test]
    fn leaves_a_var_naming_no_parameter_alone() {
        let source = "<?php\nclass Service\n{\n    /**\n     * @var string $stale\n     */\n    public function getPermission($key)\n    {\n    }\n}";
        check(source, source);
    }

    #[test]
    fn leaves_a_var_whose_parameter_already_has_a_param_tag_alone() {
        let source = "<?php\nclass Service\n{\n    /**\n     * @param string $key\n     * @var string $key\n     */\n    public function getPermission($key)\n    {\n    }\n}";
        check(source, source);
    }

    #[test]
    fn leaves_a_nameless_var_alone_when_a_return_tag_exists() {
        let source = "<?php\nclass Service\n{\n    /**\n     * @var Rate\n     * @return ?Rate\n     */\n    public function getRate()\n    {\n    }\n}";
        check(source, source);
    }

    #[test]
    fn turns_only_the_first_of_two_nameless_vars_into_return() {
        check(
            "<?php\nclass Service\n{\n    /**\n     * @var Rate\n     * @var Price\n     */\n    public function getRate()\n    {\n    }\n}",
            "<?php\nclass Service\n{\n    /**\n     * @return Rate\n     * @var Price\n     */\n    public function getRate()\n    {\n    }\n}",
        );
    }

    #[test]
    fn leaves_a_property_var_alone() {
        let source = "<?php\nclass Service\n{\n    /**\n     * @var Rate\n     */\n    private $rate;\n}";
        check(source, source);
    }

    #[test]
    fn leaves_an_inline_var_inside_the_method_body_alone() {
        let source = "<?php\nclass Service\n{\n    public function getRate()\n    {\n        /** @var Rate $rate */\n        $rate = $this->load();\n        return $rate;\n    }\n}";
        check(source, source);
    }
}
