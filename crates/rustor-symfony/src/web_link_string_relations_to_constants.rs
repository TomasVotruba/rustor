//! Turns the string relations given to a WebLink Link into its REL_* constants - port of Rector's
//! WebLinkStringRelationsToConstantsRector.
//!
//! Rector reads the constants the installed Link declares; without the vendor code, the constants of the current Link
//! are listed here.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::string_value;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::funccall::adopt_leading_trivia;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{self, Resolver, Scope};
use rustor_base::rule::internal::snippet::parse_expression;
use rustor_base::rule::internal::symfony::{is_instance_of_across_assignments, local_assigned_values};

const LINK: &str = "Symfony\\Component\\WebLink\\Link";

/// The constant of a relation that does not follow the uppercase pattern.
fn exact_constant(relation: &str) -> Option<&'static str> {
    match relation {
        "openid2.local_id" => Some("REL_OPENID_2_LOCAL_ID"),
        "openid2.provider" => Some("REL_OPENID_2_PROVIDER"),
        "p3pv1" => Some("REL_P_3_PV_1"),
        _ => None,
    }
}

/// The REL_* constants the current Link declares.
const CONSTANTS: &[&str] = &[
    "REL_ABOUT",
    "REL_ACL",
    "REL_ALTERNATE",
    "REL_AMPHTML",
    "REL_APPENDIX",
    "REL_APPLE_TOUCH_ICON",
    "REL_APPLE_TOUCH_STARTUP_IMAGE",
    "REL_ARCHIVES",
    "REL_AUTHOR",
    "REL_BLOCKED_BY",
    "REL_BOOKMARK",
    "REL_CANONICAL",
    "REL_CHAPTER",
    "REL_CITE_AS",
    "REL_COLLECTION",
    "REL_CONTENTS",
    "REL_CONVERTEDFROM",
    "REL_COPYRIGHT",
    "REL_CREATE_FORM",
    "REL_CURRENT",
    "REL_DESCRIBEDBY",
    "REL_DESCRIBES",
    "REL_DISCLOSURE",
    "REL_DNS_PREFETCH",
    "REL_DUPLICATE",
    "REL_EDIT",
    "REL_EDIT_FORM",
    "REL_EDIT_MEDIA",
    "REL_ENCLOSURE",
    "REL_EXTERNAL",
    "REL_FIRST",
    "REL_GLOSSARY",
    "REL_HELP",
    "REL_HOSTS",
    "REL_HUB",
    "REL_ICON",
    "REL_INDEX",
    "REL_INTERVALAFTER",
    "REL_INTERVALBEFORE",
    "REL_INTERVALCONTAINS",
    "REL_INTERVALDISJOINT",
    "REL_INTERVALDURING",
    "REL_INTERVALEQUALS",
    "REL_INTERVALFINISHEDBY",
    "REL_INTERVALFINISHES",
    "REL_INTERVALIN",
    "REL_INTERVALMEETS",
    "REL_INTERVALMETBY",
    "REL_INTERVALOVERLAPPEDBY",
    "REL_INTERVALOVERLAPS",
    "REL_INTERVALSTARTEDBY",
    "REL_INTERVALSTARTS",
    "REL_ITEM",
    "REL_LAST",
    "REL_LATEST_VERSION",
    "REL_LICENSE",
    "REL_LINKSET",
    "REL_LRDD",
    "REL_MANIFEST",
    "REL_MASK_ICON",
    "REL_MEDIA_FEED",
    "REL_MEMENTO",
    "REL_MERCURE",
    "REL_MICROPUB",
    "REL_MODULEPRELOAD",
    "REL_MONITOR",
    "REL_MONITOR_GROUP",
    "REL_NEXT",
    "REL_NEXT_ARCHIVE",
    "REL_NOFOLLOW",
    "REL_NOOPENER",
    "REL_NOREFERRER",
    "REL_OPENER",
    "REL_OPENID_2_LOCAL_ID",
    "REL_OPENID_2_PROVIDER",
    "REL_ORIGINAL",
    "REL_P_3_PV_1",
    "REL_PAYMENT",
    "REL_PINGBACK",
    "REL_PRECONNECT",
    "REL_PREDECESSOR_VERSION",
    "REL_PREFETCH",
    "REL_PRELOAD",
    "REL_PRERENDER",
    "REL_PREV",
    "REL_PREV_ARCHIVE",
    "REL_PREVIEW",
    "REL_PREVIOUS",
    "REL_PRIVACY_POLICY",
    "REL_PROFILE",
    "REL_PUBLICATION",
    "REL_RELATED",
    "REL_REPLIES",
    "REL_RESTCONF",
    "REL_RULEINPUT",
    "REL_SEARCH",
    "REL_SECTION",
    "REL_SELF",
    "REL_SERVICE",
    "REL_SERVICE_DESC",
    "REL_SERVICE_DOC",
    "REL_SERVICE_META",
    "REL_SIPTRUNKINGCAPABILITY",
    "REL_SPONSORED",
    "REL_START",
    "REL_STATUS",
    "REL_STYLESHEET",
    "REL_SUBSECTION",
    "REL_SUCCESSOR_VERSION",
    "REL_SUNSET",
    "REL_TAG",
    "REL_TERMS_OF_SERVICE",
    "REL_TIMEGATE",
    "REL_TIMEMAP",
    "REL_TYPE",
    "REL_UGC",
    "REL_UP",
    "REL_VERSION_HISTORY",
    "REL_VIA",
    "REL_WEBMENTION",
    "REL_WORKING_COPY",
    "REL_WORKING_COPY_OF",
];

