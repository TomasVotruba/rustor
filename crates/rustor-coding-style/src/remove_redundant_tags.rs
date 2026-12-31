//! Drops a method's, function's or closure's `@param` and `@return` docblock
//! lines that document nothing the native signature does not already say: a tag only
//! restating the declared type, a bare `@param $name`, a nameless `@param
//! <type>` restating a declared type, and a `@return` the native return type
//! makes pointless. A tag with a description stays. When pruning empties the
//! docblock, the whole comment goes.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Arena, Node};
use php_parser::token::Token;
use php_parser::visitor::leading::leading_token_mut as node_leading_token_mut;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope::has_final_modifier;
use rustor_base::rule::internal::docblock::{
    canonical_type, comment_index, function_leading_token_mut, is_empty, leading_token_mut, method_leading_token_mut,
    parse, parse_nameless_param_line, parse_param_line, parse_return_line, rector_remove_lines, remove_comment, tidy,
    type_to_string,
};
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::tokens::with_trivia;

/// Removes `@param` and `@return` tags the native signature makes redundant.
#[derive(Default)]
pub struct RemoveRedundantTags {
    class_registry: Option<Arc<Registry>>,
    tags: Tags,
}

/// Which tags the rule prunes.
#[derive(Default, Clone, Copy, PartialEq)]
enum Tags {
    #[default]
    All,
    Param,
    Return,
}

impl RemoveRedundantTags {
    pub fn new() -> Self {
        RemoveRedundantTags::default()
    }

    /// Sees the class hierarchy declared in other files, so a `@param
    /// Child|Base` over a native `Base` is known to say nothing more.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        RemoveRedundantTags {
            class_registry: Some(class_registry),
            tags: Tags::All,
        }
    }

    /// Prunes only `@param` tags, as Rector's RemoveUselessParamTagRector.
    pub fn param_only(mut self) -> Self {
        self.tags = Tags::Param;
        self
    }

    /// Prunes only `@return` tags, as Rector's RemoveUselessReturnTagRector.
    pub fn return_only(mut self) -> Self {
        self.tags = Tags::Return;
        self
    }
}

impl Rule for RemoveRedundantTags {
    fn name(&self) -> &'static str {
        match self.tags {
            Tags::All => "remove-redundant-tags",
            Tags::Param => "remove-useless-param-tag",
            Tags::Return => "remove-useless-return-tag",
        }
    }

    fn needles(&self) -> &'static [&'static str] {
        match self.tags {
            Tags::All => &[],
            Tags::Param => &["@param"],
            Tags::Return => &["@return"],
        }
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let final_class_methods = final_class_methods(root);
        let method_classes = method_classes(root);
        let local_registry;
        let class_registry = match &self.class_registry {
            Some(class_registry) => class_registry.as_ref(),
            None => {
                let mut registry = Registry::new();
                registry.collect(root);
                local_registry = registry;
                &local_registry
            }
        };
        let pruner = Pruner {
            imports: FileImports::collect(root),
            class_registry,
            params: self.tags != Tags::Return,
            returns: self.tags != Tags::Param,
            rector: self.tags != Tags::All,
        };
        let arena = context.arena;
        let mut changed = false;

        inspect_mut(root, &mut |node| {
            match node {
                Node::StmtClassMethod(method) => {
                    let address = &**method as *const _ as usize;
                    let mut signature = Signature::read(method.params.as_deref(), method.return_type.as_ref());
                    if pruner.rector {
                        signature.forget_class_named_types(method.params.as_deref(), context);
                    }
                    signature.self_class = method_classes.get(&address).map(|name| pruner.imports.resolve(name));
                    signature.in_final_class = final_class_methods.contains(&address);
                    if let Some(class) = &signature.self_class
                        && let Some(method_name) = identifier_name(method.name.as_ref())
                    {
                        signature.inherited_returns = pruner
                            .class_registry
                            .ancestor_doc_returns(class, method_name)
                            .into_iter()
                            .map(str::to_string)
                            .collect();
                    }
                    // reco leaves an attributed method alone, Rector reads its docblock
                    let carrier = match pruner.rector {
                        true => method_leading_token_mut(method),
                        false => leading_token_mut(method),
                    };
                    if let Some(carrier) = carrier {
                        changed |= pruner.prune(arena, carrier, &signature);
                    }
                }
                Node::StmtFunction(function) => {
                    let signature = Signature::read(function.params.as_deref(), function.return_type.as_ref());
                    if let Some(carrier) = function_leading_token_mut(function) {
                        changed |= pruner.prune(arena, carrier, &signature);
                    }
                }
                // reco and Rector leave closures alone
                _ if pruner.rector => {
                    if let Some(signature) = documented_closure(node)
                        && let Some(carrier) = node_leading_token_mut(node)
                    {
                        changed |= pruner.prune(arena, carrier, &signature);
                    }
                }
                _ => {}
            }
            true
        });
        changed
    }
}

/// The signature of the closure or arrow function a docblock ahead of the node
/// documents: the node itself, or the one it assigns, returns or holds under a key.
fn documented_closure(node: &Node<'_>) -> Option<Signature> {
    let closure = match node {
        Node::StmtExpression(statement) => match statement.expr.as_ref()? {
            Node::ExprAssign(assign) => assign.expr.as_ref()?,
            _ => return None,
        },
        Node::StmtReturn(statement) => statement.expr.as_ref()?,
        Node::ExprArrayItem(item) if item.key.is_some() => item.val.as_ref()?,
        _ => node,
    };
    match closure {
        Node::ExprClosure(closure) => Some(Signature::read(closure.params.as_deref(), closure.return_type.as_ref())),
        Node::ExprArrowFunction(function) => Some(Signature::read(
            function.params.as_deref(),
            function.return_type.as_ref(),
        )),
        _ => None,
    }
}

/// The addresses of the methods declared directly in a final class, where
/// `static` can only ever be the class itself.
fn final_class_methods(root: &Node<'_>) -> HashSet<usize> {
    let mut methods = HashSet::new();
    inspect(root, &mut |node| {
        if let Node::StmtClass(class) = node
            && has_final_modifier(class)
        {
            for statement in class.stmts.iter().flatten() {
                if let Node::StmtClassMethod(method) = statement {
                    methods.insert(&**method as *const _ as usize);
                }
            }
        }
        true
    });
    methods
}

/// The short name of the class declaring each method, by method address.
fn method_classes(root: &Node<'_>) -> HashMap<usize, String> {
    let mut classes = HashMap::new();
    inspect(root, &mut |node| {
        if let Node::StmtClass(class) = node
            && let Some(Node::Identifier(name)) = &class.name
        {
            for statement in class.stmts.iter().flatten() {
                if let Node::StmtClassMethod(method) = statement {
                    classes.insert(&**method as *const _ as usize, text(name.value).to_string());
                }
            }
        }
        true
    });
    classes
}

/// The native types of a signature, read before its docblock is rewritten.
struct Signature {
    /// Canonical declared type by parameter name, untyped parameters omitted.
    declared_types: HashMap<String, String>,
    /// Declared type as written by parameter name.
    native_spellings: HashMap<String, String>,
    /// Declared parameter types as written, in order.
    native_types: Vec<String>,
    native_return: Option<String>,
    /// Fully qualified name of the declaring class, which `self` and `static` name.
    self_class: Option<String>,
    in_final_class: bool,
    /// The `@return` types ancestors document for the method, which PHPStan
    /// inherits once the method's own tag goes.
    inherited_returns: Vec<String>,
}

impl Signature {
    fn read(params: Option<&[Node<'_>]>, return_type: Option<&Node<'_>>) -> Self {
        let mut signature = Signature {
            declared_types: HashMap::new(),
            native_spellings: HashMap::new(),
            native_types: Vec::new(),
            native_return: return_type.map(type_to_string),
            self_class: None,
            in_final_class: false,
            inherited_returns: Vec::new(),
        };
        for param in params.unwrap_or_default() {
            let Node::Parameter(parameter) = param else {
                continue;
            };
            let Some(param_type) = &parameter.r#type else {
                continue;
            };
            let native_type = type_to_string(param_type);
            signature.native_types.push(native_type.clone());
            let Some(name) = variable_name(parameter.var.as_ref()) else {
                continue;
            };
            signature
                .declared_types
                .insert(name.to_string(), canonical_type(&native_type));
            signature.native_spellings.insert(name.to_string(), native_type);
        }
        signature
    }

    /// Leaves out the parameter types Rector reads as `mixed`: their tags stay.
    fn forget_class_named_types(&mut self, params: Option<&[Node<'_>]>, context: &FileContext<'_>) {
        let mut index = 0;
        for param in params.unwrap_or_default() {
            let Node::Parameter(parameter) = param else {
                continue;
            };
            let Some(param_type) = &parameter.r#type else {
                continue;
            };
            if !context.is_class_named_type(param_type) {
                index += 1;
                continue;
            }
            self.native_types.remove(index);
            if let Some(name) = variable_name(parameter.var.as_ref()) {
                self.declared_types.remove(name);
                self.native_spellings.remove(name);
            }
        }
    }
}

struct Pruner<'r> {
    imports: FileImports,
    class_registry: &'r Registry,
    params: bool,
    returns: bool,
    /// Follows Rector rather than reco: resolves names, reads attributed
    /// methods and prints as Rector's format-preserving printer does.
    rector: bool,
}

