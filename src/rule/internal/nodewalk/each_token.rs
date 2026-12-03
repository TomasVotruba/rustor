//! Every token of a subtree in print order, generated from php_parser's
//! `visitor::leading`. Separator token lists are left out, as in Go's walk.

use php_parser::ast::Node;
use php_parser::token::Token;

/// Calls f for every token of the subtree, in print order.
pub fn for_each_token<'a>(node: &Node<'a>, f: &mut dyn FnMut(&'a Token<'a>)) {
    match node {
        Node::Root(n) => {
            for child in n.stmts.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.end_tkn {
                f(token);
            }
        }
        Node::Nullable(n) => {
            if let Some(token) = n.question_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::Union(n) => {
            for child in n.types.iter().flatten() {
                for_each_token(child, f);
            }
        }
        Node::Intersection(n) => {
            if let Some(token) = n.open_parenthesis_tkn {
                f(token);
            }
            for child in n.types.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn {
                f(token);
            }
        }
        Node::Parameter(n) => {
            for child in n.attr_groups.iter().flatten() {
                for_each_token(child, f);
            }
            for child in n.modifiers.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(child) = n.r#type.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.ampersand_tkn {
                f(token);
            }
            if let Some(token) = n.variadic_tkn {
                f(token);
            }
            if let Some(child) = n.var.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.equal_tkn {
                f(token);
            }
            if let Some(child) = n.default_value.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.open_curly_bracket_tkn {
                f(token);
            }
            for child in n.hooks.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn {
                f(token);
            }
        }
        Node::PropertyHook(n) => {
            for child in n.attr_groups.iter().flatten() {
                for_each_token(child, f);
            }
            for child in n.modifiers.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.ampersand_tkn {
                f(token);
            }
            if let Some(child) = n.name.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.open_parenthesis_tkn {
                f(token);
            }
            for child in n.params.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn {
                f(token);
            }
            if let Some(token) = n.double_arrow_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
            if let Some(child) = n.stmt.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.semi_colon_tkn {
                f(token);
            }
        }
        Node::Identifier(n) => {
            if let Some(token) = n.identifier_tkn {
                f(token);
            }
        }
        Node::Argument(n) => {
            if let Some(child) = n.name.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.colon_tkn {
                f(token);
            }
            if let Some(token) = n.variadic_tkn {
                f(token);
            }
            if let Some(token) = n.placeholder_tkn {
                f(token);
            }
            if let Some(token) = n.ampersand_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::Attribute(n) => {
            if let Some(child) = n.name.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.open_parenthesis_tkn {
                f(token);
            }
            for child in n.args.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn {
                f(token);
            }
        }
        Node::AttributeGroup(n) => {
            if let Some(token) = n.open_attribute_tkn {
                f(token);
            }
            for child in n.attrs.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_attribute_tkn {
                f(token);
            }
        }
        Node::StmtBreak(n) => {
            if let Some(token) = n.break_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.semi_colon_tkn {
                f(token);
            }
        }
        Node::StmtCase(n) => {
            if let Some(token) = n.case_tkn {
                f(token);
            }
            if let Some(child) = n.cond.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.case_separator_tkn {
                f(token);
            }
            for child in n.stmts.iter().flatten() {
                for_each_token(child, f);
            }
        }
        Node::StmtCatch(n) => {
            if let Some(token) = n.catch_tkn {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn {
                f(token);
            }
            for child in n.types.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(child) = n.var.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn {
                f(token);
            }
            if let Some(token) = n.open_curly_bracket_tkn {
                f(token);
            }
            for child in n.stmts.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn {
                f(token);
            }
        }
        Node::StmtClass(n) => {
            for child in n.attr_groups.iter().flatten() {
                for_each_token(child, f);
            }
            for child in n.modifiers.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.class_tkn {
                f(token);
            }
            if let Some(child) = n.name.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.open_parenthesis_tkn {
                f(token);
            }
            for child in n.args.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn {
                f(token);
            }
            if let Some(token) = n.extends_tkn {
                f(token);
            }
            if let Some(child) = n.extends.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.implements_tkn {
                f(token);
            }
            for child in n.implements.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.open_curly_bracket_tkn {
                f(token);
            }
            for child in n.stmts.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn {
                f(token);
            }
        }
        Node::StmtClassConstList(n) => {
            for child in n.attr_groups.iter().flatten() {
                for_each_token(child, f);
            }
            for child in n.modifiers.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.const_tkn {
                f(token);
            }
            if let Some(child) = n.r#type.as_ref() {
                for_each_token(child, f);
            }
            for child in n.consts.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.semi_colon_tkn {
                f(token);
            }
        }
        Node::StmtClassMethod(n) => {
            for child in n.attr_groups.iter().flatten() {
                for_each_token(child, f);
            }
            for child in n.modifiers.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.function_tkn {
                f(token);
            }
            if let Some(token) = n.ampersand_tkn {
                f(token);
            }
            if let Some(child) = n.name.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.open_parenthesis_tkn {
                f(token);
            }
            for child in n.params.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn {
                f(token);
            }
            if let Some(token) = n.colon_tkn {
                f(token);
            }
            if let Some(child) = n.return_type.as_ref() {
                for_each_token(child, f);
            }
            if let Some(child) = n.stmt.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::StmtConstList(n) => {
            if let Some(token) = n.const_tkn {
                f(token);
            }
            for child in n.consts.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.semi_colon_tkn {
                f(token);
            }
        }
        Node::StmtConstant(n) => {
            if let Some(child) = n.name.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.equal_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::StmtContinue(n) => {
            if let Some(token) = n.continue_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.semi_colon_tkn {
                f(token);
            }
        }
        Node::StmtDeclare(n) => {
            if let Some(token) = n.declare_tkn {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn {
                f(token);
            }
            for child in n.consts.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn {
                f(token);
            }
            if let Some(token) = n.colon_tkn {
                f(token);
            }
            if let Some(child) = n.stmt.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.end_declare_tkn {
                f(token);
            }
            if let Some(token) = n.semi_colon_tkn {
                f(token);
            }
        }
        Node::StmtDefault(n) => {
            if let Some(token) = n.default_tkn {
                f(token);
            }
            if let Some(token) = n.case_separator_tkn {
                f(token);
            }
            for child in n.stmts.iter().flatten() {
                for_each_token(child, f);
            }
        }
        Node::StmtDo(n) => {
            if let Some(token) = n.do_tkn {
                f(token);
            }
            if let Some(child) = n.stmt.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.while_tkn {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn {
                f(token);
            }
            if let Some(child) = n.cond.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn {
                f(token);
            }
            if let Some(token) = n.semi_colon_tkn {
                f(token);
            }
        }
        Node::StmtEcho(n) => {
            if let Some(token) = n.echo_tkn {
                f(token);
            }
            for child in n.exprs.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.semi_colon_tkn {
                f(token);
            }
        }
        Node::StmtElse(n) => {
            if let Some(token) = n.else_tkn {
                f(token);
            }
            if let Some(token) = n.colon_tkn {
                f(token);
            }
            if let Some(child) = n.stmt.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::StmtElseIf(n) => {
            if let Some(token) = n.else_if_tkn {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn {
                f(token);
            }
            if let Some(child) = n.cond.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn {
                f(token);
            }
            if let Some(token) = n.colon_tkn {
                f(token);
            }
            if let Some(child) = n.stmt.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::StmtExpression(n) => {
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.semi_colon_tkn {
                f(token);
            }
        }
        Node::StmtFinally(n) => {
            if let Some(token) = n.finally_tkn {
                f(token);
            }
            if let Some(token) = n.open_curly_bracket_tkn {
                f(token);
            }
            for child in n.stmts.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn {
                f(token);
            }
        }
        Node::StmtFor(n) => {
            if let Some(token) = n.for_tkn {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn {
                f(token);
            }
            for child in n.init.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.init_semi_colon_tkn {
                f(token);
            }
            for child in n.cond.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.cond_semi_colon_tkn {
                f(token);
            }
            for child in n.r#loop.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn {
                f(token);
            }
            if let Some(token) = n.colon_tkn {
                f(token);
            }
            if let Some(child) = n.stmt.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.end_for_tkn {
                f(token);
            }
            if let Some(token) = n.semi_colon_tkn {
                f(token);
            }
        }
        Node::StmtForeach(n) => {
            if let Some(token) = n.foreach_tkn {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.as_tkn {
                f(token);
            }
            if let Some(child) = n.key.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.double_arrow_tkn {
                f(token);
            }
            if let Some(token) = n.ampersand_tkn {
                f(token);
            }
            if let Some(child) = n.var.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn {
                f(token);
            }
            if let Some(token) = n.colon_tkn {
                f(token);
            }
            if let Some(child) = n.stmt.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.end_foreach_tkn {
                f(token);
            }
            if let Some(token) = n.semi_colon_tkn {
                f(token);
            }
        }
        Node::StmtFunction(n) => {
            for child in n.attr_groups.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.function_tkn {
                f(token);
            }
            if let Some(token) = n.ampersand_tkn {
                f(token);
            }
            if let Some(child) = n.name.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.open_parenthesis_tkn {
                f(token);
            }
            for child in n.params.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn {
                f(token);
            }
            if let Some(token) = n.colon_tkn {
                f(token);
            }
            if let Some(child) = n.return_type.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.open_curly_bracket_tkn {
                f(token);
            }
            for child in n.stmts.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn {
                f(token);
            }
        }
        Node::StmtGlobal(n) => {
            if let Some(token) = n.global_tkn {
                f(token);
            }
            for child in n.vars.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.semi_colon_tkn {
                f(token);
            }
        }
        Node::StmtGoto(n) => {
            if let Some(token) = n.goto_tkn {
                f(token);
            }
            if let Some(child) = n.label.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.semi_colon_tkn {
                f(token);
            }
        }
        Node::StmtHaltCompiler(n) => {
            if let Some(token) = n.halt_compiler_tkn {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn {
                f(token);
            }
            if let Some(token) = n.close_parenthesis_tkn {
                f(token);
            }
            if let Some(token) = n.semi_colon_tkn {
                f(token);
            }
        }
        Node::StmtIf(n) => {
            if let Some(token) = n.if_tkn {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn {
                f(token);
            }
            if let Some(child) = n.cond.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn {
                f(token);
            }
            if let Some(token) = n.colon_tkn {
                f(token);
            }
            if let Some(child) = n.stmt.as_ref() {
                for_each_token(child, f);
            }
            for child in n.else_if.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(child) = n.r#else.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.end_if_tkn {
                f(token);
            }
            if let Some(token) = n.semi_colon_tkn {
                f(token);
            }
        }
        Node::StmtInlineHtml(n) => {
            if let Some(token) = n.inline_html_tkn {
                f(token);
            }
        }
        Node::StmtEnum(n) => {
            for child in n.attr_groups.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.enum_tkn {
                f(token);
            }
            if let Some(child) = n.name.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.colon_tkn {
                f(token);
            }
            if let Some(child) = n.r#type.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.implements_tkn {
                f(token);
            }
            for child in n.implements.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.open_curly_bracket_tkn {
                f(token);
            }
            for child in n.stmts.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn {
                f(token);
            }
        }
        Node::StmtEnumCase(n) => {
            for child in n.attr_groups.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.case_tkn {
                f(token);
            }
            if let Some(child) = n.name.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.equal_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.semi_colon_tkn {
                f(token);
            }
        }
        Node::StmtInterface(n) => {
            for child in n.attr_groups.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.interface_tkn {
                f(token);
            }
            if let Some(child) = n.name.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.extends_tkn {
                f(token);
            }
            for child in n.extends.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.open_curly_bracket_tkn {
                f(token);
            }
            for child in n.stmts.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn {
                f(token);
            }
        }
        Node::StmtLabel(n) => {
            if let Some(child) = n.name.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.colon_tkn {
                f(token);
            }
        }
        Node::StmtNamespace(n) => {
            if let Some(token) = n.ns_tkn {
                f(token);
            }
            if let Some(child) = n.name.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.open_curly_bracket_tkn {
                f(token);
            }
            for child in n.stmts.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn {
                f(token);
            }
            if let Some(token) = n.semi_colon_tkn {
                f(token);
            }
        }
        Node::StmtNop(n) => {
            if let Some(token) = n.semi_colon_tkn {
                f(token);
            }
        }
        Node::StmtProperty(n) => {
            if let Some(child) = n.var.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.equal_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::StmtPropertyList(n) => {
            for child in n.attr_groups.iter().flatten() {
                for_each_token(child, f);
            }
            for child in n.modifiers.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(child) = n.r#type.as_ref() {
                for_each_token(child, f);
            }
            for child in n.props.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.semi_colon_tkn {
                f(token);
            }
            if let Some(token) = n.open_curly_bracket_tkn {
                f(token);
            }
            for child in n.hooks.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn {
                f(token);
            }
        }
        Node::StmtReturn(n) => {
            if let Some(token) = n.return_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.semi_colon_tkn {
                f(token);
            }
        }
        Node::StmtStatic(n) => {
            if let Some(token) = n.static_tkn {
                f(token);
            }
            for child in n.vars.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.semi_colon_tkn {
                f(token);
            }
        }
        Node::StmtStaticVar(n) => {
            if let Some(child) = n.var.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.equal_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::StmtStmtList(n) => {
            if let Some(token) = n.open_curly_bracket_tkn {
                f(token);
            }
            for child in n.stmts.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn {
                f(token);
            }
        }
        Node::StmtSwitch(n) => {
            if let Some(token) = n.switch_tkn {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn {
                f(token);
            }
            if let Some(child) = n.cond.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn {
                f(token);
            }
            if let Some(token) = n.colon_tkn {
                f(token);
            }
            if let Some(token) = n.open_curly_bracket_tkn {
                f(token);
            }
            if let Some(token) = n.case_separator_tkn {
                f(token);
            }
            for child in n.cases.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn {
                f(token);
            }
            if let Some(token) = n.end_switch_tkn {
                f(token);
            }
            if let Some(token) = n.semi_colon_tkn {
                f(token);
            }
        }
        Node::StmtThrow(n) => {
            if let Some(token) = n.throw_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.semi_colon_tkn {
                f(token);
            }
        }
        Node::StmtTrait(n) => {
            for child in n.attr_groups.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.trait_tkn {
                f(token);
            }
            if let Some(child) = n.name.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.open_curly_bracket_tkn {
                f(token);
            }
            for child in n.stmts.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn {
                f(token);
            }
        }
        Node::StmtTraitUse(n) => {
            if let Some(token) = n.use_tkn {
                f(token);
            }
            for child in n.traits.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.open_curly_bracket_tkn {
                f(token);
            }
            for child in n.adaptations.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn {
                f(token);
            }
            if let Some(token) = n.semi_colon_tkn {
                f(token);
            }
        }
        Node::StmtTraitUseAlias(n) => {
            if let Some(child) = n.r#trait.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.double_colon_tkn {
                f(token);
            }
            if let Some(child) = n.method.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.as_tkn {
                f(token);
            }
            if let Some(child) = n.modifier.as_ref() {
                for_each_token(child, f);
            }
            if let Some(child) = n.alias.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.semi_colon_tkn {
                f(token);
            }
        }
        Node::StmtTraitUsePrecedence(n) => {
            if let Some(child) = n.r#trait.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.double_colon_tkn {
                f(token);
            }
            if let Some(child) = n.method.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.insteadof_tkn {
                f(token);
            }
            for child in n.insteadof.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.semi_colon_tkn {
                f(token);
            }
        }
        Node::StmtTry(n) => {
            if let Some(token) = n.try_tkn {
                f(token);
            }
            if let Some(token) = n.open_curly_bracket_tkn {
                f(token);
            }
            for child in n.stmts.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn {
                f(token);
            }
            for child in n.catches.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(child) = n.finally.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::StmtUnset(n) => {
            if let Some(token) = n.unset_tkn {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn {
                f(token);
            }
            for child in n.vars.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn {
                f(token);
            }
            if let Some(token) = n.semi_colon_tkn {
                f(token);
            }
        }
        Node::StmtUseList(n) => {
            if let Some(token) = n.use_tkn {
                f(token);
            }
            if let Some(child) = n.r#type.as_ref() {
                for_each_token(child, f);
            }
            for child in n.uses.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.semi_colon_tkn {
                f(token);
            }
        }
        Node::StmtGroupUseList(n) => {
            if let Some(token) = n.use_tkn {
                f(token);
            }
            if let Some(child) = n.r#type.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.leading_ns_separator_tkn {
                f(token);
            }
            if let Some(child) = n.prefix.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.ns_separator_tkn {
                f(token);
            }
            if let Some(token) = n.open_curly_bracket_tkn {
                f(token);
            }
            for child in n.uses.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn {
                f(token);
            }
            if let Some(token) = n.semi_colon_tkn {
                f(token);
            }
        }
        Node::StmtUse(n) => {
            if let Some(child) = n.r#type.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.ns_separator_tkn {
                f(token);
            }
            if let Some(child) = n.r#use.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.as_tkn {
                f(token);
            }
            if let Some(child) = n.alias.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::StmtWhile(n) => {
            if let Some(token) = n.while_tkn {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn {
                f(token);
            }
            if let Some(child) = n.cond.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn {
                f(token);
            }
            if let Some(token) = n.colon_tkn {
                f(token);
            }
            if let Some(child) = n.stmt.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.end_while_tkn {
                f(token);
            }
            if let Some(token) = n.semi_colon_tkn {
                f(token);
            }
        }
        Node::ExprArray(n) => {
            if let Some(token) = n.array_tkn {
                f(token);
            }
            if let Some(token) = n.open_bracket_tkn {
                f(token);
            }
            for child in n.items.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_bracket_tkn {
                f(token);
            }
        }
        Node::ExprArrayDimFetch(n) => {
            if let Some(child) = n.var.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.open_bracket_tkn {
                f(token);
            }
            if let Some(child) = n.dim.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_bracket_tkn {
                f(token);
            }
        }
        Node::ExprArrayItem(n) => {
            if let Some(token) = n.ellipsis_tkn {
                f(token);
            }
            if let Some(child) = n.key.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.double_arrow_tkn {
                f(token);
            }
            if let Some(token) = n.ampersand_tkn {
                f(token);
            }
            if let Some(child) = n.val.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprArrowFunction(n) => {
            for child in n.attr_groups.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.static_tkn {
                f(token);
            }
            if let Some(token) = n.fn_tkn {
                f(token);
            }
            if let Some(token) = n.ampersand_tkn {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn {
                f(token);
            }
            for child in n.params.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn {
                f(token);
            }
            if let Some(token) = n.colon_tkn {
                f(token);
            }
            if let Some(child) = n.return_type.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.double_arrow_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprBrackets(n) => {
            if let Some(token) = n.open_parenthesis_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn {
                f(token);
            }
        }
        Node::ExprBitwiseNot(n) => {
            if let Some(token) = n.tilda_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprBooleanNot(n) => {
            if let Some(token) = n.exclamation_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprClassConstFetch(n) => {
            if let Some(child) = n.class.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.double_colon_tkn {
                f(token);
            }
            if let Some(token) = n.open_curly_bracket_tkn {
                f(token);
            }
            if let Some(child) = n.r#const.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn {
                f(token);
            }
        }
        Node::ExprClone(n) => {
            if let Some(token) = n.clone_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprThrow(n) => {
            if let Some(token) = n.throw_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprClosure(n) => {
            for child in n.attr_groups.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.static_tkn {
                f(token);
            }
            if let Some(token) = n.function_tkn {
                f(token);
            }
            if let Some(token) = n.ampersand_tkn {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn {
                f(token);
            }
            for child in n.params.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn {
                f(token);
            }
            if let Some(token) = n.use_tkn {
                f(token);
            }
            if let Some(token) = n.use_open_parenthesis_tkn {
                f(token);
            }
            for child in n.uses.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.use_close_parenthesis_tkn {
                f(token);
            }
            if let Some(token) = n.colon_tkn {
                f(token);
            }
            if let Some(child) = n.return_type.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.open_curly_bracket_tkn {
                f(token);
            }
            for child in n.stmts.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn {
                f(token);
            }
        }
        Node::ExprClosureUse(n) => {
            if let Some(token) = n.ampersand_tkn {
                f(token);
            }
            if let Some(child) = n.var.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprConstFetch(n) => {
            if let Some(child) = n.r#const.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprEmpty(n) => {
            if let Some(token) = n.empty_tkn {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn {
                f(token);
            }
        }
        Node::ExprErrorSuppress(n) => {
            if let Some(token) = n.at_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprEval(n) => {
            if let Some(token) = n.eval_tkn {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn {
                f(token);
            }
        }
        Node::ExprExit(n) => {
            if let Some(token) = n.exit_tkn {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn {
                f(token);
            }
        }
        Node::ExprFunctionCall(n) => {
            if let Some(child) = n.function.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.open_parenthesis_tkn {
                f(token);
            }
            for child in n.args.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn {
                f(token);
            }
        }
        Node::ExprInclude(n) => {
            if let Some(token) = n.include_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprIncludeOnce(n) => {
            if let Some(token) = n.include_once_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprInstanceOf(n) => {
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.instance_of_tkn {
                f(token);
            }
            if let Some(child) = n.class.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprIsset(n) => {
            if let Some(token) = n.isset_tkn {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn {
                f(token);
            }
            for child in n.vars.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn {
                f(token);
            }
        }
        Node::ExprList(n) => {
            if let Some(token) = n.list_tkn {
                f(token);
            }
            if let Some(token) = n.open_bracket_tkn {
                f(token);
            }
            for child in n.items.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_bracket_tkn {
                f(token);
            }
        }
        Node::ExprMethodCall(n) => {
            if let Some(child) = n.var.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.object_operator_tkn {
                f(token);
            }
            if let Some(token) = n.open_curly_bracket_tkn {
                f(token);
            }
            if let Some(child) = n.method.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn {
                f(token);
            }
            for child in n.args.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn {
                f(token);
            }
        }
        Node::ExprNullsafeMethodCall(n) => {
            if let Some(child) = n.var.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.object_operator_tkn {
                f(token);
            }
            if let Some(token) = n.open_curly_bracket_tkn {
                f(token);
            }
            if let Some(child) = n.method.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn {
                f(token);
            }
            for child in n.args.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn {
                f(token);
            }
        }
        Node::ExprNullsafePropertyFetch(n) => {
            if let Some(child) = n.var.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.object_operator_tkn {
                f(token);
            }
            if let Some(token) = n.open_curly_bracket_tkn {
                f(token);
            }
            if let Some(child) = n.prop.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn {
                f(token);
            }
        }
        Node::ExprNew(n) => {
            if let Some(token) = n.new_tkn {
                f(token);
            }
            if let Some(child) = n.class.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.open_parenthesis_tkn {
                f(token);
            }
            for child in n.args.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn {
                f(token);
            }
        }
        Node::ExprPostDec(n) => {
            if let Some(child) = n.var.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.dec_tkn {
                f(token);
            }
        }
        Node::ExprPostInc(n) => {
            if let Some(child) = n.var.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.inc_tkn {
                f(token);
            }
        }
        Node::ExprPreDec(n) => {
            if let Some(token) = n.dec_tkn {
                f(token);
            }
            if let Some(child) = n.var.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprPreInc(n) => {
            if let Some(token) = n.inc_tkn {
                f(token);
            }
            if let Some(child) = n.var.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprPrint(n) => {
            if let Some(token) = n.print_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprPropertyFetch(n) => {
            if let Some(child) = n.var.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.object_operator_tkn {
                f(token);
            }
            if let Some(token) = n.open_curly_bracket_tkn {
                f(token);
            }
            if let Some(child) = n.prop.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn {
                f(token);
            }
        }
        Node::ExprRequire(n) => {
            if let Some(token) = n.require_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprRequireOnce(n) => {
            if let Some(token) = n.require_once_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprShellExec(n) => {
            if let Some(token) = n.open_backtick_tkn {
                f(token);
            }
            for child in n.parts.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_backtick_tkn {
                f(token);
            }
        }
        Node::ExprStaticCall(n) => {
            if let Some(child) = n.class.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.double_colon_tkn {
                f(token);
            }
            if let Some(token) = n.open_curly_bracket_tkn {
                f(token);
            }
            if let Some(child) = n.call.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn {
                f(token);
            }
            for child in n.args.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn {
                f(token);
            }
        }
        Node::ExprStaticPropertyFetch(n) => {
            if let Some(child) = n.class.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.double_colon_tkn {
                f(token);
            }
            if let Some(child) = n.prop.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprTernary(n) => {
            if let Some(child) = n.cond.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.question_tkn {
                f(token);
            }
            if let Some(child) = n.if_true.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.colon_tkn {
                f(token);
            }
            if let Some(child) = n.if_false.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprMatch(n) => {
            if let Some(token) = n.match_tkn {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn {
                f(token);
            }
            if let Some(token) = n.open_curly_bracket_tkn {
                f(token);
            }
            for child in n.arms.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn {
                f(token);
            }
        }
        Node::MatchArm(n) => {
            if let Some(token) = n.default_tkn {
                f(token);
            }
            for child in n.exprs.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.double_arrow_tkn {
                f(token);
            }
            if let Some(child) = n.return_expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprUnaryMinus(n) => {
            if let Some(token) = n.minus_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprUnaryPlus(n) => {
            if let Some(token) = n.plus_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprVariable(n) => {
            if let Some(token) = n.dollar_tkn {
                f(token);
            }
            if let Some(token) = n.open_curly_bracket_tkn {
                f(token);
            }
            if let Some(child) = n.name.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn {
                f(token);
            }
        }
        Node::ExprYield(n) => {
            if let Some(token) = n.yield_tkn {
                f(token);
            }
            if let Some(child) = n.key.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.double_arrow_tkn {
                f(token);
            }
            if let Some(child) = n.val.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprYieldFrom(n) => {
            if let Some(token) = n.yield_from_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprAssign(n) => {
            if let Some(child) = n.var.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.equal_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprAssignReference(n) => {
            if let Some(child) = n.var.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.equal_tkn {
                f(token);
            }
            if let Some(token) = n.ampersand_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprAssignBitwiseAnd(n) => {
            if let Some(child) = n.var.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.equal_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprAssignBitwiseOr(n) => {
            if let Some(child) = n.var.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.equal_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprAssignBitwiseXor(n) => {
            if let Some(child) = n.var.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.equal_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprAssignCoalesce(n) => {
            if let Some(child) = n.var.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.equal_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprAssignConcat(n) => {
            if let Some(child) = n.var.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.equal_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprAssignDiv(n) => {
            if let Some(child) = n.var.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.equal_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprAssignMinus(n) => {
            if let Some(child) = n.var.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.equal_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprAssignMod(n) => {
            if let Some(child) = n.var.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.equal_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprAssignMul(n) => {
            if let Some(child) = n.var.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.equal_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprAssignPlus(n) => {
            if let Some(child) = n.var.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.equal_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprAssignPow(n) => {
            if let Some(child) = n.var.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.equal_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprAssignShiftLeft(n) => {
            if let Some(child) = n.var.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.equal_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprAssignShiftRight(n) => {
            if let Some(child) = n.var.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.equal_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprBinaryBitwiseAnd(n) => {
            if let Some(child) = n.left.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.op_tkn {
                f(token);
            }
            if let Some(child) = n.right.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprBinaryBitwiseOr(n) => {
            if let Some(child) = n.left.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.op_tkn {
                f(token);
            }
            if let Some(child) = n.right.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprBinaryBitwiseXor(n) => {
            if let Some(child) = n.left.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.op_tkn {
                f(token);
            }
            if let Some(child) = n.right.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprBinaryBooleanAnd(n) => {
            if let Some(child) = n.left.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.op_tkn {
                f(token);
            }
            if let Some(child) = n.right.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprBinaryBooleanOr(n) => {
            if let Some(child) = n.left.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.op_tkn {
                f(token);
            }
            if let Some(child) = n.right.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprBinaryCoalesce(n) => {
            if let Some(child) = n.left.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.op_tkn {
                f(token);
            }
            if let Some(child) = n.right.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprBinaryPipe(n) => {
            if let Some(child) = n.left.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.op_tkn {
                f(token);
            }
            if let Some(child) = n.right.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprBinaryConcat(n) => {
            if let Some(child) = n.left.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.op_tkn {
                f(token);
            }
            if let Some(child) = n.right.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprBinaryDiv(n) => {
            if let Some(child) = n.left.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.op_tkn {
                f(token);
            }
            if let Some(child) = n.right.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprBinaryEqual(n) => {
            if let Some(child) = n.left.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.op_tkn {
                f(token);
            }
            if let Some(child) = n.right.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprBinaryGreater(n) => {
            if let Some(child) = n.left.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.op_tkn {
                f(token);
            }
            if let Some(child) = n.right.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprBinaryGreaterOrEqual(n) => {
            if let Some(child) = n.left.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.op_tkn {
                f(token);
            }
            if let Some(child) = n.right.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprBinaryIdentical(n) => {
            if let Some(child) = n.left.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.op_tkn {
                f(token);
            }
            if let Some(child) = n.right.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprBinaryLogicalAnd(n) => {
            if let Some(child) = n.left.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.op_tkn {
                f(token);
            }
            if let Some(child) = n.right.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprBinaryLogicalOr(n) => {
            if let Some(child) = n.left.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.op_tkn {
                f(token);
            }
            if let Some(child) = n.right.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprBinaryLogicalXor(n) => {
            if let Some(child) = n.left.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.op_tkn {
                f(token);
            }
            if let Some(child) = n.right.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprBinaryMinus(n) => {
            if let Some(child) = n.left.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.op_tkn {
                f(token);
            }
            if let Some(child) = n.right.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprBinaryMod(n) => {
            if let Some(child) = n.left.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.op_tkn {
                f(token);
            }
            if let Some(child) = n.right.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprBinaryMul(n) => {
            if let Some(child) = n.left.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.op_tkn {
                f(token);
            }
            if let Some(child) = n.right.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprBinaryNotEqual(n) => {
            if let Some(child) = n.left.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.op_tkn {
                f(token);
            }
            if let Some(child) = n.right.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprBinaryNotIdentical(n) => {
            if let Some(child) = n.left.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.op_tkn {
                f(token);
            }
            if let Some(child) = n.right.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprBinaryPlus(n) => {
            if let Some(child) = n.left.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.op_tkn {
                f(token);
            }
            if let Some(child) = n.right.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprBinaryPow(n) => {
            if let Some(child) = n.left.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.op_tkn {
                f(token);
            }
            if let Some(child) = n.right.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprBinaryShiftLeft(n) => {
            if let Some(child) = n.left.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.op_tkn {
                f(token);
            }
            if let Some(child) = n.right.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprBinaryShiftRight(n) => {
            if let Some(child) = n.left.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.op_tkn {
                f(token);
            }
            if let Some(child) = n.right.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprBinarySmaller(n) => {
            if let Some(child) = n.left.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.op_tkn {
                f(token);
            }
            if let Some(child) = n.right.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprBinarySmallerOrEqual(n) => {
            if let Some(child) = n.left.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.op_tkn {
                f(token);
            }
            if let Some(child) = n.right.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprBinarySpaceship(n) => {
            if let Some(child) = n.left.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.op_tkn {
                f(token);
            }
            if let Some(child) = n.right.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprCastArray(n) => {
            if let Some(token) = n.cast_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprCastBool(n) => {
            if let Some(token) = n.cast_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprCastDouble(n) => {
            if let Some(token) = n.cast_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprCastInt(n) => {
            if let Some(token) = n.cast_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprCastObject(n) => {
            if let Some(token) = n.cast_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprCastString(n) => {
            if let Some(token) = n.cast_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprCastUnset(n) => {
            if let Some(token) = n.cast_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ExprCastVoid(n) => {
            if let Some(token) = n.cast_tkn {
                f(token);
            }
            if let Some(child) = n.expr.as_ref() {
                for_each_token(child, f);
            }
        }
        Node::ScalarDnumber(n) => {
            if let Some(token) = n.number_tkn {
                f(token);
            }
        }
        Node::ScalarEncapsed(n) => {
            if let Some(token) = n.open_quote_tkn {
                f(token);
            }
            for child in n.parts.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_quote_tkn {
                f(token);
            }
        }
        Node::ScalarEncapsedStringPart(n) => {
            if let Some(token) = n.encapsed_str_tkn {
                f(token);
            }
        }
        Node::ScalarEncapsedStringVar(n) => {
            if let Some(token) = n.dollar_open_curly_bracket_tkn {
                f(token);
            }
            if let Some(child) = n.name.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.open_square_bracket_tkn {
                f(token);
            }
            if let Some(child) = n.dim.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_square_bracket_tkn {
                f(token);
            }
            if let Some(token) = n.close_curly_bracket_tkn {
                f(token);
            }
        }
        Node::ScalarEncapsedStringBrackets(n) => {
            if let Some(token) = n.open_curly_bracket_tkn {
                f(token);
            }
            if let Some(child) = n.var.as_ref() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn {
                f(token);
            }
        }
        Node::ScalarHeredoc(n) => {
            if let Some(token) = n.open_heredoc_tkn {
                f(token);
            }
            for child in n.parts.iter().flatten() {
                for_each_token(child, f);
            }
            if let Some(token) = n.close_heredoc_tkn {
                f(token);
            }
        }
        Node::ScalarLnumber(n) => {
            if let Some(token) = n.number_tkn {
                f(token);
            }
        }
        Node::ScalarMagicConstant(n) => {
            if let Some(token) = n.magic_const_tkn {
                f(token);
            }
        }
        Node::ScalarString(n) => {
            if let Some(token) = n.minus_tkn {
                f(token);
            }
            if let Some(token) = n.string_tkn {
                f(token);
            }
        }
        Node::Name(n) => {
            for child in n.parts.iter().flatten() {
                for_each_token(child, f);
            }
        }
        Node::NameFullyQualified(n) => {
            if let Some(token) = n.ns_separator_tkn {
                f(token);
            }
            for child in n.parts.iter().flatten() {
                for_each_token(child, f);
            }
        }
        Node::NameRelative(n) => {
            if let Some(token) = n.ns_tkn {
                f(token);
            }
            if let Some(token) = n.ns_separator_tkn {
                f(token);
            }
            for child in n.parts.iter().flatten() {
                for_each_token(child, f);
            }
        }
        Node::NamePart(n) => {
            if let Some(token) = n.string_tkn {
                f(token);
            }
        }
    }
}

/// Like [`for_each_token`], with the slot holding each token, to swap it.
pub fn for_each_token_mut<'a>(node: &mut Node<'a>, f: &mut dyn FnMut(&mut &'a Token<'a>)) {
    match node {
        Node::Root(n) => {
            for child in n.stmts.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.end_tkn.as_mut() {
                f(token);
            }
        }
        Node::Nullable(n) => {
            if let Some(token) = n.question_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::Union(n) => {
            for child in n.types.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
        }
        Node::Intersection(n) => {
            if let Some(token) = n.open_parenthesis_tkn.as_mut() {
                f(token);
            }
            for child in n.types.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn.as_mut() {
                f(token);
            }
        }
        Node::Parameter(n) => {
            for child in n.attr_groups.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            for child in n.modifiers.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(child) = n.r#type.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.ampersand_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.variadic_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.var.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.equal_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.default_value.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.open_curly_bracket_tkn.as_mut() {
                f(token);
            }
            for child in n.hooks.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn.as_mut() {
                f(token);
            }
        }
        Node::PropertyHook(n) => {
            for child in n.attr_groups.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            for child in n.modifiers.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.ampersand_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.name.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.open_parenthesis_tkn.as_mut() {
                f(token);
            }
            for child in n.params.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.double_arrow_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(child) = n.stmt.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.semi_colon_tkn.as_mut() {
                f(token);
            }
        }
        Node::Identifier(n) => {
            if let Some(token) = n.identifier_tkn.as_mut() {
                f(token);
            }
        }
        Node::Argument(n) => {
            if let Some(child) = n.name.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.colon_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.variadic_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.placeholder_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.ampersand_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::Attribute(n) => {
            if let Some(child) = n.name.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.open_parenthesis_tkn.as_mut() {
                f(token);
            }
            for child in n.args.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn.as_mut() {
                f(token);
            }
        }
        Node::AttributeGroup(n) => {
            if let Some(token) = n.open_attribute_tkn.as_mut() {
                f(token);
            }
            for child in n.attrs.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_attribute_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtBreak(n) => {
            if let Some(token) = n.break_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.semi_colon_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtCase(n) => {
            if let Some(token) = n.case_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.cond.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.case_separator_tkn.as_mut() {
                f(token);
            }
            for child in n.stmts.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
        }
        Node::StmtCatch(n) => {
            if let Some(token) = n.catch_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn.as_mut() {
                f(token);
            }
            for child in n.types.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(child) = n.var.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_curly_bracket_tkn.as_mut() {
                f(token);
            }
            for child in n.stmts.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtClass(n) => {
            for child in n.attr_groups.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            for child in n.modifiers.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.class_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.name.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.open_parenthesis_tkn.as_mut() {
                f(token);
            }
            for child in n.args.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.extends_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.extends.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.implements_tkn.as_mut() {
                f(token);
            }
            for child in n.implements.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.open_curly_bracket_tkn.as_mut() {
                f(token);
            }
            for child in n.stmts.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtClassConstList(n) => {
            for child in n.attr_groups.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            for child in n.modifiers.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.const_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.r#type.as_mut() {
                for_each_token_mut(child, f);
            }
            for child in n.consts.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.semi_colon_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtClassMethod(n) => {
            for child in n.attr_groups.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            for child in n.modifiers.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.function_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.ampersand_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.name.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.open_parenthesis_tkn.as_mut() {
                f(token);
            }
            for child in n.params.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.colon_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.return_type.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(child) = n.stmt.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::StmtConstList(n) => {
            if let Some(token) = n.const_tkn.as_mut() {
                f(token);
            }
            for child in n.consts.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.semi_colon_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtConstant(n) => {
            if let Some(child) = n.name.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.equal_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::StmtContinue(n) => {
            if let Some(token) = n.continue_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.semi_colon_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtDeclare(n) => {
            if let Some(token) = n.declare_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn.as_mut() {
                f(token);
            }
            for child in n.consts.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.colon_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.stmt.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.end_declare_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.semi_colon_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtDefault(n) => {
            if let Some(token) = n.default_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.case_separator_tkn.as_mut() {
                f(token);
            }
            for child in n.stmts.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
        }
        Node::StmtDo(n) => {
            if let Some(token) = n.do_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.stmt.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.while_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.cond.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.semi_colon_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtEcho(n) => {
            if let Some(token) = n.echo_tkn.as_mut() {
                f(token);
            }
            for child in n.exprs.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.semi_colon_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtElse(n) => {
            if let Some(token) = n.else_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.colon_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.stmt.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::StmtElseIf(n) => {
            if let Some(token) = n.else_if_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.cond.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.colon_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.stmt.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::StmtExpression(n) => {
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.semi_colon_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtFinally(n) => {
            if let Some(token) = n.finally_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_curly_bracket_tkn.as_mut() {
                f(token);
            }
            for child in n.stmts.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtFor(n) => {
            if let Some(token) = n.for_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn.as_mut() {
                f(token);
            }
            for child in n.init.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.init_semi_colon_tkn.as_mut() {
                f(token);
            }
            for child in n.cond.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.cond_semi_colon_tkn.as_mut() {
                f(token);
            }
            for child in n.r#loop.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.colon_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.stmt.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.end_for_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.semi_colon_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtForeach(n) => {
            if let Some(token) = n.foreach_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.as_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.key.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.double_arrow_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.ampersand_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.var.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.colon_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.stmt.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.end_foreach_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.semi_colon_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtFunction(n) => {
            for child in n.attr_groups.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.function_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.ampersand_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.name.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.open_parenthesis_tkn.as_mut() {
                f(token);
            }
            for child in n.params.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.colon_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.return_type.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.open_curly_bracket_tkn.as_mut() {
                f(token);
            }
            for child in n.stmts.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtGlobal(n) => {
            if let Some(token) = n.global_tkn.as_mut() {
                f(token);
            }
            for child in n.vars.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.semi_colon_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtGoto(n) => {
            if let Some(token) = n.goto_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.label.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.semi_colon_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtHaltCompiler(n) => {
            if let Some(token) = n.halt_compiler_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.close_parenthesis_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.semi_colon_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtIf(n) => {
            if let Some(token) = n.if_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.cond.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.colon_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.stmt.as_mut() {
                for_each_token_mut(child, f);
            }
            for child in n.else_if.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(child) = n.r#else.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.end_if_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.semi_colon_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtInlineHtml(n) => {
            if let Some(token) = n.inline_html_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtEnum(n) => {
            for child in n.attr_groups.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.enum_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.name.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.colon_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.r#type.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.implements_tkn.as_mut() {
                f(token);
            }
            for child in n.implements.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.open_curly_bracket_tkn.as_mut() {
                f(token);
            }
            for child in n.stmts.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtEnumCase(n) => {
            for child in n.attr_groups.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.case_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.name.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.equal_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.semi_colon_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtInterface(n) => {
            for child in n.attr_groups.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.interface_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.name.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.extends_tkn.as_mut() {
                f(token);
            }
            for child in n.extends.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.open_curly_bracket_tkn.as_mut() {
                f(token);
            }
            for child in n.stmts.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtLabel(n) => {
            if let Some(child) = n.name.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.colon_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtNamespace(n) => {
            if let Some(token) = n.ns_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.name.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.open_curly_bracket_tkn.as_mut() {
                f(token);
            }
            for child in n.stmts.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.semi_colon_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtNop(n) => {
            if let Some(token) = n.semi_colon_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtProperty(n) => {
            if let Some(child) = n.var.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.equal_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::StmtPropertyList(n) => {
            for child in n.attr_groups.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            for child in n.modifiers.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(child) = n.r#type.as_mut() {
                for_each_token_mut(child, f);
            }
            for child in n.props.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.semi_colon_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_curly_bracket_tkn.as_mut() {
                f(token);
            }
            for child in n.hooks.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtReturn(n) => {
            if let Some(token) = n.return_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.semi_colon_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtStatic(n) => {
            if let Some(token) = n.static_tkn.as_mut() {
                f(token);
            }
            for child in n.vars.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.semi_colon_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtStaticVar(n) => {
            if let Some(child) = n.var.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.equal_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::StmtStmtList(n) => {
            if let Some(token) = n.open_curly_bracket_tkn.as_mut() {
                f(token);
            }
            for child in n.stmts.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtSwitch(n) => {
            if let Some(token) = n.switch_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.cond.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.colon_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_curly_bracket_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.case_separator_tkn.as_mut() {
                f(token);
            }
            for child in n.cases.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.end_switch_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.semi_colon_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtThrow(n) => {
            if let Some(token) = n.throw_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.semi_colon_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtTrait(n) => {
            for child in n.attr_groups.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.trait_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.name.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.open_curly_bracket_tkn.as_mut() {
                f(token);
            }
            for child in n.stmts.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtTraitUse(n) => {
            if let Some(token) = n.use_tkn.as_mut() {
                f(token);
            }
            for child in n.traits.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.open_curly_bracket_tkn.as_mut() {
                f(token);
            }
            for child in n.adaptations.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.semi_colon_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtTraitUseAlias(n) => {
            if let Some(child) = n.r#trait.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.double_colon_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.method.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.as_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.modifier.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(child) = n.alias.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.semi_colon_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtTraitUsePrecedence(n) => {
            if let Some(child) = n.r#trait.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.double_colon_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.method.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.insteadof_tkn.as_mut() {
                f(token);
            }
            for child in n.insteadof.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.semi_colon_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtTry(n) => {
            if let Some(token) = n.try_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_curly_bracket_tkn.as_mut() {
                f(token);
            }
            for child in n.stmts.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn.as_mut() {
                f(token);
            }
            for child in n.catches.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(child) = n.finally.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::StmtUnset(n) => {
            if let Some(token) = n.unset_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn.as_mut() {
                f(token);
            }
            for child in n.vars.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.semi_colon_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtUseList(n) => {
            if let Some(token) = n.use_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.r#type.as_mut() {
                for_each_token_mut(child, f);
            }
            for child in n.uses.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.semi_colon_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtGroupUseList(n) => {
            if let Some(token) = n.use_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.r#type.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.leading_ns_separator_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.prefix.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.ns_separator_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_curly_bracket_tkn.as_mut() {
                f(token);
            }
            for child in n.uses.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.semi_colon_tkn.as_mut() {
                f(token);
            }
        }
        Node::StmtUse(n) => {
            if let Some(child) = n.r#type.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.ns_separator_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.r#use.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.as_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.alias.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::StmtWhile(n) => {
            if let Some(token) = n.while_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.cond.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.colon_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.stmt.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.end_while_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.semi_colon_tkn.as_mut() {
                f(token);
            }
        }
        Node::ExprArray(n) => {
            if let Some(token) = n.array_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_bracket_tkn.as_mut() {
                f(token);
            }
            for child in n.items.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_bracket_tkn.as_mut() {
                f(token);
            }
        }
        Node::ExprArrayDimFetch(n) => {
            if let Some(child) = n.var.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.open_bracket_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.dim.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_bracket_tkn.as_mut() {
                f(token);
            }
        }
        Node::ExprArrayItem(n) => {
            if let Some(token) = n.ellipsis_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.key.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.double_arrow_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.ampersand_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.val.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprArrowFunction(n) => {
            for child in n.attr_groups.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.static_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.fn_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.ampersand_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn.as_mut() {
                f(token);
            }
            for child in n.params.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.colon_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.return_type.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.double_arrow_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprBrackets(n) => {
            if let Some(token) = n.open_parenthesis_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn.as_mut() {
                f(token);
            }
        }
        Node::ExprBitwiseNot(n) => {
            if let Some(token) = n.tilda_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprBooleanNot(n) => {
            if let Some(token) = n.exclamation_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprClassConstFetch(n) => {
            if let Some(child) = n.class.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.double_colon_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_curly_bracket_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.r#const.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn.as_mut() {
                f(token);
            }
        }
        Node::ExprClone(n) => {
            if let Some(token) = n.clone_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprThrow(n) => {
            if let Some(token) = n.throw_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprClosure(n) => {
            for child in n.attr_groups.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.static_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.function_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.ampersand_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn.as_mut() {
                f(token);
            }
            for child in n.params.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.use_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.use_open_parenthesis_tkn.as_mut() {
                f(token);
            }
            for child in n.uses.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.use_close_parenthesis_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.colon_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.return_type.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.open_curly_bracket_tkn.as_mut() {
                f(token);
            }
            for child in n.stmts.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn.as_mut() {
                f(token);
            }
        }
        Node::ExprClosureUse(n) => {
            if let Some(token) = n.ampersand_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.var.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprConstFetch(n) => {
            if let Some(child) = n.r#const.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprEmpty(n) => {
            if let Some(token) = n.empty_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn.as_mut() {
                f(token);
            }
        }
        Node::ExprErrorSuppress(n) => {
            if let Some(token) = n.at_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprEval(n) => {
            if let Some(token) = n.eval_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn.as_mut() {
                f(token);
            }
        }
        Node::ExprExit(n) => {
            if let Some(token) = n.exit_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn.as_mut() {
                f(token);
            }
        }
        Node::ExprFunctionCall(n) => {
            if let Some(child) = n.function.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.open_parenthesis_tkn.as_mut() {
                f(token);
            }
            for child in n.args.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn.as_mut() {
                f(token);
            }
        }
        Node::ExprInclude(n) => {
            if let Some(token) = n.include_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprIncludeOnce(n) => {
            if let Some(token) = n.include_once_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprInstanceOf(n) => {
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.instance_of_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.class.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprIsset(n) => {
            if let Some(token) = n.isset_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn.as_mut() {
                f(token);
            }
            for child in n.vars.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn.as_mut() {
                f(token);
            }
        }
        Node::ExprList(n) => {
            if let Some(token) = n.list_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_bracket_tkn.as_mut() {
                f(token);
            }
            for child in n.items.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_bracket_tkn.as_mut() {
                f(token);
            }
        }
        Node::ExprMethodCall(n) => {
            if let Some(child) = n.var.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.object_operator_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_curly_bracket_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.method.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn.as_mut() {
                f(token);
            }
            for child in n.args.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn.as_mut() {
                f(token);
            }
        }
        Node::ExprNullsafeMethodCall(n) => {
            if let Some(child) = n.var.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.object_operator_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_curly_bracket_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.method.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn.as_mut() {
                f(token);
            }
            for child in n.args.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn.as_mut() {
                f(token);
            }
        }
        Node::ExprNullsafePropertyFetch(n) => {
            if let Some(child) = n.var.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.object_operator_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_curly_bracket_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.prop.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn.as_mut() {
                f(token);
            }
        }
        Node::ExprNew(n) => {
            if let Some(token) = n.new_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.class.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.open_parenthesis_tkn.as_mut() {
                f(token);
            }
            for child in n.args.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn.as_mut() {
                f(token);
            }
        }
        Node::ExprPostDec(n) => {
            if let Some(child) = n.var.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.dec_tkn.as_mut() {
                f(token);
            }
        }
        Node::ExprPostInc(n) => {
            if let Some(child) = n.var.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.inc_tkn.as_mut() {
                f(token);
            }
        }
        Node::ExprPreDec(n) => {
            if let Some(token) = n.dec_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.var.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprPreInc(n) => {
            if let Some(token) = n.inc_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.var.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprPrint(n) => {
            if let Some(token) = n.print_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprPropertyFetch(n) => {
            if let Some(child) = n.var.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.object_operator_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_curly_bracket_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.prop.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn.as_mut() {
                f(token);
            }
        }
        Node::ExprRequire(n) => {
            if let Some(token) = n.require_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprRequireOnce(n) => {
            if let Some(token) = n.require_once_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprShellExec(n) => {
            if let Some(token) = n.open_backtick_tkn.as_mut() {
                f(token);
            }
            for child in n.parts.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_backtick_tkn.as_mut() {
                f(token);
            }
        }
        Node::ExprStaticCall(n) => {
            if let Some(child) = n.class.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.double_colon_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_curly_bracket_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.call.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn.as_mut() {
                f(token);
            }
            for child in n.args.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn.as_mut() {
                f(token);
            }
        }
        Node::ExprStaticPropertyFetch(n) => {
            if let Some(child) = n.class.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.double_colon_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.prop.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprTernary(n) => {
            if let Some(child) = n.cond.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.question_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.if_true.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.colon_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.if_false.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprMatch(n) => {
            if let Some(token) = n.match_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_parenthesis_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_parenthesis_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_curly_bracket_tkn.as_mut() {
                f(token);
            }
            for child in n.arms.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn.as_mut() {
                f(token);
            }
        }
        Node::MatchArm(n) => {
            if let Some(token) = n.default_tkn.as_mut() {
                f(token);
            }
            for child in n.exprs.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.double_arrow_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.return_expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprUnaryMinus(n) => {
            if let Some(token) = n.minus_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprUnaryPlus(n) => {
            if let Some(token) = n.plus_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprVariable(n) => {
            if let Some(token) = n.dollar_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.open_curly_bracket_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.name.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn.as_mut() {
                f(token);
            }
        }
        Node::ExprYield(n) => {
            if let Some(token) = n.yield_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.key.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.double_arrow_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.val.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprYieldFrom(n) => {
            if let Some(token) = n.yield_from_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprAssign(n) => {
            if let Some(child) = n.var.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.equal_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprAssignReference(n) => {
            if let Some(child) = n.var.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.equal_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.ampersand_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprAssignBitwiseAnd(n) => {
            if let Some(child) = n.var.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.equal_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprAssignBitwiseOr(n) => {
            if let Some(child) = n.var.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.equal_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprAssignBitwiseXor(n) => {
            if let Some(child) = n.var.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.equal_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprAssignCoalesce(n) => {
            if let Some(child) = n.var.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.equal_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprAssignConcat(n) => {
            if let Some(child) = n.var.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.equal_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprAssignDiv(n) => {
            if let Some(child) = n.var.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.equal_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprAssignMinus(n) => {
            if let Some(child) = n.var.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.equal_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprAssignMod(n) => {
            if let Some(child) = n.var.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.equal_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprAssignMul(n) => {
            if let Some(child) = n.var.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.equal_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprAssignPlus(n) => {
            if let Some(child) = n.var.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.equal_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprAssignPow(n) => {
            if let Some(child) = n.var.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.equal_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprAssignShiftLeft(n) => {
            if let Some(child) = n.var.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.equal_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprAssignShiftRight(n) => {
            if let Some(child) = n.var.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.equal_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprBinaryBitwiseAnd(n) => {
            if let Some(child) = n.left.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.op_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.right.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprBinaryBitwiseOr(n) => {
            if let Some(child) = n.left.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.op_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.right.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprBinaryBitwiseXor(n) => {
            if let Some(child) = n.left.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.op_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.right.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprBinaryBooleanAnd(n) => {
            if let Some(child) = n.left.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.op_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.right.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprBinaryBooleanOr(n) => {
            if let Some(child) = n.left.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.op_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.right.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprBinaryCoalesce(n) => {
            if let Some(child) = n.left.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.op_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.right.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprBinaryPipe(n) => {
            if let Some(child) = n.left.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.op_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.right.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprBinaryConcat(n) => {
            if let Some(child) = n.left.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.op_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.right.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprBinaryDiv(n) => {
            if let Some(child) = n.left.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.op_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.right.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprBinaryEqual(n) => {
            if let Some(child) = n.left.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.op_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.right.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprBinaryGreater(n) => {
            if let Some(child) = n.left.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.op_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.right.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprBinaryGreaterOrEqual(n) => {
            if let Some(child) = n.left.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.op_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.right.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprBinaryIdentical(n) => {
            if let Some(child) = n.left.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.op_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.right.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprBinaryLogicalAnd(n) => {
            if let Some(child) = n.left.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.op_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.right.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprBinaryLogicalOr(n) => {
            if let Some(child) = n.left.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.op_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.right.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprBinaryLogicalXor(n) => {
            if let Some(child) = n.left.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.op_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.right.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprBinaryMinus(n) => {
            if let Some(child) = n.left.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.op_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.right.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprBinaryMod(n) => {
            if let Some(child) = n.left.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.op_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.right.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprBinaryMul(n) => {
            if let Some(child) = n.left.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.op_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.right.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprBinaryNotEqual(n) => {
            if let Some(child) = n.left.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.op_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.right.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprBinaryNotIdentical(n) => {
            if let Some(child) = n.left.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.op_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.right.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprBinaryPlus(n) => {
            if let Some(child) = n.left.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.op_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.right.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprBinaryPow(n) => {
            if let Some(child) = n.left.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.op_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.right.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprBinaryShiftLeft(n) => {
            if let Some(child) = n.left.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.op_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.right.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprBinaryShiftRight(n) => {
            if let Some(child) = n.left.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.op_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.right.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprBinarySmaller(n) => {
            if let Some(child) = n.left.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.op_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.right.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprBinarySmallerOrEqual(n) => {
            if let Some(child) = n.left.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.op_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.right.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprBinarySpaceship(n) => {
            if let Some(child) = n.left.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.op_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.right.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprCastArray(n) => {
            if let Some(token) = n.cast_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprCastBool(n) => {
            if let Some(token) = n.cast_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprCastDouble(n) => {
            if let Some(token) = n.cast_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprCastInt(n) => {
            if let Some(token) = n.cast_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprCastObject(n) => {
            if let Some(token) = n.cast_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprCastString(n) => {
            if let Some(token) = n.cast_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprCastUnset(n) => {
            if let Some(token) = n.cast_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ExprCastVoid(n) => {
            if let Some(token) = n.cast_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.expr.as_mut() {
                for_each_token_mut(child, f);
            }
        }
        Node::ScalarDnumber(n) => {
            if let Some(token) = n.number_tkn.as_mut() {
                f(token);
            }
        }
        Node::ScalarEncapsed(n) => {
            if let Some(token) = n.open_quote_tkn.as_mut() {
                f(token);
            }
            for child in n.parts.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_quote_tkn.as_mut() {
                f(token);
            }
        }
        Node::ScalarEncapsedStringPart(n) => {
            if let Some(token) = n.encapsed_str_tkn.as_mut() {
                f(token);
            }
        }
        Node::ScalarEncapsedStringVar(n) => {
            if let Some(token) = n.dollar_open_curly_bracket_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.name.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.open_square_bracket_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.dim.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_square_bracket_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.close_curly_bracket_tkn.as_mut() {
                f(token);
            }
        }
        Node::ScalarEncapsedStringBrackets(n) => {
            if let Some(token) = n.open_curly_bracket_tkn.as_mut() {
                f(token);
            }
            if let Some(child) = n.var.as_mut() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_curly_bracket_tkn.as_mut() {
                f(token);
            }
        }
        Node::ScalarHeredoc(n) => {
            if let Some(token) = n.open_heredoc_tkn.as_mut() {
                f(token);
            }
            for child in n.parts.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
            if let Some(token) = n.close_heredoc_tkn.as_mut() {
                f(token);
            }
        }
        Node::ScalarLnumber(n) => {
            if let Some(token) = n.number_tkn.as_mut() {
                f(token);
            }
        }
        Node::ScalarMagicConstant(n) => {
            if let Some(token) = n.magic_const_tkn.as_mut() {
                f(token);
            }
        }
        Node::ScalarString(n) => {
            if let Some(token) = n.minus_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.string_tkn.as_mut() {
                f(token);
            }
        }
        Node::Name(n) => {
            for child in n.parts.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
        }
        Node::NameFullyQualified(n) => {
            if let Some(token) = n.ns_separator_tkn.as_mut() {
                f(token);
            }
            for child in n.parts.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
        }
        Node::NameRelative(n) => {
            if let Some(token) = n.ns_tkn.as_mut() {
                f(token);
            }
            if let Some(token) = n.ns_separator_tkn.as_mut() {
                f(token);
            }
            for child in n.parts.iter_mut().flatten() {
                for_each_token_mut(child, f);
            }
        }
        Node::NamePart(n) => {
            if let Some(token) = n.string_tkn.as_mut() {
                f(token);
            }
        }
    }
}