/// The methods returning a modified copy of the Link, lowercased.
const COPY_METHODS: &[&str] = &["withhref", "withrel", "withoutrel", "withattribute", "withoutattribute"];

/// Turns `new Link('preload', $href)` into `new Link(\Symfony\Component\WebLink\Link::REL_PRELOAD, $href)`, and the
/// same for withRel() and withoutRel().
#[derive(Default)]
pub struct WebLinkStringRelationsToConstants {
    class_registry: Option<Arc<Registry>>,
}

impl WebLinkStringRelationsToConstants {
    /// Proves Link subclasses declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        WebLinkStringRelationsToConstants {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for WebLinkStringRelationsToConstants {
    fn name(&self) -> &'static str {
        "symfony-web-link-string-relations-to-constants"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        // the constant of each first argument to rewrite, by argument address
        let mut constants: HashMap<usize, String> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let call_arguments = match node {
                    Node::ExprNew(typed) => {
                        if !is_instance_of_across_assignments(&resolver, node, scope, &[LINK]) {
                            return;
                        }
                        typed.args.as_deref()
                    }
                    Node::ExprMethodCall(typed) => {
                        let Some(name) = identifier_name(typed.method.as_ref()) else {
                            return;
                        };
                        if !name.eq_ignore_ascii_case("withRel") && !name.eq_ignore_ascii_case("withoutRel") {
                            return;
                        }
                        if !typed
                            .var
                            .as_ref()
                            .is_some_and(|var| is_link(&resolver, var, scope, &mut HashSet::new()))
                        {
                            return;
                        }
                        typed.args.as_deref()
                    }
                    _ => return,
                };
                let Some(first @ Node::Argument(argument)) = call_arguments.unwrap_or_default().first() else {
                    return;
                };
                if argument.name.is_some() || argument.variadic_tkn.is_some() {
                    return;
                }
                if let Some(constant) = argument.expr.as_ref().and_then(relation_constant) {
                    constants.insert(node_address(first), constant);
                }
            });
        }
        if constants.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Some(constant) = constants.get(&node_address(node)) else {
                return true;
            };
            let Node::Argument(argument) = node else {
                return true;
            };
            let Some(mut fetch) = parse_expression(arena, &format!("\\{LINK}::{constant}")) else {
                return true;
            };
            if let Some(old) = argument.expr.as_ref() {
                adopt_leading_trivia(arena, &mut fetch, old);
            }
            argument.expr = Some(fetch);
            changed = true;
            true
        });
        changed
    }
}