impl Pruner<'_> {
    fn prune<'a>(&self, arena: &'a Arena, carrier: &mut &'a Token<'a>, signature: &Signature) -> bool {
        let Some(free_floating) = carrier.free_floating else {
            return false;
        };
        let Some(doc_index) = comment_index(free_floating) else {
            return false;
        };
        let mut new_value = String::from_utf8_lossy(free_floating[doc_index].bytes()).into_owned();
        let mut changed = false;

        // drop `@param`/`@return` lines that only restate a declared native type
        if self.params
            && !signature.declared_types.is_empty()
            && let Some(pruned) = self.prune_param_lines(&new_value, signature)
        {
            new_value = pruned;
            changed = true;
        }

        if self.returns
            && let Some(native_return) = &signature.native_return
            && !ancestor_documents_another_return(&new_value, signature)
            && let Some(pruned) = prune_return_lines(&new_value, native_return, &self.imports, &|doc| {
                !says_static_over_another(doc, native_return)
                    && !has_member(doc, "$this")
                    && !self.names_another_class(native_return, doc, signature)
                    && self.same_type(native_return, doc, signature)
                    || self.rector && replaces_scalar(native_return, doc, false)
            })
        {
            new_value = pruned;
            changed = true;
        }

        // drop `@param $name` lines that give neither a type nor a description
        if self.params
            && let Some(pruned) = prune_typeless_param_lines(&new_value)
        {
            new_value = pruned;
            changed = true;
        }

        // drop nameless `@param <type>` lines restating a declared native type
        if self.params
            && !signature.native_types.is_empty()
            && let Some(pruned) = prune_nameless_param_lines(
                &new_value,
                &signature.native_types,
                &self.imports,
                self.rector_registry(),
            )
        {
            new_value = pruned;
            changed = true;
        }

        if !changed {
            return false;
        }

        let original = String::from_utf8_lossy(free_floating[doc_index].bytes());
        let new_value =
            rector_remove_lines(&original, &removed_lines(&original, &new_value)).unwrap_or_else(|| tidy(&new_value));
        let trivia = if is_empty(&new_value) {
            remove_comment(free_floating, doc_index)
        } else {
            let mut trivia = free_floating.to_vec();
            let value: &'a str = arena.alloc_str(&new_value);
            trivia[doc_index].value = Some(value.as_bytes());
            trivia
        };
        let trivia: Option<&'a [Token<'a>]> = if trivia.is_empty() {
            None
        } else {
            Some(arena.alloc_slice_copy(&trivia))
        };
        *carrier = with_trivia(arena, carrier, trivia);
        true
    }

    /// The registry for Rector's name resolution, None for reco's rule.
    fn rector_registry(&self) -> Option<&Registry> {
        self.rector.then_some(self.class_registry)
    }

    /// Reads `@param string ...$values` as naming `$values` for Rector's rules,
    /// the native type of a variadic being the element type too.
    fn variadic_as_named(&self, text: &str) -> String {
        match self.rector {
            true => text.replace(" ...$", " $"),
            false => text.to_string(),
        }
    }

    /// Whether a documented type names what the native one does once names are
    /// resolved, as Rector compares them: `self`, `static` and the class name
    /// are the declaring class, a lone `$this` only matches the class name, and
    /// `static` matches `self` and the class name only in a final class.
    fn same_type(&self, native_spelling: &str, docblock_spelling: &str, signature: &Signature) -> bool {
        if !self.rector {
            return false;
        }
        let Some(self_class) = signature.self_class.as_deref() else {
            return self
                .imports
                .resolves_same(native_spelling, docblock_spelling, self.class_registry);
        };
        if docblock_spelling.trim() == "$this" {
            let native_spelling = native_spelling.trim();
            return is_plain_class_name(native_spelling)
                && self.imports.resolve(native_spelling).eq_ignore_ascii_case(self_class);
        }
        if !signature.in_final_class && has_member(docblock_spelling, "static") {
            return false;
        }
        self.imports.resolves_same(
            &as_class(native_spelling, self_class),
            &as_class(docblock_spelling, self_class),
            self.class_registry,
        )
    }

    /// Whether a return tag names a class the native type leaves out, as `Base|Child` over `Base` does: the
    /// subtype tells what comes back.
    fn names_another_class(&self, native_spelling: &str, docblock_spelling: &str, signature: &Signature) -> bool {
        let resolved = |spelling: &str| {
            let spelling = match signature.self_class.as_deref() {
                Some(self_class) => as_class(spelling, self_class),
                None => spelling.to_string(),
            };
            class_member_spellings(&spelling).map(|classes| self.imports.resolve_all(&classes))
        };
        match (resolved(native_spelling), resolved(docblock_spelling)) {
            (Some(native), Some(docblock)) => docblock.iter().any(|class| !native.contains(class)),
            _ => false,
        }
    }

    /// Removes `@param` lines whose type restates the declared type of the
    /// same-named parameter. A tag with a description stays.
    fn prune_param_lines(&self, comment: &str, signature: &Signature) -> Option<String> {
        let mut drop_names = self.redundant_param_names(comment, signature);
        if drop_names.is_empty() {
            return None;
        }
        let mut changed = false;
        let kept: Vec<&str> = comment
            .split('\n')
            .filter(|line| {
                if let Some(param) = parse_param_line(&self.variadic_as_named(line))
                    && drop_names.remove(&param.name)
                {
                    changed = true;
                    return false;
                }
                true
            })
            .collect();
        changed.then(|| kept.join("\n"))
    }

    /// The parameter names whose `@param` tag only restates the declared
    /// native type and carries no description.
    fn redundant_param_names(&self, comment: &str, signature: &Signature) -> HashSet<String> {
        let mut drop_names = HashSet::new();
        for param in parse(&self.variadic_as_named(comment)).params {
            if param.r#type.is_empty() || !param.description.is_empty() {
                continue;
            }
            let Some(declared_type) = signature.declared_types.get(&param.name) else {
                continue;
            };
            let native_spelling = signature
                .native_spellings
                .get(&param.name)
                .map(String::as_str)
                .unwrap_or_default();
            if *declared_type != canonical_type(&param.r#type) {
                if self.same_type(native_spelling, &param.r#type, signature)
                    || self.rector && replaces_scalar(native_spelling, &param.r#type, true)
                    || self
                        .imports
                        .collapses_to_class(&param.r#type, native_spelling, self.class_registry)
                {
                    drop_names.insert(param.name);
                }
                continue;
            }
            if self.imports.types_conflict(native_spelling, &param.r#type) {
                continue;
            }
            drop_names.insert(param.name);
        }
        drop_names
    }
}

/// The indexes of the original lines pruning dropped; pruning only removes
/// whole lines, so the kept ones match in order.
fn removed_lines(original: &str, pruned: &str) -> HashSet<usize> {
    let mut kept = pruned.split('\n').peekable();
    let mut removed = HashSet::new();
    for (index, line) in original.split('\n').enumerate() {
        if kept.peek() == Some(&line) {
            kept.next();
        } else {
            removed.insert(index);
        }
    }
    removed
}

/// Whether an ancestor documents a return type other than the method's own
/// tag, as a narrower `array<string, Foo>` over a child's `array`: dropping the
/// child's tag would hand the method the ancestor's type. As Rector compares
/// PHPStan's type with its own, an ancestor tag naming a class, `self`, `static`
/// or `$this` is always another type, and a `mixed` one documents nothing.
fn ancestor_documents_another_return(comment: &str, signature: &Signature) -> bool {
    let Some(return_tag) = parse(comment).return_tag else {
        return false;
    };
    let own = scalar_canonical_type(&return_tag.r#type);
    signature.inherited_returns.iter().any(|inherited| {
        let inherited = scalar_canonical_type(inherited);
        inherited != "mixed" && (inherited != own || names_an_object(&inherited))
    })
}

/// Whether a member of the type is a class name, `self`, `static`, `parent` or `$this`.
fn names_an_object(canonical: &str) -> bool {
    canonical.split(['|', '&']).any(|member| {
        let member = member.trim_start_matches('?').trim_end_matches("[]");
        matches!(member, "self" | "static" | "parent") || !is_reserved_type_name(member)
    })
}

/// Whether a tag documents scalars the native scalar type replaced, as `@return bool` over `int|false`: Rector takes
/// two scalar types of another kind for equal, once `true` and `false` read as `bool`. A tag narrowing the native
/// type stays, and so do two different unions and a `@return` union holding `true` or `false`.
fn replaces_scalar(native_spelling: &str, docblock_spelling: &str, is_param: bool) -> bool {
    let native = scalar_canonical_type(native_spelling);
    let docblock = scalar_canonical_type(docblock_spelling);
    let native: Vec<&str> = native.split('|').collect();
    let docblock: Vec<&str> = docblock.split('|').collect();
    let is_scalar = |member: &&str| matches!(*member, "int" | "float" | "string" | "bool" | "true" | "false");
    let is_bool_value = |member: &&str| matches!(*member, "true" | "false");
    if !native.iter().all(is_scalar) || !docblock.iter().all(is_scalar) {
        return false;
    }
    if !is_param && docblock.len() > 1 && docblock.iter().any(is_bool_value) {
        return false;
    }
    let narrows = docblock
        .iter()
        .all(|member| native.contains(member) || is_bool_value(member) && native.contains(&"bool"));
    if narrows {
        return false;
    }
    fn kinds<'m>(members: &[&'m str]) -> Vec<&'m str> {
        let mut kinds: Vec<&str> = members
            .iter()
            .map(|member| {
                if matches!(*member, "true" | "false") {
                    "bool"
                } else {
                    member
                }
            })
            .collect();
        kinds.sort_unstable();
        kinds.dedup();
        kinds
    }
    let (native, docblock) = (kinds(&native), kinds(&docblock));
    native == docblock || native.len() == 1 || docblock.len() == 1
}

/// [`canonical_type`] with keyword members lowercased and the `boolean`,
/// `integer` and `double` aliases spelled as `bool`, `int` and `float`.
fn scalar_canonical_type(type_text: &str) -> String {
    let mut members: Vec<String> = canonical_type(type_text)
        .split('|')
        .map(|member| match member.to_lowercase().as_str() {
            "boolean" => "bool".to_string(),
            "integer" => "int".to_string(),
            "double" => "float".to_string(),
            lower if is_reserved_type_name(lower) => lower.to_string(),
            _ => member.to_string(),
        })
        .collect();
    members.sort_unstable();
    members.join("|")
}

