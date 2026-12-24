//! Demotes promoted constructor parameters, which PHP 8.0 added, to properties assigned in the constructor.

use php_parser::ast::{Arena, Node, Parameter, StmtClassMethod, StmtStmtList, Vec};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::printer::{Printer, PrinterState};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::arraydoc::tag_type;
use rustor_base::rule::internal::classmember::parse_members;
use rustor_base::rule::internal::docblock::method_leading_token;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{indentation, inspect, inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::snippet::parse_statements;
use rustor_base::rule::internal::tokens::{self, Trivia};

/// Demotes promoted constructor parameters to properties.
#[derive(Default)]
pub struct DowngradePropertyPromotion;

impl Rule for DowngradePropertyPromotion {
    fn name(&self) -> &'static str {
        "downgrade-property-promotion"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["__construct"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let statements = match node {
                Node::StmtClass(typed) => &mut typed.stmts,
                Node::StmtTrait(typed) => &mut typed.stmts,
                _ => return true,
            };
            if let Some(statements) = statements.as_mut() {
                changed |= demote(arena, statements);
            }
            true
        });
        changed
    }
}

/// One promoted parameter, by index, with its name and the comments that move off it.
struct Promoted {
    index: usize,
    name: String,
    comments: std::vec::Vec<String>,
}

/// Moves promoted parameters to properties, returns whether it changed anything.
fn demote<'a>(arena: &'a Arena, statements: &mut Vec<'a, Node<'a>>) -> bool {
    let Some(constructor_index) = statements.iter().position(|statement| {
        matches!(statement, Node::StmtClassMethod(method)
            if identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("__construct")))
    }) else {
        return false;
    };
    let member_indent = indentation(&statements[constructor_index]);
    let Node::StmtClassMethod(constructor) = &mut statements[constructor_index] else {
        return false;
    };
    if !matches!(constructor.stmt, Some(Node::StmtStmtList(_))) {
        return false;
    }
    let mut promoted = std::vec::Vec::new();
    for (index, parameter) in constructor.params.iter().flatten().enumerate() {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        if parameter
            .modifiers
            .as_ref()
            .is_none_or(|modifiers| modifiers.is_empty())
        {
            continue;
        }
        let Some(name) = variable_name(parameter.var.as_ref()) else {
            return false;
        };
        if parameter.hooks.is_some() {
            return false;
        }
        promoted.push(Promoted {
            index,
            name: name.to_string(),
            comments: std::vec::Vec::new(),
        });
    }
    if promoted.is_empty() {
        return false;
    }

    let doc_carrier = method_leading_token(constructor);
    let mut properties = String::new();
    for current in &promoted {
        if let Some(Node::Parameter(parameter)) =
            constructor.params.as_ref().and_then(|params| params.get(current.index))
        {
            properties.push_str(&property_source(parameter, &current.name, &member_indent, doc_carrier));
        }
    }
    let Some(members) = parse_members(arena, &properties) else {
        return false;
    };
    if members.len() != promoted.len() {
        return false;
    }

    for current in &mut promoted {
        if let Some(parameter_node) = constructor
            .params
            .as_mut()
            .and_then(|params| params.get_mut(current.index))
        {
            current.comments = take_comments(arena, parameter_node);
            if let Node::Parameter(parameter) = parameter_node {
                remove_modifiers(arena, parameter);
            }
        }
    }
    if let Some(Node::StmtStmtList(body)) = constructor.stmt.as_mut() {
        add_assignments(arena, body, &promoted, &member_indent);
    }
    layout_signature(arena, constructor, &member_indent);

    let original = std::mem::replace(statements, members);
    statements.extend(original);
    true
}

fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = node else {
        return None;
    };
    identifier_name(variable.name.as_ref())
}

