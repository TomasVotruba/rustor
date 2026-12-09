//! Deep copy of a subtree, generated from php_parser's node definitions.
//! Tokens are immutable and shared, so they are not copied.

use php_parser::ast::*;
use php_parser::token::Token;

/// A deep copy of the subtree, so a rule can print one expression in several
/// places, each with its own trivia. Like Go's, the copy carries no resolved
/// names or other attributes.
pub fn clone<'a>(arena: &'a Arena, node: &Node<'a>) -> Node<'a> {
    match node {
        Node::Root(n) => Root {
            position: n.position,
            stmts: list(arena, &n.stmts),
            end_tkn: n.end_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::Nullable(n) => Nullable {
            position: n.position,
            question_tkn: n.question_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::Union(n) => Union {
            position: n.position,
            types: list(arena, &n.types),
            separator_tkns: tokens(arena, &n.separator_tkns),
            ..Default::default()
        }
        .node(arena),
        Node::Intersection(n) => Intersection {
            position: n.position,
            open_parenthesis_tkn: n.open_parenthesis_tkn,
            types: list(arena, &n.types),
            separator_tkns: tokens(arena, &n.separator_tkns),
            close_parenthesis_tkn: n.close_parenthesis_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::Parameter(n) => Parameter {
            position: n.position,
            attr_groups: list(arena, &n.attr_groups),
            modifiers: list(arena, &n.modifiers),
            r#type: child(arena, &n.r#type),
            ampersand_tkn: n.ampersand_tkn,
            variadic_tkn: n.variadic_tkn,
            var: child(arena, &n.var),
            equal_tkn: n.equal_tkn,
            default_value: child(arena, &n.default_value),
            open_curly_bracket_tkn: n.open_curly_bracket_tkn,
            hooks: list(arena, &n.hooks),
            close_curly_bracket_tkn: n.close_curly_bracket_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::PropertyHook(n) => PropertyHook {
            position: n.position,
            attr_groups: list(arena, &n.attr_groups),
            modifiers: list(arena, &n.modifiers),
            ampersand_tkn: n.ampersand_tkn,
            name: child(arena, &n.name),
            open_parenthesis_tkn: n.open_parenthesis_tkn,
            params: list(arena, &n.params),
            separator_tkns: tokens(arena, &n.separator_tkns),
            close_parenthesis_tkn: n.close_parenthesis_tkn,
            double_arrow_tkn: n.double_arrow_tkn,
            expr: child(arena, &n.expr),
            stmt: child(arena, &n.stmt),
            semi_colon_tkn: n.semi_colon_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::Identifier(n) => Identifier {
            position: n.position,
            identifier_tkn: n.identifier_tkn,
            value: n.value,
            ..Default::default()
        }
        .node(arena),
        Node::Argument(n) => Argument {
            position: n.position,
            name: child(arena, &n.name),
            colon_tkn: n.colon_tkn,
            variadic_tkn: n.variadic_tkn,
            placeholder_tkn: n.placeholder_tkn,
            ampersand_tkn: n.ampersand_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::Attribute(n) => Attribute {
            position: n.position,
            name: child(arena, &n.name),
            open_parenthesis_tkn: n.open_parenthesis_tkn,
            args: list(arena, &n.args),
            separator_tkns: tokens(arena, &n.separator_tkns),
            close_parenthesis_tkn: n.close_parenthesis_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::AttributeGroup(n) => AttributeGroup {
            position: n.position,
            open_attribute_tkn: n.open_attribute_tkn,
            attrs: list(arena, &n.attrs),
            separator_tkns: tokens(arena, &n.separator_tkns),
            close_attribute_tkn: n.close_attribute_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtBreak(n) => StmtBreak {
            position: n.position,
            break_tkn: n.break_tkn,
            expr: child(arena, &n.expr),
            semi_colon_tkn: n.semi_colon_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtCase(n) => StmtCase {
            position: n.position,
            case_tkn: n.case_tkn,
            cond: child(arena, &n.cond),
            case_separator_tkn: n.case_separator_tkn,
            stmts: list(arena, &n.stmts),
            ..Default::default()
        }
        .node(arena),
        Node::StmtCatch(n) => StmtCatch {
            position: n.position,
            catch_tkn: n.catch_tkn,
            open_parenthesis_tkn: n.open_parenthesis_tkn,
            types: list(arena, &n.types),
            separator_tkns: tokens(arena, &n.separator_tkns),
            var: child(arena, &n.var),
            close_parenthesis_tkn: n.close_parenthesis_tkn,
            open_curly_bracket_tkn: n.open_curly_bracket_tkn,
            stmts: list(arena, &n.stmts),
            close_curly_bracket_tkn: n.close_curly_bracket_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtClass(n) => StmtClass {
            position: n.position,
            attr_groups: list(arena, &n.attr_groups),
            modifiers: list(arena, &n.modifiers),
            class_tkn: n.class_tkn,
            name: child(arena, &n.name),
            open_parenthesis_tkn: n.open_parenthesis_tkn,
            args: list(arena, &n.args),
            separator_tkns: tokens(arena, &n.separator_tkns),
            close_parenthesis_tkn: n.close_parenthesis_tkn,
            extends_tkn: n.extends_tkn,
            extends: child(arena, &n.extends),
            implements_tkn: n.implements_tkn,
            implements: list(arena, &n.implements),
            implements_separator_tkns: tokens(arena, &n.implements_separator_tkns),
            open_curly_bracket_tkn: n.open_curly_bracket_tkn,
            stmts: list(arena, &n.stmts),
            close_curly_bracket_tkn: n.close_curly_bracket_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtClassConstList(n) => StmtClassConstList {
            position: n.position,
            attr_groups: list(arena, &n.attr_groups),
            modifiers: list(arena, &n.modifiers),
            const_tkn: n.const_tkn,
            r#type: child(arena, &n.r#type),
            consts: list(arena, &n.consts),
            separator_tkns: tokens(arena, &n.separator_tkns),
            semi_colon_tkn: n.semi_colon_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtClassMethod(n) => StmtClassMethod {
            position: n.position,
            attr_groups: list(arena, &n.attr_groups),
            modifiers: list(arena, &n.modifiers),
            function_tkn: n.function_tkn,
            ampersand_tkn: n.ampersand_tkn,
            name: child(arena, &n.name),
            open_parenthesis_tkn: n.open_parenthesis_tkn,
            params: list(arena, &n.params),
            separator_tkns: tokens(arena, &n.separator_tkns),
            close_parenthesis_tkn: n.close_parenthesis_tkn,
            colon_tkn: n.colon_tkn,
            return_type: child(arena, &n.return_type),
            stmt: child(arena, &n.stmt),
            ..Default::default()
        }
        .node(arena),
        Node::StmtConstList(n) => StmtConstList {
            position: n.position,
            const_tkn: n.const_tkn,
            consts: list(arena, &n.consts),
            separator_tkns: tokens(arena, &n.separator_tkns),
            semi_colon_tkn: n.semi_colon_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtConstant(n) => StmtConstant {
            position: n.position,
            name: child(arena, &n.name),
            equal_tkn: n.equal_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::StmtContinue(n) => StmtContinue {
            position: n.position,
            continue_tkn: n.continue_tkn,
            expr: child(arena, &n.expr),
            semi_colon_tkn: n.semi_colon_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtDeclare(n) => StmtDeclare {
            position: n.position,
            declare_tkn: n.declare_tkn,
            open_parenthesis_tkn: n.open_parenthesis_tkn,
            consts: list(arena, &n.consts),
            separator_tkns: tokens(arena, &n.separator_tkns),
            close_parenthesis_tkn: n.close_parenthesis_tkn,
            colon_tkn: n.colon_tkn,
            stmt: child(arena, &n.stmt),
            end_declare_tkn: n.end_declare_tkn,
            semi_colon_tkn: n.semi_colon_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtDefault(n) => StmtDefault {
            position: n.position,
            default_tkn: n.default_tkn,
            case_separator_tkn: n.case_separator_tkn,
            stmts: list(arena, &n.stmts),
            ..Default::default()
        }
        .node(arena),
        Node::StmtDo(n) => StmtDo {
            position: n.position,
            do_tkn: n.do_tkn,
            stmt: child(arena, &n.stmt),
            while_tkn: n.while_tkn,
            open_parenthesis_tkn: n.open_parenthesis_tkn,
            cond: child(arena, &n.cond),
            close_parenthesis_tkn: n.close_parenthesis_tkn,
            semi_colon_tkn: n.semi_colon_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtEcho(n) => StmtEcho {
            position: n.position,
            echo_tkn: n.echo_tkn,
            exprs: list(arena, &n.exprs),
            separator_tkns: tokens(arena, &n.separator_tkns),
            semi_colon_tkn: n.semi_colon_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtElse(n) => StmtElse {
            position: n.position,
            else_tkn: n.else_tkn,
            colon_tkn: n.colon_tkn,
            stmt: child(arena, &n.stmt),
            ..Default::default()
        }
        .node(arena),
        Node::StmtElseIf(n) => StmtElseIf {
            position: n.position,
            else_if_tkn: n.else_if_tkn,
            open_parenthesis_tkn: n.open_parenthesis_tkn,
            cond: child(arena, &n.cond),
            close_parenthesis_tkn: n.close_parenthesis_tkn,
            colon_tkn: n.colon_tkn,
            stmt: child(arena, &n.stmt),
            ..Default::default()
        }
        .node(arena),
        Node::StmtExpression(n) => StmtExpression {
            position: n.position,
            expr: child(arena, &n.expr),
            semi_colon_tkn: n.semi_colon_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtFinally(n) => StmtFinally {
            position: n.position,
            finally_tkn: n.finally_tkn,
            open_curly_bracket_tkn: n.open_curly_bracket_tkn,
            stmts: list(arena, &n.stmts),
            close_curly_bracket_tkn: n.close_curly_bracket_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtFor(n) => StmtFor {
            position: n.position,
            for_tkn: n.for_tkn,
            open_parenthesis_tkn: n.open_parenthesis_tkn,
            init: list(arena, &n.init),
            init_separator_tkns: tokens(arena, &n.init_separator_tkns),
            init_semi_colon_tkn: n.init_semi_colon_tkn,
            cond: list(arena, &n.cond),
            cond_separator_tkns: tokens(arena, &n.cond_separator_tkns),
            cond_semi_colon_tkn: n.cond_semi_colon_tkn,
            r#loop: list(arena, &n.r#loop),
            loop_separator_tkns: tokens(arena, &n.loop_separator_tkns),
            close_parenthesis_tkn: n.close_parenthesis_tkn,
            colon_tkn: n.colon_tkn,
            stmt: child(arena, &n.stmt),
            end_for_tkn: n.end_for_tkn,
            semi_colon_tkn: n.semi_colon_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtForeach(n) => StmtForeach {
            position: n.position,
            foreach_tkn: n.foreach_tkn,
            open_parenthesis_tkn: n.open_parenthesis_tkn,
            expr: child(arena, &n.expr),
            as_tkn: n.as_tkn,
            key: child(arena, &n.key),
            double_arrow_tkn: n.double_arrow_tkn,
            ampersand_tkn: n.ampersand_tkn,
            var: child(arena, &n.var),
            close_parenthesis_tkn: n.close_parenthesis_tkn,
            colon_tkn: n.colon_tkn,
            stmt: child(arena, &n.stmt),
            end_foreach_tkn: n.end_foreach_tkn,
            semi_colon_tkn: n.semi_colon_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtFunction(n) => StmtFunction {
            position: n.position,
            attr_groups: list(arena, &n.attr_groups),
            function_tkn: n.function_tkn,
            ampersand_tkn: n.ampersand_tkn,
            name: child(arena, &n.name),
            open_parenthesis_tkn: n.open_parenthesis_tkn,
            params: list(arena, &n.params),
            separator_tkns: tokens(arena, &n.separator_tkns),
            close_parenthesis_tkn: n.close_parenthesis_tkn,
            colon_tkn: n.colon_tkn,
            return_type: child(arena, &n.return_type),
            open_curly_bracket_tkn: n.open_curly_bracket_tkn,
            stmts: list(arena, &n.stmts),
            close_curly_bracket_tkn: n.close_curly_bracket_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtGlobal(n) => StmtGlobal {
            position: n.position,
            global_tkn: n.global_tkn,
            vars: list(arena, &n.vars),
            separator_tkns: tokens(arena, &n.separator_tkns),
            semi_colon_tkn: n.semi_colon_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtGoto(n) => StmtGoto {
            position: n.position,
            goto_tkn: n.goto_tkn,
            label: child(arena, &n.label),
            semi_colon_tkn: n.semi_colon_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtHaltCompiler(n) => StmtHaltCompiler {
            position: n.position,
            halt_compiler_tkn: n.halt_compiler_tkn,
            open_parenthesis_tkn: n.open_parenthesis_tkn,
            close_parenthesis_tkn: n.close_parenthesis_tkn,
            semi_colon_tkn: n.semi_colon_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtIf(n) => StmtIf {
            position: n.position,
            if_tkn: n.if_tkn,
            open_parenthesis_tkn: n.open_parenthesis_tkn,
            cond: child(arena, &n.cond),
            close_parenthesis_tkn: n.close_parenthesis_tkn,
            colon_tkn: n.colon_tkn,
            stmt: child(arena, &n.stmt),
            else_if: list(arena, &n.else_if),
            r#else: child(arena, &n.r#else),
            end_if_tkn: n.end_if_tkn,
            semi_colon_tkn: n.semi_colon_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtInlineHtml(n) => StmtInlineHtml {
            position: n.position,
            inline_html_tkn: n.inline_html_tkn,
            value: n.value,
            ..Default::default()
        }
        .node(arena),
        Node::StmtEnum(n) => StmtEnum {
            position: n.position,
            attr_groups: list(arena, &n.attr_groups),
            enum_tkn: n.enum_tkn,
            name: child(arena, &n.name),
            colon_tkn: n.colon_tkn,
            r#type: child(arena, &n.r#type),
            implements_tkn: n.implements_tkn,
            implements: list(arena, &n.implements),
            implements_separator_tkns: tokens(arena, &n.implements_separator_tkns),
            open_curly_bracket_tkn: n.open_curly_bracket_tkn,
            stmts: list(arena, &n.stmts),
            close_curly_bracket_tkn: n.close_curly_bracket_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtEnumCase(n) => StmtEnumCase {
            position: n.position,
            attr_groups: list(arena, &n.attr_groups),
            case_tkn: n.case_tkn,
            name: child(arena, &n.name),
            equal_tkn: n.equal_tkn,
            expr: child(arena, &n.expr),
            semi_colon_tkn: n.semi_colon_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtInterface(n) => StmtInterface {
            position: n.position,
            attr_groups: list(arena, &n.attr_groups),
            interface_tkn: n.interface_tkn,
            name: child(arena, &n.name),
            extends_tkn: n.extends_tkn,
            extends: list(arena, &n.extends),
            extends_separator_tkns: tokens(arena, &n.extends_separator_tkns),
            open_curly_bracket_tkn: n.open_curly_bracket_tkn,
            stmts: list(arena, &n.stmts),
            close_curly_bracket_tkn: n.close_curly_bracket_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtLabel(n) => StmtLabel {
            position: n.position,
            name: child(arena, &n.name),
            colon_tkn: n.colon_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtNamespace(n) => StmtNamespace {
            position: n.position,
            ns_tkn: n.ns_tkn,
            name: child(arena, &n.name),
            open_curly_bracket_tkn: n.open_curly_bracket_tkn,
            stmts: list(arena, &n.stmts),
            close_curly_bracket_tkn: n.close_curly_bracket_tkn,
            semi_colon_tkn: n.semi_colon_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtNop(n) => StmtNop {
            position: n.position,
            semi_colon_tkn: n.semi_colon_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtProperty(n) => StmtProperty {
            position: n.position,
            var: child(arena, &n.var),
            equal_tkn: n.equal_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::StmtPropertyList(n) => StmtPropertyList {
            position: n.position,
            attr_groups: list(arena, &n.attr_groups),
            modifiers: list(arena, &n.modifiers),
            r#type: child(arena, &n.r#type),
            props: list(arena, &n.props),
            separator_tkns: tokens(arena, &n.separator_tkns),
            semi_colon_tkn: n.semi_colon_tkn,
            open_curly_bracket_tkn: n.open_curly_bracket_tkn,
            hooks: list(arena, &n.hooks),
            close_curly_bracket_tkn: n.close_curly_bracket_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtReturn(n) => StmtReturn {
            position: n.position,
            return_tkn: n.return_tkn,
            expr: child(arena, &n.expr),
            semi_colon_tkn: n.semi_colon_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtStatic(n) => StmtStatic {
            position: n.position,
            static_tkn: n.static_tkn,
            vars: list(arena, &n.vars),
            separator_tkns: tokens(arena, &n.separator_tkns),
            semi_colon_tkn: n.semi_colon_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtStaticVar(n) => StmtStaticVar {
            position: n.position,
            var: child(arena, &n.var),
            equal_tkn: n.equal_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::StmtStmtList(n) => StmtStmtList {
            position: n.position,
            open_curly_bracket_tkn: n.open_curly_bracket_tkn,
            stmts: list(arena, &n.stmts),
            close_curly_bracket_tkn: n.close_curly_bracket_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtSwitch(n) => StmtSwitch {
            position: n.position,
            switch_tkn: n.switch_tkn,
            open_parenthesis_tkn: n.open_parenthesis_tkn,
            cond: child(arena, &n.cond),
            close_parenthesis_tkn: n.close_parenthesis_tkn,
            colon_tkn: n.colon_tkn,
            open_curly_bracket_tkn: n.open_curly_bracket_tkn,
            case_separator_tkn: n.case_separator_tkn,
            cases: list(arena, &n.cases),
            close_curly_bracket_tkn: n.close_curly_bracket_tkn,
            end_switch_tkn: n.end_switch_tkn,
            semi_colon_tkn: n.semi_colon_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtThrow(n) => StmtThrow {
            position: n.position,
            throw_tkn: n.throw_tkn,
            expr: child(arena, &n.expr),
            semi_colon_tkn: n.semi_colon_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtTrait(n) => StmtTrait {
            position: n.position,
            attr_groups: list(arena, &n.attr_groups),
            trait_tkn: n.trait_tkn,
            name: child(arena, &n.name),
            open_curly_bracket_tkn: n.open_curly_bracket_tkn,
            stmts: list(arena, &n.stmts),
            close_curly_bracket_tkn: n.close_curly_bracket_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtTraitUse(n) => StmtTraitUse {
            position: n.position,
            use_tkn: n.use_tkn,
            traits: list(arena, &n.traits),
            separator_tkns: tokens(arena, &n.separator_tkns),
            open_curly_bracket_tkn: n.open_curly_bracket_tkn,
            adaptations: list(arena, &n.adaptations),
            close_curly_bracket_tkn: n.close_curly_bracket_tkn,
            semi_colon_tkn: n.semi_colon_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtTraitUseAlias(n) => StmtTraitUseAlias {
            position: n.position,
            r#trait: child(arena, &n.r#trait),
            double_colon_tkn: n.double_colon_tkn,
            method: child(arena, &n.method),
            as_tkn: n.as_tkn,
            modifier: child(arena, &n.modifier),
            alias: child(arena, &n.alias),
            semi_colon_tkn: n.semi_colon_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtTraitUsePrecedence(n) => StmtTraitUsePrecedence {
            position: n.position,
            r#trait: child(arena, &n.r#trait),
            double_colon_tkn: n.double_colon_tkn,
            method: child(arena, &n.method),
            insteadof_tkn: n.insteadof_tkn,
            insteadof: list(arena, &n.insteadof),
            separator_tkns: tokens(arena, &n.separator_tkns),
            semi_colon_tkn: n.semi_colon_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtTry(n) => StmtTry {
            position: n.position,
            try_tkn: n.try_tkn,
            open_curly_bracket_tkn: n.open_curly_bracket_tkn,
            stmts: list(arena, &n.stmts),
            close_curly_bracket_tkn: n.close_curly_bracket_tkn,
            catches: list(arena, &n.catches),
            finally: child(arena, &n.finally),
            ..Default::default()
        }
        .node(arena),
        Node::StmtUnset(n) => StmtUnset {
            position: n.position,
            unset_tkn: n.unset_tkn,
            open_parenthesis_tkn: n.open_parenthesis_tkn,
            vars: list(arena, &n.vars),
            separator_tkns: tokens(arena, &n.separator_tkns),
            close_parenthesis_tkn: n.close_parenthesis_tkn,
            semi_colon_tkn: n.semi_colon_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtUseList(n) => StmtUseList {
            position: n.position,
            use_tkn: n.use_tkn,
            r#type: child(arena, &n.r#type),
            uses: list(arena, &n.uses),
            separator_tkns: tokens(arena, &n.separator_tkns),
            semi_colon_tkn: n.semi_colon_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtGroupUseList(n) => StmtGroupUseList {
            position: n.position,
            use_tkn: n.use_tkn,
            r#type: child(arena, &n.r#type),
            leading_ns_separator_tkn: n.leading_ns_separator_tkn,
            prefix: child(arena, &n.prefix),
            ns_separator_tkn: n.ns_separator_tkn,
            open_curly_bracket_tkn: n.open_curly_bracket_tkn,
            uses: list(arena, &n.uses),
            separator_tkns: tokens(arena, &n.separator_tkns),
            close_curly_bracket_tkn: n.close_curly_bracket_tkn,
            semi_colon_tkn: n.semi_colon_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::StmtUse(n) => StmtUse {
            position: n.position,
            r#type: child(arena, &n.r#type),
            ns_separator_tkn: n.ns_separator_tkn,
            r#use: child(arena, &n.r#use),
            as_tkn: n.as_tkn,
            alias: child(arena, &n.alias),
            ..Default::default()
        }
        .node(arena),
        Node::StmtWhile(n) => StmtWhile {
            position: n.position,
            while_tkn: n.while_tkn,
            open_parenthesis_tkn: n.open_parenthesis_tkn,
            cond: child(arena, &n.cond),
            close_parenthesis_tkn: n.close_parenthesis_tkn,
            colon_tkn: n.colon_tkn,
            stmt: child(arena, &n.stmt),
            end_while_tkn: n.end_while_tkn,
            semi_colon_tkn: n.semi_colon_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::ExprArray(n) => ExprArray {
            position: n.position,
            array_tkn: n.array_tkn,
            open_bracket_tkn: n.open_bracket_tkn,
            items: list(arena, &n.items),
            separator_tkns: tokens(arena, &n.separator_tkns),
            close_bracket_tkn: n.close_bracket_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::ExprArrayDimFetch(n) => ExprArrayDimFetch {
            position: n.position,
            var: child(arena, &n.var),
            open_bracket_tkn: n.open_bracket_tkn,
            dim: child(arena, &n.dim),
            close_bracket_tkn: n.close_bracket_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::ExprArrayItem(n) => ExprArrayItem {
            position: n.position,
            ellipsis_tkn: n.ellipsis_tkn,
            key: child(arena, &n.key),
            double_arrow_tkn: n.double_arrow_tkn,
            ampersand_tkn: n.ampersand_tkn,
            val: child(arena, &n.val),
            ..Default::default()
        }
        .node(arena),
        Node::ExprArrowFunction(n) => ExprArrowFunction {
            position: n.position,
            attr_groups: list(arena, &n.attr_groups),
            static_tkn: n.static_tkn,
            fn_tkn: n.fn_tkn,
            ampersand_tkn: n.ampersand_tkn,
            open_parenthesis_tkn: n.open_parenthesis_tkn,
            params: list(arena, &n.params),
            separator_tkns: tokens(arena, &n.separator_tkns),
            close_parenthesis_tkn: n.close_parenthesis_tkn,
            colon_tkn: n.colon_tkn,
            return_type: child(arena, &n.return_type),
            double_arrow_tkn: n.double_arrow_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBrackets(n) => ExprBrackets {
            position: n.position,
            open_parenthesis_tkn: n.open_parenthesis_tkn,
            expr: child(arena, &n.expr),
            close_parenthesis_tkn: n.close_parenthesis_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::ExprBitwiseNot(n) => ExprBitwiseNot {
            position: n.position,
            tilda_tkn: n.tilda_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBooleanNot(n) => ExprBooleanNot {
            position: n.position,
            exclamation_tkn: n.exclamation_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprClassConstFetch(n) => ExprClassConstFetch {
            position: n.position,
            class: child(arena, &n.class),
            double_colon_tkn: n.double_colon_tkn,
            open_curly_bracket_tkn: n.open_curly_bracket_tkn,
            r#const: child(arena, &n.r#const),
            close_curly_bracket_tkn: n.close_curly_bracket_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::ExprClone(n) => ExprClone {
            position: n.position,
            clone_tkn: n.clone_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprThrow(n) => ExprThrow {
            position: n.position,
            throw_tkn: n.throw_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprClosure(n) => ExprClosure {
            position: n.position,
            attr_groups: list(arena, &n.attr_groups),
            static_tkn: n.static_tkn,
            function_tkn: n.function_tkn,
            ampersand_tkn: n.ampersand_tkn,
            open_parenthesis_tkn: n.open_parenthesis_tkn,
            params: list(arena, &n.params),
            separator_tkns: tokens(arena, &n.separator_tkns),
            close_parenthesis_tkn: n.close_parenthesis_tkn,
            use_tkn: n.use_tkn,
            use_open_parenthesis_tkn: n.use_open_parenthesis_tkn,
            uses: list(arena, &n.uses),
            use_separator_tkns: tokens(arena, &n.use_separator_tkns),
            use_close_parenthesis_tkn: n.use_close_parenthesis_tkn,
            colon_tkn: n.colon_tkn,
            return_type: child(arena, &n.return_type),
            open_curly_bracket_tkn: n.open_curly_bracket_tkn,
            stmts: list(arena, &n.stmts),
            close_curly_bracket_tkn: n.close_curly_bracket_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::ExprClosureUse(n) => ExprClosureUse {
            position: n.position,
            ampersand_tkn: n.ampersand_tkn,
            var: child(arena, &n.var),
            ..Default::default()
        }
        .node(arena),
        Node::ExprConstFetch(n) => ExprConstFetch {
            position: n.position,
            r#const: child(arena, &n.r#const),
            ..Default::default()
        }
        .node(arena),
        Node::ExprEmpty(n) => ExprEmpty {
            position: n.position,
            empty_tkn: n.empty_tkn,
            open_parenthesis_tkn: n.open_parenthesis_tkn,
            expr: child(arena, &n.expr),
            close_parenthesis_tkn: n.close_parenthesis_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::ExprErrorSuppress(n) => ExprErrorSuppress {
            position: n.position,
            at_tkn: n.at_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprEval(n) => ExprEval {
            position: n.position,
            eval_tkn: n.eval_tkn,
            open_parenthesis_tkn: n.open_parenthesis_tkn,
            expr: child(arena, &n.expr),
            close_parenthesis_tkn: n.close_parenthesis_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::ExprExit(n) => ExprExit {
            position: n.position,
            exit_tkn: n.exit_tkn,
            open_parenthesis_tkn: n.open_parenthesis_tkn,
            expr: child(arena, &n.expr),
            close_parenthesis_tkn: n.close_parenthesis_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::ExprFunctionCall(n) => ExprFunctionCall {
            position: n.position,
            function: child(arena, &n.function),
            open_parenthesis_tkn: n.open_parenthesis_tkn,
            args: list(arena, &n.args),
            separator_tkns: tokens(arena, &n.separator_tkns),
            close_parenthesis_tkn: n.close_parenthesis_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::ExprInclude(n) => ExprInclude {
            position: n.position,
            include_tkn: n.include_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprIncludeOnce(n) => ExprIncludeOnce {
            position: n.position,
            include_once_tkn: n.include_once_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprInstanceOf(n) => ExprInstanceOf {
            position: n.position,
            expr: child(arena, &n.expr),
            instance_of_tkn: n.instance_of_tkn,
            class: child(arena, &n.class),
            ..Default::default()
        }
        .node(arena),
        Node::ExprIsset(n) => ExprIsset {
            position: n.position,
            isset_tkn: n.isset_tkn,
            open_parenthesis_tkn: n.open_parenthesis_tkn,
            vars: list(arena, &n.vars),
            separator_tkns: tokens(arena, &n.separator_tkns),
            close_parenthesis_tkn: n.close_parenthesis_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::ExprList(n) => ExprList {
            position: n.position,
            list_tkn: n.list_tkn,
            open_bracket_tkn: n.open_bracket_tkn,
            items: list(arena, &n.items),
            separator_tkns: tokens(arena, &n.separator_tkns),
            close_bracket_tkn: n.close_bracket_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::ExprMethodCall(n) => ExprMethodCall {
            position: n.position,
            var: child(arena, &n.var),
            object_operator_tkn: n.object_operator_tkn,
            open_curly_bracket_tkn: n.open_curly_bracket_tkn,
            method: child(arena, &n.method),
            close_curly_bracket_tkn: n.close_curly_bracket_tkn,
            open_parenthesis_tkn: n.open_parenthesis_tkn,
            args: list(arena, &n.args),
            separator_tkns: tokens(arena, &n.separator_tkns),
            close_parenthesis_tkn: n.close_parenthesis_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::ExprNullsafeMethodCall(n) => ExprNullsafeMethodCall {
            position: n.position,
            var: child(arena, &n.var),
            object_operator_tkn: n.object_operator_tkn,
            open_curly_bracket_tkn: n.open_curly_bracket_tkn,
            method: child(arena, &n.method),
            close_curly_bracket_tkn: n.close_curly_bracket_tkn,
            open_parenthesis_tkn: n.open_parenthesis_tkn,
            args: list(arena, &n.args),
            separator_tkns: tokens(arena, &n.separator_tkns),
            close_parenthesis_tkn: n.close_parenthesis_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::ExprNullsafePropertyFetch(n) => ExprNullsafePropertyFetch {
            position: n.position,
            var: child(arena, &n.var),
            object_operator_tkn: n.object_operator_tkn,
            open_curly_bracket_tkn: n.open_curly_bracket_tkn,
            prop: child(arena, &n.prop),
            close_curly_bracket_tkn: n.close_curly_bracket_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::ExprNew(n) => ExprNew {
            position: n.position,
            new_tkn: n.new_tkn,
            class: child(arena, &n.class),
            open_parenthesis_tkn: n.open_parenthesis_tkn,
            args: list(arena, &n.args),
            separator_tkns: tokens(arena, &n.separator_tkns),
            close_parenthesis_tkn: n.close_parenthesis_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::ExprPostDec(n) => ExprPostDec {
            position: n.position,
            var: child(arena, &n.var),
            dec_tkn: n.dec_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::ExprPostInc(n) => ExprPostInc {
            position: n.position,
            var: child(arena, &n.var),
            inc_tkn: n.inc_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::ExprPreDec(n) => ExprPreDec {
            position: n.position,
            dec_tkn: n.dec_tkn,
            var: child(arena, &n.var),
            ..Default::default()
        }
        .node(arena),
        Node::ExprPreInc(n) => ExprPreInc {
            position: n.position,
            inc_tkn: n.inc_tkn,
            var: child(arena, &n.var),
            ..Default::default()
        }
        .node(arena),
        Node::ExprPrint(n) => ExprPrint {
            position: n.position,
            print_tkn: n.print_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprPropertyFetch(n) => ExprPropertyFetch {
            position: n.position,
            var: child(arena, &n.var),
            object_operator_tkn: n.object_operator_tkn,
            open_curly_bracket_tkn: n.open_curly_bracket_tkn,
            prop: child(arena, &n.prop),
            close_curly_bracket_tkn: n.close_curly_bracket_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::ExprRequire(n) => ExprRequire {
            position: n.position,
            require_tkn: n.require_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprRequireOnce(n) => ExprRequireOnce {
            position: n.position,
            require_once_tkn: n.require_once_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprShellExec(n) => ExprShellExec {
            position: n.position,
            open_backtick_tkn: n.open_backtick_tkn,
            parts: list(arena, &n.parts),
            close_backtick_tkn: n.close_backtick_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::ExprStaticCall(n) => ExprStaticCall {
            position: n.position,
            class: child(arena, &n.class),
            double_colon_tkn: n.double_colon_tkn,
            open_curly_bracket_tkn: n.open_curly_bracket_tkn,
            call: child(arena, &n.call),
            close_curly_bracket_tkn: n.close_curly_bracket_tkn,
            open_parenthesis_tkn: n.open_parenthesis_tkn,
            args: list(arena, &n.args),
            separator_tkns: tokens(arena, &n.separator_tkns),
            close_parenthesis_tkn: n.close_parenthesis_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::ExprStaticPropertyFetch(n) => ExprStaticPropertyFetch {
            position: n.position,
            class: child(arena, &n.class),
            double_colon_tkn: n.double_colon_tkn,
            prop: child(arena, &n.prop),
            ..Default::default()
        }
        .node(arena),
        Node::ExprTernary(n) => ExprTernary {
            position: n.position,
            cond: child(arena, &n.cond),
            question_tkn: n.question_tkn,
            if_true: child(arena, &n.if_true),
            colon_tkn: n.colon_tkn,
            if_false: child(arena, &n.if_false),
            ..Default::default()
        }
        .node(arena),
        Node::ExprMatch(n) => ExprMatch {
            position: n.position,
            match_tkn: n.match_tkn,
            open_parenthesis_tkn: n.open_parenthesis_tkn,
            expr: child(arena, &n.expr),
            close_parenthesis_tkn: n.close_parenthesis_tkn,
            open_curly_bracket_tkn: n.open_curly_bracket_tkn,
            arms: list(arena, &n.arms),
            separator_tkns: tokens(arena, &n.separator_tkns),
            close_curly_bracket_tkn: n.close_curly_bracket_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::MatchArm(n) => MatchArm {
            position: n.position,
            default_tkn: n.default_tkn,
            exprs: list(arena, &n.exprs),
            separator_tkns: tokens(arena, &n.separator_tkns),
            double_arrow_tkn: n.double_arrow_tkn,
            return_expr: child(arena, &n.return_expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprUnaryMinus(n) => ExprUnaryMinus {
            position: n.position,
            minus_tkn: n.minus_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprUnaryPlus(n) => ExprUnaryPlus {
            position: n.position,
            plus_tkn: n.plus_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprVariable(n) => ExprVariable {
            position: n.position,
            dollar_tkn: n.dollar_tkn,
            open_curly_bracket_tkn: n.open_curly_bracket_tkn,
            name: child(arena, &n.name),
            close_curly_bracket_tkn: n.close_curly_bracket_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::ExprYield(n) => ExprYield {
            position: n.position,
            yield_tkn: n.yield_tkn,
            key: child(arena, &n.key),
            double_arrow_tkn: n.double_arrow_tkn,
            val: child(arena, &n.val),
            ..Default::default()
        }
        .node(arena),
        Node::ExprYieldFrom(n) => ExprYieldFrom {
            position: n.position,
            yield_from_tkn: n.yield_from_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprAssign(n) => ExprAssign {
            position: n.position,
            var: child(arena, &n.var),
            equal_tkn: n.equal_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprAssignReference(n) => ExprAssignReference {
            position: n.position,
            var: child(arena, &n.var),
            equal_tkn: n.equal_tkn,
            ampersand_tkn: n.ampersand_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprAssignBitwiseAnd(n) => ExprAssignBitwiseAnd {
            position: n.position,
            var: child(arena, &n.var),
            equal_tkn: n.equal_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprAssignBitwiseOr(n) => ExprAssignBitwiseOr {
            position: n.position,
            var: child(arena, &n.var),
            equal_tkn: n.equal_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprAssignBitwiseXor(n) => ExprAssignBitwiseXor {
            position: n.position,
            var: child(arena, &n.var),
            equal_tkn: n.equal_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprAssignCoalesce(n) => ExprAssignCoalesce {
            position: n.position,
            var: child(arena, &n.var),
            equal_tkn: n.equal_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprAssignConcat(n) => ExprAssignConcat {
            position: n.position,
            var: child(arena, &n.var),
            equal_tkn: n.equal_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprAssignDiv(n) => ExprAssignDiv {
            position: n.position,
            var: child(arena, &n.var),
            equal_tkn: n.equal_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprAssignMinus(n) => ExprAssignMinus {
            position: n.position,
            var: child(arena, &n.var),
            equal_tkn: n.equal_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprAssignMod(n) => ExprAssignMod {
            position: n.position,
            var: child(arena, &n.var),
            equal_tkn: n.equal_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprAssignMul(n) => ExprAssignMul {
            position: n.position,
            var: child(arena, &n.var),
            equal_tkn: n.equal_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprAssignPlus(n) => ExprAssignPlus {
            position: n.position,
            var: child(arena, &n.var),
            equal_tkn: n.equal_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprAssignPow(n) => ExprAssignPow {
            position: n.position,
            var: child(arena, &n.var),
            equal_tkn: n.equal_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprAssignShiftLeft(n) => ExprAssignShiftLeft {
            position: n.position,
            var: child(arena, &n.var),
            equal_tkn: n.equal_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprAssignShiftRight(n) => ExprAssignShiftRight {
            position: n.position,
            var: child(arena, &n.var),
            equal_tkn: n.equal_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryBitwiseAnd(n) => ExprBinaryBitwiseAnd {
            position: n.position,
            left: child(arena, &n.left),
            op_tkn: n.op_tkn,
            right: child(arena, &n.right),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryBitwiseOr(n) => ExprBinaryBitwiseOr {
            position: n.position,
            left: child(arena, &n.left),
            op_tkn: n.op_tkn,
            right: child(arena, &n.right),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryBitwiseXor(n) => ExprBinaryBitwiseXor {
            position: n.position,
            left: child(arena, &n.left),
            op_tkn: n.op_tkn,
            right: child(arena, &n.right),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryBooleanAnd(n) => ExprBinaryBooleanAnd {
            position: n.position,
            left: child(arena, &n.left),
            op_tkn: n.op_tkn,
            right: child(arena, &n.right),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryBooleanOr(n) => ExprBinaryBooleanOr {
            position: n.position,
            left: child(arena, &n.left),
            op_tkn: n.op_tkn,
            right: child(arena, &n.right),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryCoalesce(n) => ExprBinaryCoalesce {
            position: n.position,
            left: child(arena, &n.left),
            op_tkn: n.op_tkn,
            right: child(arena, &n.right),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryPipe(n) => ExprBinaryPipe {
            position: n.position,
            left: child(arena, &n.left),
            op_tkn: n.op_tkn,
            right: child(arena, &n.right),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryConcat(n) => ExprBinaryConcat {
            position: n.position,
            left: child(arena, &n.left),
            op_tkn: n.op_tkn,
            right: child(arena, &n.right),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryDiv(n) => ExprBinaryDiv {
            position: n.position,
            left: child(arena, &n.left),
            op_tkn: n.op_tkn,
            right: child(arena, &n.right),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryEqual(n) => ExprBinaryEqual {
            position: n.position,
            left: child(arena, &n.left),
            op_tkn: n.op_tkn,
            right: child(arena, &n.right),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryGreater(n) => ExprBinaryGreater {
            position: n.position,
            left: child(arena, &n.left),
            op_tkn: n.op_tkn,
            right: child(arena, &n.right),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryGreaterOrEqual(n) => ExprBinaryGreaterOrEqual {
            position: n.position,
            left: child(arena, &n.left),
            op_tkn: n.op_tkn,
            right: child(arena, &n.right),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryIdentical(n) => ExprBinaryIdentical {
            position: n.position,
            left: child(arena, &n.left),
            op_tkn: n.op_tkn,
            right: child(arena, &n.right),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryLogicalAnd(n) => ExprBinaryLogicalAnd {
            position: n.position,
            left: child(arena, &n.left),
            op_tkn: n.op_tkn,
            right: child(arena, &n.right),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryLogicalOr(n) => ExprBinaryLogicalOr {
            position: n.position,
            left: child(arena, &n.left),
            op_tkn: n.op_tkn,
            right: child(arena, &n.right),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryLogicalXor(n) => ExprBinaryLogicalXor {
            position: n.position,
            left: child(arena, &n.left),
            op_tkn: n.op_tkn,
            right: child(arena, &n.right),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryMinus(n) => ExprBinaryMinus {
            position: n.position,
            left: child(arena, &n.left),
            op_tkn: n.op_tkn,
            right: child(arena, &n.right),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryMod(n) => ExprBinaryMod {
            position: n.position,
            left: child(arena, &n.left),
            op_tkn: n.op_tkn,
            right: child(arena, &n.right),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryMul(n) => ExprBinaryMul {
            position: n.position,
            left: child(arena, &n.left),
            op_tkn: n.op_tkn,
            right: child(arena, &n.right),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryNotEqual(n) => ExprBinaryNotEqual {
            position: n.position,
            left: child(arena, &n.left),
            op_tkn: n.op_tkn,
            right: child(arena, &n.right),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryNotIdentical(n) => ExprBinaryNotIdentical {
            position: n.position,
            left: child(arena, &n.left),
            op_tkn: n.op_tkn,
            right: child(arena, &n.right),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryPlus(n) => ExprBinaryPlus {
            position: n.position,
            left: child(arena, &n.left),
            op_tkn: n.op_tkn,
            right: child(arena, &n.right),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryPow(n) => ExprBinaryPow {
            position: n.position,
            left: child(arena, &n.left),
            op_tkn: n.op_tkn,
            right: child(arena, &n.right),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryShiftLeft(n) => ExprBinaryShiftLeft {
            position: n.position,
            left: child(arena, &n.left),
            op_tkn: n.op_tkn,
            right: child(arena, &n.right),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryShiftRight(n) => ExprBinaryShiftRight {
            position: n.position,
            left: child(arena, &n.left),
            op_tkn: n.op_tkn,
            right: child(arena, &n.right),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinarySmaller(n) => ExprBinarySmaller {
            position: n.position,
            left: child(arena, &n.left),
            op_tkn: n.op_tkn,
            right: child(arena, &n.right),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinarySmallerOrEqual(n) => ExprBinarySmallerOrEqual {
            position: n.position,
            left: child(arena, &n.left),
            op_tkn: n.op_tkn,
            right: child(arena, &n.right),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinarySpaceship(n) => ExprBinarySpaceship {
            position: n.position,
            left: child(arena, &n.left),
            op_tkn: n.op_tkn,
            right: child(arena, &n.right),
            ..Default::default()
        }
        .node(arena),
        Node::ExprCastArray(n) => ExprCastArray {
            position: n.position,
            cast_tkn: n.cast_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprCastBool(n) => ExprCastBool {
            position: n.position,
            cast_tkn: n.cast_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprCastDouble(n) => ExprCastDouble {
            position: n.position,
            cast_tkn: n.cast_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprCastInt(n) => ExprCastInt {
            position: n.position,
            cast_tkn: n.cast_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprCastObject(n) => ExprCastObject {
            position: n.position,
            cast_tkn: n.cast_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprCastString(n) => ExprCastString {
            position: n.position,
            cast_tkn: n.cast_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprCastUnset(n) => ExprCastUnset {
            position: n.position,
            cast_tkn: n.cast_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ExprCastVoid(n) => ExprCastVoid {
            position: n.position,
            cast_tkn: n.cast_tkn,
            expr: child(arena, &n.expr),
            ..Default::default()
        }
        .node(arena),
        Node::ScalarDnumber(n) => ScalarDnumber {
            position: n.position,
            number_tkn: n.number_tkn,
            value: n.value,
            ..Default::default()
        }
        .node(arena),
        Node::ScalarEncapsed(n) => ScalarEncapsed {
            position: n.position,
            open_quote_tkn: n.open_quote_tkn,
            parts: list(arena, &n.parts),
            close_quote_tkn: n.close_quote_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::ScalarEncapsedStringPart(n) => ScalarEncapsedStringPart {
            position: n.position,
            encapsed_str_tkn: n.encapsed_str_tkn,
            value: n.value,
            ..Default::default()
        }
        .node(arena),
        Node::ScalarEncapsedStringVar(n) => ScalarEncapsedStringVar {
            position: n.position,
            dollar_open_curly_bracket_tkn: n.dollar_open_curly_bracket_tkn,
            name: child(arena, &n.name),
            open_square_bracket_tkn: n.open_square_bracket_tkn,
            dim: child(arena, &n.dim),
            close_square_bracket_tkn: n.close_square_bracket_tkn,
            close_curly_bracket_tkn: n.close_curly_bracket_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::ScalarEncapsedStringBrackets(n) => ScalarEncapsedStringBrackets {
            position: n.position,
            open_curly_bracket_tkn: n.open_curly_bracket_tkn,
            var: child(arena, &n.var),
            close_curly_bracket_tkn: n.close_curly_bracket_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::ScalarHeredoc(n) => ScalarHeredoc {
            position: n.position,
            open_heredoc_tkn: n.open_heredoc_tkn,
            parts: list(arena, &n.parts),
            close_heredoc_tkn: n.close_heredoc_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::ScalarLnumber(n) => ScalarLnumber {
            position: n.position,
            number_tkn: n.number_tkn,
            value: n.value,
            ..Default::default()
        }
        .node(arena),
        Node::ScalarMagicConstant(n) => ScalarMagicConstant {
            position: n.position,
            magic_const_tkn: n.magic_const_tkn,
            value: n.value,
            ..Default::default()
        }
        .node(arena),
        Node::ScalarString(n) => ScalarString {
            position: n.position,
            minus_tkn: n.minus_tkn,
            string_tkn: n.string_tkn,
            value: n.value,
            ..Default::default()
        }
        .node(arena),
        Node::Name(n) => Name {
            position: n.position,
            parts: list(arena, &n.parts),
            separator_tkns: tokens(arena, &n.separator_tkns),
            ..Default::default()
        }
        .node(arena),
        Node::NameFullyQualified(n) => NameFullyQualified {
            position: n.position,
            ns_separator_tkn: n.ns_separator_tkn,
            parts: list(arena, &n.parts),
            separator_tkns: tokens(arena, &n.separator_tkns),
            ..Default::default()
        }
        .node(arena),
        Node::NameRelative(n) => NameRelative {
            position: n.position,
            ns_tkn: n.ns_tkn,
            ns_separator_tkn: n.ns_separator_tkn,
            parts: list(arena, &n.parts),
            separator_tkns: tokens(arena, &n.separator_tkns),
            ..Default::default()
        }
        .node(arena),
        Node::NamePart(n) => NamePart {
            position: n.position,
            string_tkn: n.string_tkn,
            value: n.value,
            ..Default::default()
        }
        .node(arena),
    }
}

fn child<'a>(arena: &'a Arena, node: &Option<Node<'a>>) -> Option<Node<'a>> {
    node.as_ref().map(|node| clone(arena, node))
}

fn list<'a>(arena: &'a Arena, nodes: &Option<Vec<'a, Node<'a>>>) -> Option<Vec<'a, Node<'a>>> {
    nodes
        .as_ref()
        .map(|nodes| Vec::from_iter_in(nodes.iter().map(|node| clone(arena, node)), arena))
}

fn tokens<'a>(arena: &'a Arena, tokens: &Option<Vec<'a, &'a Token<'a>>>) -> Option<Vec<'a, &'a Token<'a>>> {
    tokens
        .as_ref()
        .map(|tokens| Vec::from_iter_in(tokens.iter().copied(), arena))
}