/// Removes a `@return` line that tells nothing past the declared return type.
/// A tag with a description stays.
fn prune_return_lines(
    comment: &str,
    native_return: &str,
    imports: &FileImports,
    same_type: &dyn Fn(&str) -> bool,
) -> Option<String> {
    let return_tag = parse(comment).return_tag?;
    if !return_tag.description.is_empty()
        || imports.names_class_missing_in(&return_tag.r#type, native_return)
        || !(is_useless_return_type(&return_tag.r#type, native_return, imports) || same_type(&return_tag.r#type))
    {
        return None;
    }
    let mut removed = false;
    let kept: Vec<&str> = comment
        .split('\n')
        .filter(|line| {
            if !removed && parse_return_line(line).is_some() {
                removed = true;
                return false;
            }
            true
        })
        .collect();
    removed.then(|| kept.join("\n"))
}

/// Whether a documented return type adds nothing to the native one: it
/// restates it, it is `mixed` or `void`, the native type is `void` (unless the
/// tag narrows it to `never`) or `never`, it only adds `null` to a
/// non-nullable native type.
fn is_useless_return_type(docblock_type: &str, native_return: &str, imports: &FileImports) -> bool {
    let canonical_docblock = scalar_canonical_type(docblock_type);
    let canonical_native = scalar_canonical_type(native_return);
    if canonical_docblock == canonical_native {
        return !imports.types_conflict(native_return, docblock_type);
    }
    if docblock_type.contains(['<', '>', '(', ')', '{', '}']) {
        return false;
    }

    let lower_docblock = canonical_docblock.to_lowercase();
    let lower_native = canonical_native.to_lowercase();
    if lower_docblock == "mixed" || lower_docblock == "void" || lower_native == "never" {
        return true;
    }
    if lower_native == "void" {
        return !NEVER_TYPE_NAMES.contains(&lower_docblock.as_str());
    }

    let (without_null, had_null) = without_null_member(&canonical_docblock);
    if !had_null || without_null.is_empty() || lower_native.split('|').any(|member| member == "null") {
        return false;
    }
    without_null == canonical_native && !imports.types_conflict(native_return, docblock_type)
}

/// Whether a return tag says `static` where the native type names the class: a call on a template type keeps the
/// template only with `static`, in a final class too.
fn says_static_over_another(docblock_type: &str, native_return: &str) -> bool {
    has_member(docblock_type, "static") && !has_member(native_return, "static")
}

/// Drops the `null` member from a canonical union, reporting whether it held
/// one.
fn without_null_member(canonical: &str) -> (String, bool) {
    let members: Vec<&str> = canonical.split('|').collect();
    let kept: Vec<&str> = members
        .iter()
        .copied()
        .filter(|member| !member.eq_ignore_ascii_case("null"))
        .collect();
    (kept.join("|"), kept.len() != members.len())
}

/// Removes `@param` lines that hold only a variable name.
fn prune_typeless_param_lines(comment: &str) -> Option<String> {
    let mut changed = false;
    let kept: Vec<&str> = comment
        .split('\n')
        .filter(|line| {
            if is_typeless_param_line(line) {
                changed = true;
                return false;
            }
            true
        })
        .collect();
    changed.then(|| kept.join("\n"))
}

/// Matches `^\s*\*?\s*@param\s+\$\w+\s*$`.
fn is_typeless_param_line(line: &str) -> bool {
    let bytes = line.as_bytes();
    let skip_space = |mut index: usize| {
        while index < bytes.len() && is_space(bytes[index]) {
            index += 1;
        }
        index
    };
    let mut index = skip_space(0);
    if bytes.get(index) == Some(&b'*') {
        index += 1;
    }
    index = skip_space(index);
    if !bytes[index..].starts_with(b"@param") {
        return false;
    }
    index += "@param".len();
    let after_tag = skip_space(index);
    if after_tag == index || bytes.get(after_tag) != Some(&b'$') {
        return false;
    }
    let name_start = after_tag + 1;
    index = name_start;
    while index < bytes.len() && is_word(bytes[index]) {
        index += 1;
    }
    index > name_start && skip_space(index) == bytes.len()
}

/// RE2's `\s`.
fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\x0c' | b'\r')
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// Removes each nameless `@param <type>` line whose type restates a declared
/// native type the imports do not tell apart.
fn prune_nameless_param_lines(
    comment: &str,
    native_types: &[String],
    imports: &FileImports,
    class_registry: Option<&Registry>,
) -> Option<String> {
    let mut changed = false;
    let kept: Vec<&str> = comment
        .split('\n')
        .filter(|line| {
            if let Some(param_type) = parse_nameless_param_line(line)
                && restates_native_type(&param_type, native_types, imports, class_registry)
            {
                changed = true;
                return false;
            }
            true
        })
        .collect();
    changed.then(|| kept.join("\n"))
}

fn restates_native_type(
    docblock_type: &str,
    native_types: &[String],
    imports: &FileImports,
    class_registry: Option<&Registry>,
) -> bool {
    let canonical_docblock = canonical_type(docblock_type);
    native_types.iter().any(|native_spelling| {
        (canonical_type(native_spelling) == canonical_docblock
            && !imports.types_conflict(native_spelling, docblock_type))
            || class_registry.is_some_and(|registry| imports.resolves_same(native_spelling, docblock_type, registry))
    })
}

fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = node else {
        return None;
    };
    match &variable.name {
        Some(Node::Identifier(identifier)) => Some(text(identifier.value)),
        _ => None,
    }
}

/// The file's namespace and class `use` aliases, which tell apart two types
/// sharing a short name.
#[derive(Default)]
struct FileImports {
    namespace: String,
    /// Fully qualified name by lowercased alias.
    aliases: HashMap<String, String>,
}

/// The spellings of `never` PHPStan reads in a docblock.
const NEVER_TYPE_NAMES: &[&str] = &["never", "never-return", "never-returns", "no-return", "noreturn"];

/// The built-in type keywords that name no class.
const RESERVED_TYPE_NAMES: &[&str] = &[
    "int", "float", "bool", "string", "array", "object", "mixed", "callable", "iterable", "void", "never", "null",
    "false", "true", "self", "static", "parent",
];

fn is_reserved_type_name(name: &str) -> bool {
    RESERVED_TYPE_NAMES.contains(&name.to_lowercase().as_str())
}

impl FileImports {
    fn collect(root: &Node<'_>) -> Self {
        let mut imports = FileImports::default();
        if let Node::Root(file) = root {
            imports.scan(file.stmts.as_deref().unwrap_or_default());
        }
        imports
    }

    fn scan(&mut self, statements: &[Node<'_>]) {
        for statement in statements {
            match statement {
                Node::StmtNamespace(namespace) => {
                    if let Some(name) = &namespace.name {
                        self.namespace = concat_parts(&[name_parts(name)]);
                    }
                    self.scan(namespace.stmts.as_deref().unwrap_or_default());
                }
                Node::StmtUseList(use_list) if use_list.r#type.is_none() => {
                    self.add_uses(use_list.uses.as_deref().unwrap_or_default(), &[]);
                }
                Node::StmtGroupUseList(group) if group.r#type.is_none() => {
                    let prefix = group.prefix.as_ref().map(name_parts).unwrap_or_default();
                    self.add_uses(group.uses.as_deref().unwrap_or_default(), prefix);
                }
                _ => {}
            }
        }
    }

    fn add_uses<'a>(&mut self, uses: &[Node<'a>], prefix: &[Node<'a>]) {
        for entry in uses {
            let Node::StmtUse(use_entry) = entry else {
                continue;
            };
            if use_entry.r#type.is_some() {
                continue;
            }
            let parts = use_entry.r#use.as_ref().map(name_parts).unwrap_or_default();
            if parts.is_empty() {
                continue;
            }
            let fully_qualified = concat_parts(&[prefix, parts]);
            let mut alias = match parts.last() {
                Some(Node::NamePart(part)) => text(part.value).to_string(),
                _ => String::new(),
            };
            if let Some(Node::Identifier(identifier)) = &use_entry.alias {
                alias = text(identifier.value).to_string();
            }
            self.aliases.insert(alias.to_lowercase(), fully_qualified);
        }
    }

    /// The fully qualified name a class-name spelling refers to, without a
    /// leading separator.
    fn resolve(&self, name: &str) -> String {
        if let Some(rest) = name.strip_prefix('\\') {
            return rest.to_string();
        }
        let (first, rest) = match name.split_once('\\') {
            Some((first, rest)) => (first, Some(rest)),
            None => (name, None),
        };
        if let Some(fully_qualified) = self.aliases.get(&first.to_lowercase()) {
            return match rest {
                Some(rest) => format!("{fully_qualified}\\{rest}"),
                None => fully_qualified.clone(),
            };
        }
        if self.namespace.is_empty() {
            return name.to_string();
        }
        format!("{}\\{name}", self.namespace)
    }

    /// Whether a documented union names a class the native type does not, as `Base|Child` over `Base` tells the
    /// child can be returned. As Rector reads it, a name imported under another alias stands for the alias in the
    /// namespace, not for the class it imports.
    fn names_class_missing_in(&self, docblock_spelling: &str, native_spelling: &str) -> bool {
        if !docblock_spelling.contains('|') {
            return false;
        }
        let (Some(docblock_classes), Some(native_classes)) = (
            class_member_spellings(docblock_spelling),
            class_member_spellings(native_spelling),
        ) else {
            return false;
        };
        let native: Vec<String> = native_classes.iter().map(|name| self.resolve_as_rector(name)).collect();
        docblock_classes
            .iter()
            .any(|name| !native.contains(&self.resolve_as_rector(name)))
    }

    /// The lowercased class a spelling names as Rector maps a type: a short name imported under another alias
    /// becomes that alias in the namespace.
    fn resolve_as_rector(&self, name: &str) -> String {
        let aliased = !name.contains('\\')
            && self.aliases.get(&name.to_lowercase()).is_some_and(|imported| {
                !imported
                    .rsplit('\\')
                    .next()
                    .is_some_and(|last| last.eq_ignore_ascii_case(name))
            });
        let resolved = match aliased {
            true if self.namespace.is_empty() => name.to_string(),
            true => format!("{}\\{name}", self.namespace),
            false => self.resolve(name),
        };
        resolved.to_lowercase()
    }

    /// Whether a native and a documented type sharing a canonical spelling
    /// resolve to different classes. Only lone class names are judged.
    fn types_conflict(&self, native_spelling: &str, docblock_spelling: &str) -> bool {
        let (Some(native_classes), Some(docblock_classes)) = (
            class_member_spellings(native_spelling),
            class_member_spellings(docblock_spelling),
        ) else {
            return false;
        };
        if native_classes.is_empty() || docblock_classes.is_empty() {
            return false;
        }
        self.resolve_all(&native_classes) != self.resolve_all(&docblock_classes)
    }

    /// The fully qualified names, lowercased and sorted.
    fn resolve_all(&self, names: &[&str]) -> Vec<String> {
        let mut resolved: Vec<String> = names.iter().map(|name| self.resolve(name).to_lowercase()).collect();
        resolved.sort_unstable();
        resolved
    }

    /// Whether two types name the same members once class names are resolved
    /// through the file's imports and namespace, and a member that is a subtype
    /// of another member is left out.
    fn resolves_same(&self, native_spelling: &str, docblock_spelling: &str, class_registry: &Registry) -> bool {
        match (
            self.resolved_members(native_spelling, class_registry),
            self.resolved_members(docblock_spelling, class_registry),
        ) {
            (Some(native), Some(docblock)) => native == docblock,
            _ => false,
        }
    }

    /// The members of a plain union, class names fully qualified, lowercased
    /// and sorted. None for generics, shapes and intersections.
    fn resolved_members(&self, type_text: &str, class_registry: &Registry) -> Option<Vec<String>> {
        let joined: String = type_text.split_whitespace().collect();
        let (bare, nullable) = match joined.strip_prefix('?') {
            Some(bare) => (bare, true),
            None => (joined.as_str(), false),
        };
        let mut keywords = Vec::new();
        let mut classes = Vec::new();
        for member in bare.split('|') {
            if is_reserved_type_name(member) {
                keywords.push(member.to_lowercase());
            } else if is_plain_class_name(member) {
                classes.push(self.resolve(member));
            } else {
                return None;
            }
        }
        if nullable {
            keywords.push("null".to_string());
        }
        let mut members: Vec<String> = classes
            .iter()
            .filter(|class| {
                !classes
                    .iter()
                    .any(|other| !other.eq_ignore_ascii_case(class) && class_registry.is_subtype_of(class, other))
            })
            .map(|class| class.to_lowercase())
            .chain(keywords)
            .collect();
        members.sort_unstable();
        members.dedup();
        Some(members)
    }

    /// Whether a docblock union of class names names the native class and
    /// otherwise only its subtypes.
    fn collapses_to_class(&self, docblock_type: &str, native_spelling: &str, class_registry: &Registry) -> bool {
        if !is_plain_class_name(native_spelling) {
            return false;
        }
        let native_class = self.resolve(native_spelling);
        let joined: String = docblock_type.split_whitespace().collect();
        let members: Vec<&str> = joined.split('|').collect();
        if members.len() < 2 {
            return false;
        }
        let mut names_native = false;
        for member in members {
            if !is_plain_class_name(member) {
                return false;
            }
            let member_class = self.resolve(member);
            if member_class == native_class {
                names_native = true;
                continue;
            }
            if !class_registry.is_subtype_of(&member_class, &native_class) {
                return false;
            }
        }
        names_native
    }
}