/// The property a promoted parameter declares, on its own line at the member indentation.
fn property_source(parameter: &Parameter<'_>, name: &str, indent: &str, doc_carrier: Option<&Token<'_>>) -> String {
    let mut source = format!("\n{indent}");
    if let Some(param_type) = tag_type(doc_carrier, "@param", name)
        && !param_type.is_empty()
    {
        source.push_str(&format!("/**\n{indent} * @var {param_type}\n{indent} */\n{indent}"));
    }
    for (index, modifier) in parameter.modifiers.iter().flatten().enumerate() {
        if index > 0 {
            source.push(' ');
        }
        if let Node::Identifier(identifier) = modifier {
            source.push_str(text(identifier.value));
        }
    }
    if let Some(type_node) = &parameter.r#type {
        source.push_str(&format!(" {}", print_node(type_node).trim()));
    }
    source.push_str(&format!(" {name}"));
    if let Some(default_value) = &parameter.default_value
        && !contains_new(default_value)
    {
        source.push_str(&format!(" = {}", print_node(default_value).trim()));
    }
    source.push(';');
    source
}

fn contains_new(node: &Node<'_>) -> bool {
    let mut found = false;
    inspect(node, &mut |child| {
        if matches!(child, Node::ExprNew(_)) {
            found = true;
        }
        !found
    });
    found
}

fn print_node(node: &Node<'_>) -> String {
    let mut printer = Printer::new(std::vec::Vec::new()).with_state(PrinterState::Php);
    if printer.print(node).is_err() {
        return String::new();
    }
    String::from_utf8_lossy(&printer.into_inner()).into_owned()
}

/// Strips the comments before a parameter, keeping the whitespace ahead of them, and returns their text.
fn take_comments<'a>(arena: &'a Arena, parameter: &mut Node<'a>) -> std::vec::Vec<String> {
    let Some(leading) = leading_token(parameter) else {
        return std::vec::Vec::new();
    };
    let mut comments = std::vec::Vec::new();
    let mut whitespace = None;
    for trivia in leading.free_floating.unwrap_or_default() {
        if trivia.id == TokenId::T_WHITESPACE {
            if whitespace.is_none() {
                whitespace = Some(*trivia);
            }
        } else {
            comments.push(text(trivia.value).trim_end_matches(['\r', '\n']).to_string());
        }
    }
    if comments.is_empty() {
        return comments;
    }
    let kept: Trivia<'a> = whitespace.map(|whitespace| &*arena.alloc_slice_copy(&[whitespace]));
    set_leading_trivia(arena, parameter, kept);
    comments
}

/// Drops the visibility and readonly keywords, handing their leading whitespace to the token that follows.
fn remove_modifiers<'a>(arena: &'a Arena, parameter: &mut Parameter<'a>) {
    let first = parameter
        .modifiers
        .as_deref()
        .and_then(<[Node<'_>]>::first)
        .and_then(leading_token)
        .map(|token| token.free_floating);
    parameter.modifiers = None;
    let Some(trivia) = first else {
        return;
    };
    if let Some(type_node) = parameter.r#type.as_mut() {
        if leading_token(type_node).is_some() {
            set_leading_trivia(arena, type_node, trivia);
        }
    } else if let Some(ampersand) = parameter.ampersand_tkn {
        parameter.ampersand_tkn = Some(tokens::with_trivia(arena, ampersand, trivia));
    } else if let Some(variadic) = parameter.variadic_tkn {
        parameter.variadic_tkn = Some(tokens::with_trivia(arena, variadic, trivia));
    } else if let Some(var) = parameter.var.as_mut()
        && leading_token(var).is_some()
    {
        set_leading_trivia(arena, var, trivia);
    }
}

/// Prepends `$this->name = $name;` for every promoted parameter to the constructor body.
fn add_assignments<'a>(arena: &'a Arena, body: &mut StmtStmtList<'a>, promoted: &[Promoted], member_indent: &str) {
    let mut body_indent = format!("{member_indent}{}", indent_unit(member_indent));
    if let Some(first) = body.stmts.as_deref().and_then(<[Node<'_>]>::first) {
        body_indent = indentation(first);
    }
    let mut source = String::new();
    for current in promoted {
        for comment in &current.comments {
            source.push_str(&format!("\n{body_indent}{comment}"));
        }
        let property = current.name.strip_prefix('$').unwrap_or(&current.name);
        source.push_str(&format!("\n{body_indent}$this->{property} = {};", current.name));
    }
    let Some(mut assignments) = parse_statements(arena, &source) else {
        return;
    };
    if let Some(close) = body.close_curly_bracket_tkn
        && !whitespace_text(Some(close)).contains('\n')
    {
        body.close_curly_bracket_tkn = Some(tokens::with_trivia(
            arena,
            close,
            tokens::whitespace(arena, &format!("\n{member_indent}")),
        ));
    }
    assignments.extend(body.stmts.take().into_iter().flatten());
    body.stmts = Some(assignments);
}