/// The Link constant of a string relation, when Link declares it.
fn relation_constant(expr: &Node<'_>) -> Option<String> {
    let relation = String::from_utf8(string_value(expr)?).ok()?;
    let constant = exact_constant(&relation)
        .map(str::to_string)
        .unwrap_or_else(|| format!("REL_{}", relation.replace('-', "_").to_uppercase()));
    CONSTANTS.contains(&constant.as_str()).then_some(constant)
}

/// Proves a Link: its type, a copy method called on a Link, or a local variable only ever assigned one of those.
fn is_link<'t, 'a>(
    resolver: &Resolver<'t, 'a, '_>,
    expr: &Node<'_>,
    scope: &Scope<'t, 'a>,
    seen: &mut HashSet<String>,
) -> bool {
    if is_instance_of_across_assignments(resolver, expr, scope, &[LINK]) {
        return true;
    }
    match expr {
        Node::ExprBrackets(typed) => typed
            .expr
            .as_ref()
            .is_some_and(|inner| is_link(resolver, inner, scope, seen)),
        Node::ExprClone(typed) => typed
            .expr
            .as_ref()
            .is_some_and(|inner| is_link(resolver, inner, scope, seen)),
        Node::ExprMethodCall(typed) => {
            identifier_name(typed.method.as_ref())
                .is_some_and(|name| COPY_METHODS.contains(&name.to_lowercase().as_str()))
                && typed
                    .var
                    .as_ref()
                    .is_some_and(|var| is_link(resolver, var, scope, seen))
        }
        Node::ExprVariable(typed) => {
            let Some(name) = identifier_name(typed.name.as_ref()) else {
                return false;
            };
            if !seen.insert(name.to_string()) {
                // a value read back from the variable adds no type of its own
                return true;
            }
            let Some(values) = local_assigned_values(None, scope.function, name) else {
                return false;
            };
            !values.is_empty() && values.iter().all(|value| is_link(resolver, value, scope, seen))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::WebLinkStringRelationsToConstants;
    use rustor_base::testing::assert_rule;

    #[test]
    fn turns_relations_into_constants() {
        assert_rule(
            &WebLinkStringRelationsToConstants::default(),
            r#"<?php
use Symfony\Component\WebLink\Link;
function run()
{
    $link1 = new Link('preload', 'https://example.com');
    $link3 = (new Link('alternate', 'https://example.com'))->withRel('next');
    $link4 = $link3->withoutRel('dns-prefetch');
    $link5 = $link4->withRel('mercure');
}"#,
            r#"<?php
use Symfony\Component\WebLink\Link;
function run()
{
    $link1 = new Link(\Symfony\Component\WebLink\Link::REL_PRELOAD, 'https://example.com');
    $link3 = (new Link(\Symfony\Component\WebLink\Link::REL_ALTERNATE, 'https://example.com'))->withRel(\Symfony\Component\WebLink\Link::REL_NEXT);
    $link4 = $link3->withoutRel(\Symfony\Component\WebLink\Link::REL_DNS_PREFETCH);
    $link5 = $link4->withRel(\Symfony\Component\WebLink\Link::REL_MERCURE);
}"#,
        );
    }

    #[test]
    fn leaves_unknown_and_dynamic_relations_untouched_turns_later_ones() {
        assert_rule(
            &WebLinkStringRelationsToConstants::default(),
            r#"<?php
use Symfony\Component\WebLink\Link;
function run(string $dynamicRelation)
{
    $link = new Link('made-up-relation-string', 'https://example.com');
    $link = $link->withRel('about');
    $link = $link->withRel($dynamicRelation);
    $otherClass = new \stdClass();
    $otherClass->withRel('preload');
}"#,
            r#"<?php
use Symfony\Component\WebLink\Link;
function run(string $dynamicRelation)
{
    $link = new Link('made-up-relation-string', 'https://example.com');
    $link = $link->withRel(\Symfony\Component\WebLink\Link::REL_ABOUT);
    $link = $link->withRel($dynamicRelation);
    $otherClass = new \stdClass();
    $otherClass->withRel('preload');
}"#,
        );
    }
}