/// Whether a union spells the given keyword as one of its members.
fn has_member(type_text: &str, keyword: &str) -> bool {
    let joined: String = type_text.split_whitespace().collect();
    let bare = joined.strip_prefix('?').unwrap_or(&joined);
    bare.split('|').any(|member| member.eq_ignore_ascii_case(keyword))
}

/// The type with `self` and `static` spelled as the declaring class.
fn as_class(type_text: &str, self_class: &str) -> String {
    let joined: String = type_text.split_whitespace().collect();
    let (bare, nullable) = match joined.strip_prefix('?') {
        Some(bare) => (bare, "?"),
        None => (joined.as_str(), ""),
    };
    let members: Vec<String> = bare
        .split('|')
        .map(
            |member| match member.eq_ignore_ascii_case("self") || member.eq_ignore_ascii_case("static") {
                true => format!("\\{self_class}"),
                false => member.to_string(),
            },
        )
        .collect();
    format!("{nullable}{}", members.join("|"))
}

/// Whether a spelling is a single class name, no keyword: matches
/// `^\\?[A-Za-z_][A-Za-z0-9_]*(\\[A-Za-z_][A-Za-z0-9_]*)*$`.
fn is_plain_class_name(spelling: &str) -> bool {
    let name = spelling.strip_prefix('\\').unwrap_or(spelling);
    let well_formed = name.split('\\').all(|segment| {
        let mut bytes = segment.bytes();
        bytes
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic() || first == b'_')
            && bytes.all(is_word)
    });
    well_formed && !is_reserved_type_name(spelling)
}

/// The class members of a type, `null` and reserved names left out; `None`
/// for a member with generics, a shape or an intersection.
fn class_member_spellings(type_text: &str) -> Option<Vec<&str>> {
    let stripped = type_text.trim();
    let stripped = stripped.strip_prefix('?').unwrap_or(stripped);
    let mut class_members = Vec::new();
    for member in stripped.split('|').map(str::trim) {
        if member.is_empty() || member.eq_ignore_ascii_case("null") || is_reserved_type_name(member) {
            continue;
        }
        if member.contains(['[', ']', '<', '>', '(', ')', '{', '}', '&', ',', ' ']) {
            return None;
        }
        class_members.push(member);
    }
    Some(class_members)
}

fn name_parts<'t, 'a>(name: &'t Node<'a>) -> &'t [Node<'a>] {
    match name {
        Node::Name(name) => name.parts.as_deref(),
        Node::NameRelative(name) => name.parts.as_deref(),
        Node::NameFullyQualified(name) => name.parts.as_deref(),
        _ => None,
    }
    .unwrap_or_default()
}