fn indent_unit(indent: &str) -> &'static str {
    if indent.starts_with('\t') { "\t" } else { "    " }
}

fn whitespace_text(carrier: Option<&Token<'_>>) -> String {
    carrier
        .and_then(|carrier| carrier.free_floating)
        .unwrap_or_default()
        .iter()
        .map(|trivia| text(trivia.value))
        .collect()
}

/// Lays the constructor's parameters out the way Rector prints the method it rebuilt: on one line, or one per
/// line when a parameter carries an attribute or a comment, with the opening brace on its own line.
pub(crate) fn layout_signature<'a>(arena: &'a Arena, constructor: &mut StmtClassMethod<'a>, indent: &str) {
    let parameter_indent = format!("{indent}{}", indent_unit(indent));
    let mut multiline = false;
    for parameter_node in constructor.params.iter().flatten() {
        let Node::Parameter(parameter) = parameter_node else {
            return;
        };
        if has_attributes(parameter) || !only_whitespace(leading_token(parameter_node)) {
            multiline = true;
        }
    }
    for (index, parameter_node) in constructor.params.iter_mut().flatten().enumerate() {
        let leading = leading_token(parameter_node);
        if multiline && only_whitespace(leading) {
            set_node_whitespace(arena, parameter_node, &format!("\n{parameter_indent}"));
        } else if !multiline && index == 0 {
            set_node_whitespace(arena, parameter_node, "");
        } else if !multiline {
            set_node_whitespace(arena, parameter_node, " ");
        }
        if let Node::Parameter(parameter) = parameter_node
            && multiline
            && has_attributes(parameter)
        {
            set_following_attributes(arena, parameter, &format!("\n{parameter_indent}"));
        }
    }
    let count = constructor.params.as_ref().map_or(0, |params| params.len());
    if let Some(separators) = constructor.separator_tkns.as_mut()
        && separators.len() >= count
        && count > 0
    {
        separators.truncate(count - 1);
    }
    let close_whitespace = if multiline {
        format!("\n{indent}")
    } else {
        String::new()
    };
    set_whitespace(arena, &mut constructor.close_parenthesis_tkn, &close_whitespace);
    if let Some(Node::StmtStmtList(body)) = constructor.stmt.as_mut()
        && only_whitespace(body.open_curly_bracket_tkn)
    {
        set_whitespace(arena, &mut body.open_curly_bracket_tkn, &format!("\n{indent}"));
    }
}

fn has_attributes(parameter: &Parameter<'_>) -> bool {
    parameter.attr_groups.as_ref().is_some_and(|groups| !groups.is_empty())
}

/// Sets the whitespace of the token after a parameter's attributes, when it holds only whitespace.
fn set_following_attributes<'a>(arena: &'a Arena, parameter: &mut Parameter<'a>, whitespace: &str) {
    if let Some(modifier) = parameter.modifiers.as_mut().and_then(|modifiers| modifiers.first_mut()) {
        if only_whitespace(leading_token(modifier)) {
            set_node_whitespace(arena, modifier, whitespace);
        }
    } else if let Some(type_node) = parameter.r#type.as_mut() {
        if only_whitespace(leading_token(type_node)) {
            set_node_whitespace(arena, type_node, whitespace);
        }
    } else if parameter.ampersand_tkn.is_some() {
        if only_whitespace(parameter.ampersand_tkn) {
            set_whitespace(arena, &mut parameter.ampersand_tkn, whitespace);
        }
    } else if parameter.variadic_tkn.is_some() {
        if only_whitespace(parameter.variadic_tkn) {
            set_whitespace(arena, &mut parameter.variadic_tkn, whitespace);
        }
    } else if let Some(var) = parameter.var.as_mut()
        && only_whitespace(leading_token(var))
    {
        set_node_whitespace(arena, var, whitespace);
    }
}

