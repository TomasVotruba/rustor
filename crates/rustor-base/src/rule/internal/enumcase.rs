//! Proves the magic `Foo::CASE()` calls of a MyCLabs or Spatie enum, so the rules migrating to native enums
//! can turn them into `\Foo::CASE` case fetches.

use php_parser::ast::{Arena, ExprClassConstFetch, ExprStaticCall, IntoNode, Node};

use super::nodeutil::{fully_qualified_name, identifier_name, text};
use super::nodewalk::leading_token;
use super::objecttype::{Resolver, Scope};
use super::tokens;
use crate::classresolver::Registry;

/// Answers for one file which static calls are magic enum case calls.
pub struct Prover<'p, 't, 'a, 'r> {
    resolver: &'p Resolver<'t, 'a, 'r>,
    registry: Option<&'p Registry>,
    base: &'p str,
    /// The static methods the library itself declares.
    omitted: &'p [&'p str],
}

impl<'p, 't, 'a, 'r> Prover<'p, 't, 'a, 'r> {
    pub fn new(
        resolver: &'p Resolver<'t, 'a, 'r>,
        registry: Option<&'p Registry>,
        base: &'p str,
        omitted: &'p [&'p str],
    ) -> Self {
        Prover {
            resolver,
            registry,
            base,
            omitted,
        }
    }

    /// Whether every class the object may be is base or a subtype.
    pub fn is_enum(&self, expr: &Node<'_>, scope: &Scope<'t, 'a>) -> bool {
        self.resolver
            .object_types(expr, scope)
            .is_some_and(|types| self.resolver.all_subtypes(&types, self.base))
    }

    /// Matches `Foo::NAME()` - no argument, Foo a project class proven a subtype of the base - as a call the
    /// library answers through __callStatic: NAME is no library method and no method declared along Foo's
    /// project ancestry, and nothing there overrides __callStatic. Returns Foo and NAME.
    pub fn magic_call(&self, node: &Node<'_>, scope: &Scope<'t, 'a>) -> Option<(String, String)> {
        let Node::ExprStaticCall(call) = node else {
            return None;
        };
        let registry = self.registry?;
        if call.args.as_deref().is_some_and(|arguments| !arguments.is_empty()) {
            return None;
        }
        let name = identifier_name(call.call.as_ref())?;
        if self.omitted.iter().any(|omitted| omitted.eq_ignore_ascii_case(name)) {
            return None;
        }
        let class = call.class.as_ref()?;
        if keyword(class).as_deref() == Some("parent") {
            return None;
        }
        let types = self.resolver.class_types(class, scope)?;
        let [class_name] = types.as_slice() else {
            return None;
        };
        let class_name = class_name.strip_prefix('\\').unwrap_or(class_name);
        if class_name.eq_ignore_ascii_case(self.base)
            || !registry.is_unique(class_name)
            || !self.resolver.is_subtype(class_name, self.base)
        {
            return None;
        }
        if self.declares(registry, class_name, name) || self.declares(registry, class_name, "__callStatic") {
            return None;
        }
        Some((class_name.to_string(), name.to_string()))
    }

    /// Whether Foo or a project ancestor declares a constructor, or the registry cannot tell.
    pub fn has_own_constructor(&self, class_name: &str) -> bool {
        match self.registry {
            Some(registry) => !registry.is_unique(class_name) || self.declares(registry, class_name, "__construct"),
            None => true,
        }
    }

    fn declares(&self, registry: &Registry, class_name: &str, method_name: &str) -> bool {
        [method_name.to_string(), method_name.to_lowercase()]
            .iter()
            .any(|spelling| {
                registry.inherits_visible_method(class_name, spelling).0
                    || registry.lookup_method_parameter_names(class_name, spelling).is_some()
            })
    }
}

/// Builds the `\Foo::NAME` fetch standing in for a magic call, keeping `self` and `static` as written. The
/// class, `::` and name are moved out of the call; none when its name is no identifier.
pub fn case_fetch<'a>(
    arena: &'a Arena,
    call: &mut ExprStaticCall<'a>,
    class_name: &str,
    case_name: &str,
) -> Option<Node<'a>> {
    let Some(Node::Identifier(identifier)) = call.call.as_mut() else {
        return None;
    };
    let value: &'a str = arena.alloc_str(case_name);
    identifier.value = Some(value.as_bytes());
    if let Some(token) = identifier.identifier_tkn {
        identifier.identifier_tkn = Some(tokens::with_value(arena, token, case_name));
    }

    let mut class = call.class.take();
    if !class.as_ref().is_some_and(is_self_or_static) {
        let trivia = class
            .as_ref()
            .and_then(leading_token)
            .and_then(|leading| leading.free_floating);
        class = Some(fully_qualified_name(arena, class_name, trivia));
    }
    Some(
        ExprClassConstFetch {
            class,
            double_colon_tkn: call.double_colon_tkn,
            r#const: call.call.take(),
            ..Default::default()
        }
        .node(arena),
    )
}

fn is_self_or_static(class: &Node<'_>) -> bool {
    matches!(keyword(class).as_deref(), Some("self" | "static"))
}

/// The lowercased text of a one-word class reference.
fn keyword(class: &Node<'_>) -> Option<String> {
    match class {
        Node::Identifier(identifier) => Some(text(identifier.value).to_lowercase()),
        Node::Name(name) => match name.parts.as_deref() {
            Some([Node::NamePart(part)]) => Some(text(part.value).to_lowercase()),
            _ => None,
        },
        _ => None,
    }
}