fn concat_parts(part_lists: &[&[Node<'_>]]) -> String {
    let segments: Vec<&str> = part_lists
        .iter()
        .flat_map(|parts| parts.iter())
        .filter_map(|part| match part {
            Node::NamePart(part) => Some(text(part.value)),
            _ => None,
        })
        .collect();
    segments.join("\\")
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::RemoveRedundantTags;
    use rustor_base::classresolver::Registry;
    use rustor_base::rector::Rector;
    use rustor_base::testing::{assert_rule, print, with_root};

    #[test]
    fn keeps_the_method_indentation_when_a_misindented_docblock_goes() {
        check(
            "<?php\nclass A\n{\n    private $a;\n\n        /**\n     * @return string\n     */\n    public function run(): string\n    {\n    }\n}",
            "<?php\nclass A\n{\n    private $a;\n\n    public function run(): string\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_union_tag_naming_another_class_with_the_same_short_name() {
        assert_rule(
            &RemoveRedundantTags::new(),
            r#"<?php
namespace App;

use Illuminate\Contracts\View\Factory;
use Illuminate\View\View;

final class SomeController
{
    /**
     * @param Factory|View $view
     * @return Factory|View
     */
    public function create(Factory|\Illuminate\Contracts\View\View $view): Factory|\Illuminate\Contracts\View\View
    {
    }

    /**
     * @param Factory|\Illuminate\Contracts\View\View $view
     * @return Factory|\Illuminate\Contracts\View\View
     */
    public function show(Factory|\Illuminate\Contracts\View\View $view): Factory|\Illuminate\Contracts\View\View
    {
    }
}"#,
            r#"<?php
namespace App;

use Illuminate\Contracts\View\Factory;
use Illuminate\View\View;

final class SomeController
{
    /**
     * @param Factory|View $view
     * @return Factory|View
     */
    public function create(Factory|\Illuminate\Contracts\View\View $view): Factory|\Illuminate\Contracts\View\View
    {
    }

    public function show(Factory|\Illuminate\Contracts\View\View $view): Factory|\Illuminate\Contracts\View\View
    {
    }
}"#,
        );
    }

    #[test]
    fn param_only_keeps_return_tags() {
        assert_rule(
            &RemoveRedundantTags::new().param_only(),
            r#"<?php
final class SomeClass
{
    /**
     * @param string $name
     * @return int
     */
    public function run(string $name): int
    {
        return 1;
    }
}"#,
            r#"<?php
final class SomeClass
{
    /**
     * @return int
     */
    public function run(string $name): int
    {
        return 1;
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_return_tag_overriding_a_narrower_parent_tag() {
        let source = r#"<?php
namespace App;

abstract class FhirServiceBase
{
    /**
     * @return array<string, FhirSearchParameterDefinition>
     */
    abstract protected function loadSearchParameters(): array;
}

class FhirConditionService extends FhirServiceBase
{
    /**
     * @return array
     */
    protected function loadSearchParameters(): array
    {
        return [];
    }
}"#;
        assert_rule(&RemoveRedundantTags::new().return_only(), source, source);
    }

    #[test]
    fn keeps_a_return_tag_over_a_narrower_tag_of_a_vendor_interface() {
        let root = std::env::temp_dir().join(format!("rustor-vendor-return-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (path, content) in [
            (
                "vendor/composer/autoload_classmap.php",
                "<?php\n\nreturn array(\n    'Sabre\\\\DAV\\\\IFile' => $vendorDir . '/IFile.php',\n);\n",
            ),
            ("vendor/composer/autoload_psr4.php", "<?php\n\nreturn array(\n);\n"),
            (
                "vendor/IFile.php",
                "<?php\nnamespace Sabre\\DAV;\n\ninterface IFile\n{\n    /**\n     * @return int\n     */\n    public function getSize();\n\n    /**\n     * @return string\n     */\n    public function getName();\n}\n",
            ),
        ] {
            let file = root.join(path);
            std::fs::create_dir_all(file.parent().expect("parent")).expect("create dir");
            std::fs::write(file, content).expect("write");
        }
        let source = r#"<?php
namespace App;

use Sabre\DAV\IFile;

class VersionFile implements IFile
{
    /**
     * @return int|float
     */
    public function getSize(): int|float
    {
        return 1;
    }

    /**
     * @return string
     */
    public function getName(): string
    {
        return 'name';
    }
}"#;
        let expected = r#"<?php
namespace App;

use Sabre\DAV\IFile;

class VersionFile implements IFile
{
    /**
     * @return int|float
     */
    public function getSize(): int|float
    {
        return 1;
    }

    public function getName(): string
    {
        return 'name';
    }
}"#;
        let mut registry = Registry::new();
        rustor_base::testing::with_root(source, |_, root| registry.collect(root));
        registry.autoload_vendor(&root);
        assert_rule(
            &RemoveRedundantTags::with_registry(Arc::new(registry)).return_only(),
            source,
            expected,
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn keeps_a_return_tag_overriding_a_narrower_interface_tag() {
        let source = r#"<?php
namespace App;

interface IResourceProfileService
{
    /**
     * @return string[]
     */
    public function getProfileURIs(): array;
}

abstract class FhirServiceBase implements IResourceProfileService
{
}

class FhirSpecimenService extends FhirServiceBase
{
    /**
     * @return array
     */
    public function getProfileURIs(): array
    {
        return [];
    }
}"#;
        assert_rule(&RemoveRedundantTags::new().return_only(), source, source);
    }

    #[test]
    fn removes_a_return_tag_matching_the_parent_tag() {
        assert_rule(
            &RemoveRedundantTags::new().return_only(),
            r#"<?php
namespace App;

abstract class Base
{
    /**
     * @return array
     */
    abstract protected function items(): array;
}

class Child extends Base
{
    /**
     * @return array
     */
    protected function items(): array
    {
        return [];
    }
}"#,
            r#"<?php
namespace App;

abstract class Base
{
    abstract protected function items(): array;
}

class Child extends Base
{
    protected function items(): array
    {
        return [];
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_return_tag_over_another_parent_tag_the_native_type_does_not_fit() {
        let source = r#"<?php
namespace App;

abstract class Secure_Controller
{
    /**
     * @return false
     */
    public function getIndex()
    {
        return false;
    }

    /**
     * @return bool|null
     */
    public function handle()
    {
    }
}

class Office extends Secure_Controller
{
    /**
     * @return string
     */
    public function getIndex(): string
    {
        return view('home/office');
    }

    /**
     * @return void
     */
    public function handle(): void
    {
    }
}"#;
        assert_rule(&RemoveRedundantTags::new().return_only(), source, source);
    }

    #[test]
    fn keeps_a_return_tag_over_an_ancestor_tag_naming_an_object() {
        let source = r#"<?php
namespace App;

interface Factory
{
    /**
     * @return \App\Cookie
     */
    public function make();

    /**
     * @return static
     */
    public function forUser();

    /**
     * @return Cookie|null
     */
    public function find();
}

class CookieJar implements Factory
{
    /**
     * @return \App\Cookie
     */
    public function make(): \App\Cookie
    {
        return new Cookie();
    }

    /**
     * @return static
     */
    public function forUser(): static
    {
        return new static();
    }

    /**
     * @return Cookie|null
     */
    public function find(): ?Cookie
    {
        return null;
    }
}"#;
        assert_rule(&RemoveRedundantTags::new().return_only(), source, source);
    }

    #[test]
    fn keeps_a_return_tag_over_another_tag_of_a_trait_of_a_parent() {
        let source = r#"<?php
namespace App;

trait HasParameters
{
    /**
     * @return array<string, int>
     */
    protected function getOptions()
    {
        return [];
    }
}

class Command
{
    use HasParameters;
}

class RollbackCommand extends Command
{
    /**
     * @return array
     */
    protected function getOptions(): array
    {
        return [];
    }
}"#;
        assert_rule(&RemoveRedundantTags::new().return_only(), source, source);
    }

    #[test]
    fn removes_a_return_tag_over_a_mixed_or_equal_keyword_ancestor_tag() {
        assert_rule(
            &RemoveRedundantTags::new().return_only(),
            r#"<?php
namespace App;

interface Reader
{
    /**
     * @return mixed
     */
    public function read();

    /**
     * @return string|int
     */
    public function key();
}

class FileReader implements Reader
{
    /**
     * @return string
     */
    public function read(): string
    {
        return '';
    }

    /**
     * @return int|string
     */
    public function key(): int|string
    {
        return 1;
    }
}"#,
            r#"<?php
namespace App;

interface Reader
{
    /**
     * @return mixed
     */
    public function read();

    /**
     * @return string|int
     */
    public function key();
}

class FileReader implements Reader
{
    public function read(): string
    {
        return '';
    }

    public function key(): int|string
    {
        return 1;
    }
}"#,
        );
    }

    #[test]
    fn rector_removes_tags_of_scalars_the_native_scalar_type_replaced() {
        let source = r#"<?php
namespace App;

class V {
    /**
     * @return int|string
     */
    public function a(): int|float
    {
        return 1;
    }
    /**
     * @return int|false
     */
    public function b(): string
    {
        return 1;
    }
    /**
     * @return true
     */
    public function c(): int
    {
        return 1;
    }
    /**
     * @return bool
     */
    public function d(): int|bool
    {
        return 1;
    }
    /**
     * @return int|bool
     */
    public function e(): int|false
    {
        return 1;
    }
    /**
     * @return float
     */
    public function f(): int
    {
        return 1;
    }
    /**
     * @return array
     */
    public function g(): int
    {
        return 1;
    }
    /**
     * @return string|null
     */
    public function h(): int
    {
        return 1;
    }
    /**
     * @return string|null
     */
    public function i(): string
    {
        return 1;
    }
    /**
     * @param int $a
     * @param int|string $b
     * @param bool $c
     * @param int|false $d
     * @param float $e
     * @return void
     */
    public function p(string $a, string $b, int|false $c, string $d, string|int $e)
    {
        echo 1;
    }
}"#;
        let expected = r#"<?php
namespace App;

class V {
    /**
     * @return int|string
     */
    public function a(): int|float
    {
        return 1;
    }
    /**
     * @return int|false
     */
    public function b(): string
    {
        return 1;
    }
    public function c(): int
    {
        return 1;
    }
    /**
     * @return bool
     */
    public function d(): int|bool
    {
        return 1;
    }
    public function e(): int|false
    {
        return 1;
    }
    public function f(): int
    {
        return 1;
    }
    /**
     * @return array
     */
    public function g(): int
    {
        return 1;
    }
    /**
     * @return string|null
     */
    public function h(): int
    {
        return 1;
    }
    public function i(): string
    {
        return 1;
    }
    /**
     * @return void
     */
    public function p(string $a, string $b, int|false $c, string $d, string|int $e)
    {
        echo 1;
    }
}"#;
        let registry = Arc::new(Registry::new());
        let returns = RemoveRedundantTags::with_registry(Arc::clone(&registry)).return_only();
        let params = RemoveRedundantTags::with_registry(registry).param_only();
        let actual = with_root(source, |arena, root| {
            Rector::new(vec![Box::new(returns), Box::new(params)]).process(arena, root);
            print(root)
        });
        assert_eq!(actual, expected);
    }

    #[test]
    fn keeps_a_return_tag_over_a_narrower_keyword_parent_tag() {
        let source = r#"<?php
namespace App;

abstract class Base
{
    /**
     * @return false
     */
    abstract public function check(): bool;
}

class Child extends Base
{
    /**
     * @return bool
     */
    public function check(): bool
    {
        return false;
    }
}"#;
        assert_rule(&RemoveRedundantTags::new().return_only(), source, source);
    }

    #[test]
    fn removes_a_boolean_alias_return_tag() {
        assert_rule(
            &RemoveRedundantTags::new().return_only(),
            r#"<?php
namespace App;

class Person
{
    /**
     * Deletes a person
     *
     * @return boolean always true
     */
    public function delete($person_id = null): bool
    {
        return true;
    }
}

class Customer extends Person
{
    /**
     * @return bool
     */
    public function delete($customer_id = null): bool
    {
        return true;
    }

    /**
     * Converts data
     *
     * @return boolean
     */
    private function convert(): bool
    {
        return true;
    }
}"#,
            r#"<?php
namespace App;

class Person
{
    /**
     * Deletes a person
     *
     * @return boolean always true
     */
    public function delete($person_id = null): bool
    {
        return true;
    }
}

class Customer extends Person
{
    public function delete($customer_id = null): bool
    {
        return true;
    }

    /**
     * Converts data
     */
    private function convert(): bool
    {
        return true;
    }
}"#,
        );
    }

    #[test]
    fn return_only_keeps_param_tags() {
        assert_rule(
            &RemoveRedundantTags::new().return_only(),
            r#"<?php
final class SomeClass
{
    /**
     * @param string $name
     * @return int
     */
    public function run(string $name): int
    {
        return 1;
    }
}"#,
            r#"<?php
final class SomeClass
{
    /**
     * @param string $name
     */
    public function run(string $name): int
    {
        return 1;
    }
}"#,
        );
    }

    #[test]
    fn rector_removes_param_tags_over_aliased_imports_and_attributed_methods() {
        assert_rule(
            &RemoveRedundantTags::new().param_only(),
            r##"<?php
namespace App;

use Illuminate\Contracts\Cache\Repository as Cache;

class Limiter
{
    /**
     * Create a new rate limiter instance.
     *
     * @param  \Illuminate\Contracts\Cache\Repository  $cache
     */
    public function __construct(Cache $cache)
    {
    }

    /**
     * Broadcast the given event.
     *
     * @param  array  $channels
     * @return void
     *
     * @throws \RuntimeException
     */
    #[\Override]
    public function broadcast(array $channels)
    {
    }

    /**
     * Compile an insert statement.
     *
     * @param  array  $values
     * @param  array  $returning
     * @return string
     *
     * @throws \RuntimeException
     */
    public function insert(array $values, array $returning)
    {
    }
}"##,
            r##"<?php
namespace App;

use Illuminate\Contracts\Cache\Repository as Cache;

class Limiter
{
    /**
     * Create a new rate limiter instance.
     */
    public function __construct(Cache $cache)
    {
    }

    /**
     * Broadcast the given event.
     *
     * @return void
     *
     * @throws \RuntimeException
     */
    #[\Override]
    public function broadcast(array $channels)
    {
    }

    /**
     * Compile an insert statement.
     *
     * @return string
     *
     * @throws \RuntimeException
     */
    public function insert(array $values, array $returning)
    {
    }
}"##,
        );
    }

    #[test]
    fn rector_removes_param_tags_over_self_variadics_and_subtype_unions() {
        assert_rule(
            &RemoveRedundantTags::new().param_only(),
            r##"<?php
namespace App;

use BackedEnum;
use UnitEnum;

interface Base
{
}

class Child implements Base
{
}

class Request
{
    /**
     * @param  \App\Request  $from
     */
    public static function createFrom(self $from)
    {
    }

    /**
     * @param  string  ...$values
     */
    public function endsWith(string ...$values)
    {
    }

    /**
     * @param  \UnitEnum|string  $key
     */
    public function flash(BackedEnum|UnitEnum|string $key)
    {
    }

    /**
     * @param  Child|Base|string  $key
     */
    public function put(Base|string $key)
    {
    }

    /**
     * @param  \App\Child  $child
     */
    public function other(Base $child)
    {
    }
}"##,
            r##"<?php
namespace App;

use BackedEnum;
use UnitEnum;

interface Base
{
}

class Child implements Base
{
}

class Request
{
    public static function createFrom(self $from)
    {
    }

    public function endsWith(string ...$values)
    {
    }

    public function flash(BackedEnum|UnitEnum|string $key)
    {
    }

    public function put(Base|string $key)
    {
    }

    /**
     * @param  \App\Child  $child
     */
    public function other(Base $child)
    {
    }
}"##,
        );
    }

    #[test]
    fn rector_removed_tags_leave_no_blank_line_doubled_or_before_the_closer() {
        let source = r#"<?php
final class UrlValidation
{
    /**
     * Whether it is private.
     *
     * @param string $ip
     *
     * @return bool
     */
    private function isPrivate(string $ip): bool
    {
        return $ip === '';
    }

    /**
     * Validates the url.
     *
     * @return bool
     *
     * @throws \InvalidArgumentException
     */
    private function validate(): bool
    {
        return true;
    }
}"#;
        let without_params = r#"<?php
final class UrlValidation
{
    /**
     * Whether it is private.
     *
     * @return bool
     */
    private function isPrivate(string $ip): bool
    {
        return $ip === '';
    }

    /**
     * Validates the url.
     *
     * @return bool
     *
     * @throws \InvalidArgumentException
     */
    private function validate(): bool
    {
        return true;
    }
}"#;
        assert_rule(&RemoveRedundantTags::new().param_only(), source, without_params);
        assert_rule(
            &RemoveRedundantTags::new().return_only(),
            without_params,
            r#"<?php
final class UrlValidation
{
    /**
     * Whether it is private.
     */
    private function isPrivate(string $ip): bool
    {
        return $ip === '';
    }

    /**
     * Validates the url.
     *
     * @throws \InvalidArgumentException
     */
    private function validate(): bool
    {
        return true;
    }
}"#,
        );
    }

    #[test]
    fn removes_a_tag_parted_by_a_blank_line_from_the_text_below_it() {
        let source = r#"<?php
class Scope
{
    /**
     * @param string $name
     *
     * Returns the scope without the variable.
     */
    public function withoutVariable(string $name): self
    {
    }

    /**
     * Clears the list.
     *
     * @return void
     *
     * Call this before adding parameters.
     * @internal
     */
    public function clear(): void
    {
    }

    /**
     * @param string $name
     * the name of the variable
     *
     * @return void
     * nothing at all
     */
    public function keep(string $name): void
    {
    }
}"#;
        let without_params = source.replace("     * @param string $name\n     *\n     * Returns", "     * Returns");
        assert_rule(&RemoveRedundantTags::new().param_only(), source, &without_params);
        assert_rule(
            &RemoveRedundantTags::new().return_only(),
            source,
            &source
                .replace("     * @return void\n     *\n     * Call", "     * Call")
                .replace("     * @internal", "     *\n     * @internal"),
        );
    }

    #[test]
    fn moves_the_text_below_a_return_tag_above_the_first_tag() {
        let source = r#"<?php
class Method
{
    /**
     * @param string $name the name of the alias
     * @return Method
     *
     * An alias from a trait use.
     *
     * It has no body.
     */
    public function createUseAlias(string $name): Method
    {
    }

    /**
     * Analyzes the method.
     *
     * @param string $name
     * The name of the method
     *
     * @return void
     *
     * TODO: deduplicate code.
     *
     * @internal
     */
    public function analyze(string $name): void
    {
    }

    /**
     * Clears the list.
     * @param string $name the name
     * @return void
     *
     * @internal
     */
    public function clear(string $name): void
    {
    }

    /**
     * @param string $name the name
     * @return void
     * nothing at all
     */
    public function keep(string $name): void
    {
    }
}"#;
        assert_rule(
            &RemoveRedundantTags::new().return_only(),
            source,
            r#"<?php
class Method
{
    /**
     * An alias from a trait use.
     *
     * It has no body.
     *
     * @param string $name the name of the alias
     */
    public function createUseAlias(string $name): Method
    {
    }

    /**
     * Analyzes the method.
     *
     * TODO: deduplicate code.
     *
     * @param string $name
     * The name of the method
     *
     * @internal
     */
    public function analyze(string $name): void
    {
    }

    /**
     * Clears the list.
     * @param string $name the name
     *
     * @internal
     */
    public function clear(string $name): void
    {
    }

    /**
     * @param string $name the name
     * @return void
     * nothing at all
     */
    public function keep(string $name): void
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_param_tag_parting_the_text_below_it_from_another_tag() {
        let source = r#"<?php
class Method
{
    /**
     * @param string $name the name of the alias
     * @param int $flags
     *
     * An alias from a trait use.
     */
    public function createUseAlias(string $name, int $flags): Method
    {
    }
}"#;
        assert_rule(&RemoveRedundantTags::new().param_only(), source, source);
    }

    #[test]
    fn keeps_a_return_tag_naming_a_subtype_of_the_native_class() {
        let source = r##"<?php
namespace App;

class TArray
{
}

final class TNonEmptyArray extends TArray
{
}

final class TKeyedArray
{
    /**
     * @return TArray|TNonEmptyArray
     */
    public function getGenericArrayType(): TArray
    {
    }
}"##;
        assert_rule(&RemoveRedundantTags::new().return_only(), source, source);
    }

    #[test]
    fn keeps_a_union_return_tag_over_a_class_imported_under_another_alias() {
        let before = r##"<?php
namespace App;

use Symfony\Component\Console\Command\Command as SymfonyCommand;
use Symfony\Component\Console\Command\Command;

final class Cases
{
    /**
     * @return \Symfony\Component\Console\Command\Command|null
     */
    public function aliased(SymfonyCommand $c): ?SymfonyCommand
    {
        return $c;
    }

    /**
     * @return \Symfony\Component\Console\Command\Command|null
     */
    public function plain(Command $c): ?Command
    {
        return $c;
    }
}"##;
        let after = r##"<?php
namespace App;

use Symfony\Component\Console\Command\Command as SymfonyCommand;
use Symfony\Component\Console\Command\Command;

final class Cases
{
    /**
     * @return \Symfony\Component\Console\Command\Command|null
     */
    public function aliased(SymfonyCommand $c): ?SymfonyCommand
    {
        return $c;
    }

    public function plain(Command $c): ?Command
    {
        return $c;
    }
}"##;
        assert_rule(&RemoveRedundantTags::new().return_only(), before, after);
    }

    #[test]
    fn removes_a_return_tag_naming_fewer_classes_than_the_native_union() {
        assert_rule(
            &RemoveRedundantTags::new().return_only(),
            "<?php\nclass A\n{\n    /**\n     * @return \\UnitEnum|string\n     */\n    public function key(): \\BackedEnum|\\UnitEnum|string\n    {\n    }\n}",
            "<?php\nclass A\n{\n    public function key(): \\BackedEnum|\\UnitEnum|string\n    {\n    }\n}",
        );
    }

    #[test]
    fn rector_removes_return_tags_naming_the_declaring_class() {
        assert_rule(
            &RemoveRedundantTags::new().return_only(),
            r##"<?php
namespace App;

class Numeric
{
    /**
     * Between.
     *
     * @return $this
     */
    public function between(): Numeric
    {
    }

    /**
     * @return $this
     */
    public function keep(): static
    {
    }

    /**
     * @return static
     */
    public function keepToo(): self
    {
    }

    /**
     * {@inheritdoc}
     *
     * @return static
     *
     * @throws \InvalidArgumentException
     */
    #[\Override]
    public function setData(): static
    {
    }
}"##,
            r##"<?php
namespace App;

class Numeric
{
    /**
     * Between.
     *
     * @return $this
     */
    public function between(): Numeric
    {
    }

    /**
     * @return $this
     */
    public function keep(): static
    {
    }

    /**
     * @return static
     */
    public function keepToo(): self
    {
    }

    /**
     * {@inheritdoc}
     *
     * @throws \InvalidArgumentException
     */
    #[\Override]
    public function setData(): static
    {
    }
}"##,
        );
    }

    const CLOSURES: &str = r#"<?php
use ast\Node;

class SomeClass
{
    public function run(): array
    {
        /**
         * @param Node $node
         * @return void
         */
        $handler = static function (Node $node): void {
        };

        /**
         * Marks the node.
         *
         * @param Node $node
         * @return void
         */
        self::$marker = function (Node $node): void {
        };

        array_map(/** @param int $id */ fn (int $id) => $id, []);

        $handlers = [
            /** @return ?ast\Node */
            'file' => static function (Node $node): ?\ast\Node {
                return $node;
            },
            /**
             * @param int $id
             */
            fn (int $id): int => $id,
        ];

        /**
         * @param Node $node
         */
        return function (Node $node) {
        };
    }
}"#;

    #[test]
    fn removes_tags_of_closures_and_arrow_functions() {
        let without_params = r#"<?php
use ast\Node;

class SomeClass
{
    public function run(): array
    {
        /**
         * @return void
         */
        $handler = static function (Node $node): void {
        };

        /**
         * Marks the node.
         *
         * @return void
         */
        self::$marker = function (Node $node): void {
        };

        array_map(fn (int $id) => $id, []);

        $handlers = [
            /** @return ?ast\Node */
            'file' => static function (Node $node): ?\ast\Node {
                return $node;
            },
            fn (int $id): int => $id,
        ];

        return function (Node $node) {
        };
    }
}"#;
        assert_rule(&RemoveRedundantTags::new().param_only(), CLOSURES, without_params);
        assert_rule(
            &RemoveRedundantTags::new().return_only(),
            without_params,
            r#"<?php
use ast\Node;

class SomeClass
{
    public function run(): array
    {
        $handler = static function (Node $node): void {
        };

        /**
         * Marks the node.
         */
        self::$marker = function (Node $node): void {
        };

        array_map(fn (int $id) => $id, []);

        $handlers = [
            'file' => static function (Node $node): ?\ast\Node {
                return $node;
            },
            fn (int $id): int => $id,
        ];

        return function (Node $node) {
        };
    }
}"#,
        );
    }

    #[test]
    fn reco_rule_leaves_closures_alone() {
        check(CLOSURES, CLOSURES);
    }

    #[test]
    fn keeps_closure_tags_that_say_more_than_the_native_types() {
        let source = r#"<?php
class SomeClass
{
    public function run(): void
    {
        /**
         * @param string[] $names
         * @param int $id the id to look for
         * @param Node $untyped
         * @return static
         */
        $handler = function (array $names, int $id, $untyped): self {
        };

        /**
         * @param int $id
         */
        $result = array_map(function (int $id) {
        }, []);

        /** @return list<int> */
        $ids = fn (): array => [];
    }
}"#;
        assert_rule(&RemoveRedundantTags::new().param_only(), source, source);
        assert_rule(&RemoveRedundantTags::new().return_only(), source, source);
    }

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveRedundantTags::new(), source, expected);
    }

    #[test]
    fn removes_both_param_and_return_tags_in_one_docblock() {
        check(
            r##"<?php
class BookingRowBuilder
{
    /**
     * @param RoomReservation $reservation
     * @return RoomReservation
     */
    private function build(RoomReservation $reservation): RoomReservation
    {
    }
}"##,
            r##"<?php
class BookingRowBuilder
{
    private function build(RoomReservation $reservation): RoomReservation
    {
    }
}"##,
        );
    }

    #[test]
    fn removes_param_tags_that_restate_declared_class_types() {
        check(
            r##"<?php
class BookingRowBuilder
{
    /**
     *
     * @param RoomReservation $reservation
     * @param ScopingService $scoping_service
     * @return (int|string|null|Contact|float)[]
     */
    private function buildRow(RoomReservation $reservation, ScopingService $scoping_service)
    {
    }
}"##,
            r##"<?php
class BookingRowBuilder
{
    /**
     *
     * @return (int|string|null|Contact|float)[]
     */
    private function buildRow(RoomReservation $reservation, ScopingService $scoping_service)
    {
    }
}"##,
        );
    }

    #[test]
    fn removes_the_whole_docblock_when_only_useless_param_tags_remain() {
        check(
            r##"<?php
class Handler
{
    /**
     * @param Request $request
     */
    private function handle(Request $request)
    {
    }
}"##,
            r##"<?php
class Handler
{
    private function handle(Request $request)
    {
    }
}"##,
        );
    }

    #[test]
    fn keeps_a_param_tag_that_carries_a_description() {
        let source = r##"<?php
class Handler
{
    /**
     * @param Request $request the incoming request
     */
    private function handle(Request $request)
    {
    }
}"##;
        check(source, source);
    }

    #[test]
    fn keeps_a_param_tag_when_the_parameter_has_no_declared_type() {
        let source = r##"<?php
class Handler
{
    /**
     * @param Request $request
     */
    private function handle($request)
    {
    }
}"##;
        check(source, source);
    }

    #[test]
    fn keeps_a_param_tag_whose_type_differs_from_the_declaration() {
        let source = r##"<?php
class Handler
{
    /**
     * @param Request[] $requests
     */
    private function handle(array $requests)
    {
    }
}"##;
        check(source, source);
    }

    #[test]
    fn removes_a_param_tag_that_restates_a_scalar_type() {
        check(
            r##"<?php
class Counter
{
    /**
     * @param int $count
     * @param string $label
     */
    private function record(int $count, string $label)
    {
    }
}"##,
            r##"<?php
class Counter
{
    private function record(int $count, string $label)
    {
    }
}"##,
        );
    }

    #[test]
    fn removes_a_param_tag_that_restates_a_nullable_type() {
        check(
            r##"<?php
class Handler
{
    /**
     * @param ?Request $request
     */
    private function handle(?Request $request)
    {
    }
}"##,
            r##"<?php
class Handler
{
    private function handle(?Request $request)
    {
    }
}"##,
        );
    }

    #[test]
    fn removes_a_param_tag_whose_union_members_are_reordered() {
        check(
            r##"<?php
class Handler
{
    /**
     * @param string|int $value
     */
    private function handle(int|string $value)
    {
    }
}"##,
            r##"<?php
class Handler
{
    private function handle(int|string $value)
    {
    }
}"##,
        );
    }

    #[test]
    fn removes_a_param_tag_that_spells_nullability_as_a_union() {
        check(
            r##"<?php
class Handler
{
    /**
     * @param Request|null $request
     */
    private function handle(?Request $request)
    {
    }
}"##,
            r##"<?php
class Handler
{
    private function handle(?Request $request)
    {
    }
}"##,
        );
    }

    #[test]
    fn removes_a_param_tag_with_reordered_nullable_union() {
        check(
            r##"<?php
class Handler
{
    /**
     * @param null|Request $request
     */
    private function handle(Request|null $request)
    {
    }
}"##,
            r##"<?php
class Handler
{
    private function handle(Request|null $request)
    {
    }
}"##,
        );
    }

    #[test]
    fn removes_a_return_tag_that_restates_the_declared_class_type() {
        check(
            r##"<?php
class BookingRowBuilder
{
    /**
     * Builds one row.
     *
     * @return RoomReservation
     */
    private function build(): RoomReservation
    {
    }
}"##,
            r##"<?php
class BookingRowBuilder
{
    /**
     * Builds one row.
     */
    private function build(): RoomReservation
    {
    }
}"##,
        );
    }

    #[test]
    fn removes_the_whole_docblock_when_only_the_useless_return_tag_remains() {
        check(
            r##"<?php
class Handler
{
    /**
     * @return void
     */
    public function handle(): void
    {
    }
}"##,
            r##"<?php
class Handler
{
    public function handle(): void
    {
    }
}"##,
        );
    }

    #[test]
    fn removes_a_nullable_tag_written_as_a_union_of_the_declared_shorthand() {
        check(
            r##"<?php
class Repository
{
    /**
     * @return Contact|null
     */
    public function find(): ?Contact
    {
    }
}"##,
            r##"<?php
class Repository
{
    public function find(): ?Contact
    {
    }
}"##,
        );
    }

    #[test]
    fn keeps_a_return_tag_that_carries_a_description() {
        let source = r##"<?php
class Repository
{
    /**
     * @return Contact the freshly loaded contact
     */
    public function find(): Contact
    {
    }
}"##;
        check(source, source);
    }

    #[test]
    fn keeps_a_return_tag_that_says_more_than_the_declared_array_does() {
        let source = r##"<?php
class Repository
{
    /**
     * @return array<string, int>
     */
    public function counts(): array
    {
    }
}"##;
        check(source, source);
    }

    #[test]
    fn keeps_the_return_tag_when_the_method_declares_no_return_type() {
        let source = r##"<?php
class Repository
{
    /**
     * @return Contact
     */
    public function find()
    {
    }
}"##;
        check(source, source);
    }

    #[test]
    fn keeps_other_tags_in_the_docblock() {
        check(
            r##"<?php
class Repository
{
    /**
     * @throws NotFoundException
     * @return Contact
     */
    public function find(): Contact
    {
    }
}"##,
            r##"<?php
class Repository
{
    /**
     * @throws NotFoundException
     */
    public function find(): Contact
    {
    }
}"##,
        );
    }

    #[test]
    fn keeps_a_bare_return_array_that_documents_a_multi_line_shape() {
        let source = r##"<?php
class AccountingService
{
    /**
     * @return array
     *     [
     *         9991 => [
     *             amount: "500.00",
     *             account_id: 9629,
     *         ],
     *     ]
     */
    private function _calculateDebitSplitRatiosForAccountingEntry(): array
    {
    }
}"##;
        check(source, source);
    }

    #[test]
    fn leaves_an_attributed_method_untouched() {
        let source = r##"<?php
class Repository
{
    /**
     * @return Contact
     */
    #[Route('/contact')]
    public function find(): Contact
    {
    }
}"##;
        check(source, source);
    }

    #[test]
    fn removes_a_param_tag_that_names_only_the_variable() {
        check(
            r##"<?php
class Rounder
{
    /**
     * Round the amount.
     *
     * @param $precision
     */
    private function round($precision)
    {
    }
}"##,
            r##"<?php
class Rounder
{
    /**
     * Round the amount.
     */
    private function round($precision)
    {
    }
}"##,
        );
    }

    #[test]
    fn removes_the_whole_docblock_when_only_typeless_param_tags_remain() {
        check(
            r##"<?php
class Handler
{
    /**
     * @param $request
     * @param $response
     */
    private function handle($request, $response)
    {
    }
}"##,
            r##"<?php
class Handler
{
    private function handle($request, $response)
    {
    }
}"##,
        );
    }

    #[test]
    fn keeps_the_blank_line_separating_the_method_from_the_one_above_it() {
        check(
            r##"<?php
class Handler
{
    private function first()
    {
    }

    /**
     * @param $request
     */
    private function handle($request)
    {
    }
}"##,
            r##"<?php
class Handler
{
    private function first()
    {
    }

    private function handle($request)
    {
    }
}"##,
        );
    }

    #[test]
    fn collapses_the_blank_lines_the_dropped_tags_leave_behind() {
        check(
            r##"<?php
class Handler
{
    /**
     * Handle the request.
     *
     * @param $request
     *
     * @param $response
     *
     * @return bool
     */
    private function handle($request, $response)
    {
    }
}"##,
            r##"<?php
class Handler
{
    /**
     * Handle the request.
     *
     * @return bool
     */
    private function handle($request, $response)
    {
    }
}"##,
        );
    }

    #[test]
    fn keeps_a_typeless_param_tag_that_carries_a_description() {
        let source = r##"<?php
class Rounder
{
    /**
     * @param $precision digits to keep
     */
    private function round($precision)
    {
    }
}"##;
        check(source, source);
    }

    #[test]
    fn keeps_a_param_tag_that_states_a_type() {
        let source = r##"<?php
class Handler
{
    /**
     * @param Request[] $requests
     */
    private function handle(array $requests)
    {
    }
}"##;
        check(source, source);
    }

    #[test]
    fn keeps_the_surrounding_tags() {
        check(
            r##"<?php
class Handler
{
    /**
     * @param $request
     * @return bool
     */
    private function handle($request)
    {
    }
}"##,
            r##"<?php
class Handler
{
    /**
     * @return bool
     */
    private function handle($request)
    {
    }
}"##,
        );
    }

    #[test]
    fn leaves_a_docblock_without_param_tags_untouched() {
        let source = r##"<?php
class Handler
{
    /**
     * Handle the request.
     */
    private function handle($request)
    {
    }
}"##;
        check(source, source);
    }

    #[test]
    fn removes_a_nameless_param_tag_and_the_redundant_return_tag_together() {
        check(
            r##"<?php
class Service
{
    /**
     * @param array
     * @return AccountingEntry
     */
    private function createAccountingEntryForPaymentData(array $data): AccountingEntry
    {
    }
}"##,
            r##"<?php
class Service
{
    private function createAccountingEntryForPaymentData(array $data): AccountingEntry
    {
    }
}"##,
        );
    }

    #[test]
    fn keeps_a_nameless_param_tag_when_the_return_tag_it_sits_beside_stays() {
        check(
            r##"<?php
class Service
{
    /**
     * @param array
     * @return AccountingEntry the created entry
     */
    private function createAccountingEntryForPaymentData(array $data): AccountingEntry
    {
    }
}"##,
            r##"<?php
class Service
{
    /**
     * @return AccountingEntry the created entry
     */
    private function createAccountingEntryForPaymentData(array $data): AccountingEntry
    {
    }
}"##,
        );
    }

    #[test]
    fn drops_the_whole_docblock_when_only_a_matching_nameless_tag_remains() {
        check(
            r##"<?php
class Handler
{
    /**
     * @param string
     */
    private function handle(string $name)
    {
    }
}"##,
            r##"<?php
class Handler
{
    private function handle(string $name)
    {
    }
}"##,
        );
    }

    #[test]
    fn keeps_a_nameless_tag_whose_type_no_parameter_declares() {
        let source = r##"<?php
class Handler
{
    /**
     * @param int
     */
    private function handle(string $name)
    {
    }
}"##;
        check(source, source);
    }

    #[test]
    fn leaves_a_nameless_tag_alone_when_the_parameter_is_untyped() {
        let source = r##"<?php
class Handler
{
    /**
     * @param array
     */
    private function handle($data)
    {
    }
}"##;
        check(source, source);
    }

    #[test]
    fn keeps_a_nameless_tag_that_carries_a_trailing_description() {
        let source = r##"<?php
class Handler
{
    /**
     * @param array of payment rows
     */
    private function handle(array $data)
    {
    }
}"##;
        check(source, source);
    }

    #[test]
    fn removes_a_named_param_tag_that_restates_the_declared_native_type() {
        check(
            r##"<?php
class Handler
{
    /**
     * @param array $data
     */
    private function handle(array $data)
    {
    }
}"##,
            r##"<?php
class Handler
{
    private function handle(array $data)
    {
    }
}"##,
        );
    }

    #[test]
    fn matches_nullable_spelling_variants() {
        check(
            r##"<?php
class Handler
{
    /**
     * @param ?Item
     */
    private function handle(Item|null $item)
    {
    }
}"##,
            r##"<?php
class Handler
{
    private function handle(Item|null $item)
    {
    }
}"##,
        );
    }

    #[test]
    fn removes_tags_that_restate_a_fully_qualified_native_type() {
        check(
            r##"<?php
class PeriodChecker
{
    /**
     * @param DateTime $start_date
     * @param DateTime $last_moment_in_period
     * @return bool
     * @throws Exception
     */
    private function checkInDateRange(\DateTime $start_date, \DateTime $last_moment_in_period): bool
    {
    }
}"##,
            r##"<?php
class PeriodChecker
{
    /**
     * @throws Exception
     */
    private function checkInDateRange(\DateTime $start_date, \DateTime $last_moment_in_period): bool
    {
    }
}"##,
        );
    }

    #[test]
    fn removes_a_param_tag_that_spells_the_type_fully_qualified_against_a_bare_native_type() {
        check(
            r##"<?php
class Handler
{
    /**
     * @param \DateTime $when
     */
    private function handle(DateTime $when)
    {
    }
}"##,
            r##"<?php
class Handler
{
    private function handle(DateTime $when)
    {
    }
}"##,
        );
    }

    #[test]
    fn removes_tags_that_spell_an_imported_type_as_a_fully_qualified_name() {
        check(
            r##"<?php
use FOS\UserBundle\Model\UserInterface;
use Symfony\Component\HttpFoundation\Response;

class Authenticator
{
    /**
     * Authenticate a user with Symfony Security
     *
     * @param \FOS\UserBundle\Model\UserInterface        $user
     * @param \Symfony\Component\HttpFoundation\Response $response
     */
    protected function authenticateUser(UserInterface $user, Response $response): void
    {
    }
}"##,
            r##"<?php
use FOS\UserBundle\Model\UserInterface;
use Symfony\Component\HttpFoundation\Response;

class Authenticator
{
    /**
     * Authenticate a user with Symfony Security
     */
    protected function authenticateUser(UserInterface $user, Response $response): void
    {
    }
}"##,
        );
    }

    #[test]
    fn keeps_a_param_tag_whose_qualified_type_differs_from_the_imported_native_type() {
        let source = r##"<?php
namespace MauticPlugin\MauticTagManagerBundle\Controller;

use Mautic\LeadBundle\Entity\Tag;

class TagController
{
    /**
     * @param \MauticPlugin\MauticTagManagerBundle\Entity\Tag $tag
     */
    private function modify(Tag $tag): void
    {
    }
}"##;
        check(source, source);
    }

    #[test]
    fn removes_a_param_tag_whose_qualified_type_matches_the_imported_native_type() {
        check(
            r##"<?php
namespace App\Controller;

use App\Entity\Tag;

class TagController
{
    /**
     * @param \App\Entity\Tag $tag
     */
    private function modify(Tag $tag): void
    {
    }
}"##,
            r##"<?php
namespace App\Controller;

use App\Entity\Tag;

class TagController
{
    private function modify(Tag $tag): void
    {
    }
}"##,
        );
    }

    #[test]
    fn keeps_a_return_tag_whose_qualified_type_differs_from_the_imported_native_type() {
        let source = r##"<?php
namespace App\Controller;

use App\Entity\Tag;

class TagController
{
    /**
     * @return \App\Legacy\Tag
     */
    private function find(): Tag
    {
    }
}"##;
        check(source, source);
    }

    #[test]
    fn keeps_a_nameless_param_tag_whose_qualified_type_differs_from_the_imported_native_type() {
        let source = r##"<?php
namespace App\Controller;

use App\Entity\Tag;

class TagController
{
    /**
     * @param \App\Legacy\Tag
     */
    private function modify(Tag $tag): void
    {
    }
}"##;
        check(source, source);
    }

    #[test]
    fn removes_a_return_tag_restating_the_native_type_of_a_function() {
        check(
            r##"<?php
/**
 * @return stdClass
 */
function create(): stdClass
{
}"##,
            r##"<?php
function create(): stdClass
{
}"##,
        );
    }

    #[test]
    fn removes_a_mixed_return_tag_over_a_native_type() {
        check(
            r##"<?php
class Factory
{
    /**
     * @return mixed
     */
    public function create(): stdClass
    {
    }
}"##,
            r##"<?php
class Factory
{
    public function create(): stdClass
    {
    }
}"##,
        );
    }

    #[test]
    fn removes_a_void_return_tag_over_a_native_type() {
        check(
            r##"<?php
class Builder
{
    /**
     * @return void
     */
    public function withName(): self
    {
    }
}"##,
            r##"<?php
class Builder
{
    public function withName(): self
    {
    }
}"##,
        );
    }

    #[test]
    fn removes_any_return_tag_over_a_native_void_or_never() {
        check(
            r##"<?php
class Thrower
{
    /**
     * @return int|string
     */
    public function fail(): void
    {
    }

    /**
     * @return stdClass
     */
    public function stop(): never
    {
    }
}"##,
            r##"<?php
class Thrower
{
    public function fail(): void
    {
    }

    public function stop(): never
    {
    }
}"##,
        );
    }

    #[test]
    fn keeps_a_never_return_tag_over_a_native_void() {
        let source = r##"<?php
class Thrower
{
    /**
     * @return never
     */
    public function fail(): void
    {
    }
}"##;
        check(source, source);
    }

    #[test]
    fn keeps_a_never_alias_return_tag_over_a_native_void() {
        for alias in ["no-return", "noreturn", "never-return", "never-returns"] {
            let source = format!("<?php\n/**\n * @return {alias}\n */\nfunction fail(): void\n{{\n}}");
            assert_rule(&RemoveRedundantTags::new().return_only(), &source, &source);
        }
    }

    #[test]
    fn keeps_a_static_return_tag_over_the_class_name() {
        let source = r#"<?php
class Parameter
{
    /**
     * @return static
     */
    public static function create(): Parameter
    {
    }

    /**
     * @return static|null
     */
    public static function find(): ?Parameter
    {
    }

    /**
     * @return static
     */
    public static function either(): Parameter|static
    {
    }
}"#;
        assert_rule(&RemoveRedundantTags::new().return_only(), source, source);
        assert_rule(
            &RemoveRedundantTags::new().return_only(),
            &source.replace("class Parameter", "final class Parameter"),
            r#"<?php
final class Parameter
{
    /**
     * @return static
     */
    public static function create(): Parameter
    {
    }

    /**
     * @return static|null
     */
    public static function find(): ?Parameter
    {
    }

    public static function either(): Parameter|static
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_generic_return_tag_over_a_native_void() {
        let source = r##"<?php
class Thrower
{
    /**
     * @return array<int>
     */
    public function fail(): void
    {
    }
}"##;
        check(source, source);
    }

    #[test]
    fn removes_a_nullable_return_tag_over_the_same_non_nullable_native_type() {
        check(
            r##"<?php
class Factory
{
    /**
     * @return stdClass|null
     */
    public function create(): stdClass
    {
    }
}"##,
            r##"<?php
class Factory
{
    public function create(): stdClass
    {
    }
}"##,
        );
    }

    #[test]
    fn keeps_a_lone_null_return_tag_over_a_nullable_native_type() {
        let source = r##"<?php
class Factory
{
    /**
     * @return null
     */
    public function create(): ?int
    {
    }
}"##;
        check(source, source);
    }

    #[test]
    fn keeps_a_static_return_tag_over_self_in_a_final_class() {
        let source = r##"<?php
final class Registry
{
    /**
     * @return static
     */
    public static function resolve(): self
    {
    }
}"##;
        check(source, source);
    }

    #[test]
    fn removes_a_static_return_tag_over_static_in_a_final_class() {
        check(
            r##"<?php
final class Registry
{
    /**
     * @return static
     */
    public static function resolve(): static
    {
    }
}"##,
            r##"<?php
final class Registry
{
    public static function resolve(): static
    {
    }
}"##,
        );
    }

    #[test]
    fn keeps_a_static_return_tag_over_self_in_a_non_final_class_or_a_trait() {
        let source = r##"<?php
class Registry
{
    /**
     * @return static
     */
    public static function resolve(): self
    {
    }
}

trait RegistryTrait
{
    /**
     * @return static
     */
    public static function resolve(): self
    {
    }
}"##;
        check(source, source);
    }

    #[test]
    fn removes_a_param_union_of_the_native_interface_and_its_implementer() {
        check(
            r##"<?php
interface Shape {}
class Circle implements Shape {}
class Canvas
{
    /**
     * @param Circle|Shape $shape
     */
    public function draw(Shape $shape)
    {
    }
}"##,
            r##"<?php
interface Shape {}
class Circle implements Shape {}
class Canvas
{
    public function draw(Shape $shape)
    {
    }
}"##,
        );
    }

    #[test]
    fn keeps_a_param_union_with_a_class_outside_the_native_type() {
        let source = r##"<?php
interface Shape {}
class Square {}
class Canvas
{
    /**
     * @param Square|Shape $shape
     */
    public function draw(Shape $shape)
    {
    }
}"##;
        check(source, source);
    }
}