fn only_whitespace(carrier: Option<&Token<'_>>) -> bool {
    let Some(carrier) = carrier else {
        return false;
    };
    carrier
        .free_floating
        .unwrap_or_default()
        .iter()
        .all(|trivia| trivia.id == TokenId::T_WHITESPACE)
}

fn whitespace_trivia<'a>(arena: &'a Arena, whitespace: &str) -> Trivia<'a> {
    if whitespace.is_empty() {
        return None;
    }
    tokens::whitespace(arena, whitespace)
}

fn set_node_whitespace<'a>(arena: &'a Arena, node: &mut Node<'a>, whitespace: &str) {
    if leading_token(node).is_some() {
        set_leading_trivia(arena, node, whitespace_trivia(arena, whitespace));
    }
}

fn set_whitespace<'a>(arena: &'a Arena, slot: &mut Option<&'a Token<'a>>, whitespace: &str) {
    if let Some(token) = *slot {
        *slot = Some(tokens::with_trivia(arena, token, whitespace_trivia(arena, whitespace)));
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradePropertyPromotion;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradePropertyPromotion, Version::new(8, 0), source, expected);
    }

    #[test]
    fn demotes_a_promoted_parameter_with_a_default() {
        check(
            "<?php\nclass SomeClass\n{\n    public function __construct(public float $value = 0.0)\n    {\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public float $value = 0.0;\n    public function __construct(float $value = 0.0)\n    {\n        $this->value = $value;\n    }\n}",
        );
    }

    #[test]
    fn demotes_in_a_trait_and_keeps_the_existing_body_after_the_assignments() {
        check(
            "<?php\ntrait SomeTrait\n{\n    private $other;\n\n    public function __construct(private int $count, $other)\n    {\n        $this->other = $other;\n    }\n}",
            "<?php\ntrait SomeTrait\n{\n    private int $count;\n    private $other;\n\n    public function __construct(int $count, $other)\n    {\n        $this->count = $count;\n        $this->other = $other;\n    }\n}",
        );
    }

    #[test]
    fn copies_the_param_tag_type_to_the_property() {
        check(
            "<?php\nclass SomeClass\n{\n    /**\n     * @param array<string, int> $values\n     */\n    public function __construct(\n        private array $values\n    ) {\n    }\n}",
            "<?php\nclass SomeClass\n{\n    /**\n     * @var array<string, int>\n     */\n    private array $values;\n    /**\n     * @param array<string, int> $values\n     */\n    public function __construct(array $values)\n    {\n        $this->values = $values;\n    }\n}",
        );
    }

    #[test]
    fn moves_comments_to_the_assignment_and_keeps_attributes() {
        check(
            "<?php\nclass SomeClass\n{\n    public function __construct(\n        // a comment\n        #[\\Deprecated] private int $first = 0,\n        // kept\n        int $second = 1\n    ) {}\n}",
            "<?php\nclass SomeClass\n{\n    private int $first = 0;\n    public function __construct(\n        #[\\Deprecated]\n        int $first = 0,\n        // kept\n        int $second = 1\n    )\n    {\n        // a comment\n        $this->first = $first;\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_default_holding_new_off_the_property() {
        check(
            "<?php\nclass SomeClass\n{\n    public function __construct(private Foo $foo = new Foo())\n    {\n    }\n}",
            "<?php\nclass SomeClass\n{\n    private Foo $foo;\n    public function __construct(Foo $foo = new Foo())\n    {\n        $this->foo = $foo;\n    }\n}",
        );
    }

    #[test]
    fn lays_a_multi_line_list_without_attributes_out_on_one_line() {
        check(
            "<?php\nclass SomeClass\n{\n    public function __construct(\n        protected array $values = [],\n        int $count = 0,\n    ) {\n    }\n}",
            "<?php\nclass SomeClass\n{\n    protected array $values = [];\n    public function __construct(array $values = [], int $count = 0)\n    {\n        $this->values = $values;\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_constructor_without_promoted_parameters() {
        let source = "<?php\nclass SomeClass\n{\n    public function __construct(int $value)\n    {\n    }\n}";
        check(source, source);
    }
}
