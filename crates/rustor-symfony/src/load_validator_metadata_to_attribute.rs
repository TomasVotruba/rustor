//! Moves the constraints a loadValidatorMetadata() method registers to attributes - port of rector-symfony's
//! LoadValidatorMetadataToAttributeRector.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{ExprNew, Node, StmtClass};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::doctrineannotation::{append_groups, parse_attribute};
use rustor_base::rule::internal::nodeutil::{has_attribute, identifier_name};
use rustor_base::rule::internal::nodewalk::{comment_text, inspect, inspect_mut, remove_statements, token_text};
use rustor_base::rule::internal::phpstring;
use rustor_base::rule::internal::symfony::{is_constant_expression, is_name, print_node};

const CONSTRAINT_CLASS: &str = "symfony\\component\\validator\\constraint";
const CALLBACK_CLASS: &str = "Symfony\\Component\\Validator\\Constraints\\Callback";

const TARGET_CLASS: u32 = 1;
const TARGET_METHOD: u32 = 4;
const TARGET_PROPERTY: u32 = 8;
const REPEATABLE_FLAGS: u32 = 64;

/// Turns `$metadata->addPropertyConstraint('city', new Assert\NotBlank())` in a static loadValidatorMetadata() into
/// `#[Assert\NotBlank]` on the $city property; addGetterConstraint() goes to the get/is/has getter and
/// addConstraint() to the class. The options array becomes named arguments. The method goes once every statement
/// moved.
///
/// The constraint class is read from the collected sources for its #[Attribute] targets and its constructor, so an
/// unknown constraint stays in the method. Unlike Rector, a constraint is not moved before PHP 8.0, nor onto a
/// property list declaring several properties, nor twice onto one target unless it is repeatable.
#[derive(Default)]
pub struct LoadValidatorMetadataToAttribute {
    php_version: Option<Version>,
    collector: Option<Arc<Collector>>,
}

impl LoadValidatorMetadataToAttribute {
    /// Reads the constraint classes collected from the project.
    pub fn with_collector(php_version: Option<Version>, collector: Option<Arc<Collector>>) -> Self {
        LoadValidatorMetadataToAttribute { php_version, collector }
    }
}

/// Where a constraint goes: the class itself or the class member at the index.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Target {
    Class,
    Member(usize),
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Class,
    Getter,
    Property,
}

struct ConstraintCall<'t, 'a> {
    kind: Kind,
    /// The property name, empty for addConstraint().
    name: String,
    new: &'t ExprNew<'a>,
}

/// What to change in one class.
struct Plan<'a> {
    groups: Vec<(Target, Node<'a>)>,
    /// The index of the loadValidatorMetadata() method, when every statement of it moved.
    remove_method: Option<usize>,
    method: usize,
    moved: HashSet<usize>,
}

impl Rule for LoadValidatorMetadataToAttribute {
    fn name(&self) -> &'static str {
        "load-validator-metadata-to-attribute"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["loadvalidatormetadata"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return false;
        }
        let mut plans: HashMap<usize, Plan<'a>> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let own_collector;
            let collector = match self.collector.as_deref() {
                Some(collector) => collector,
                None => {
                    let mut collector = Collector::new();
                    collector.collect(tree);
                    own_collector = collector;
                    &own_collector
                }
            };
            inspect(tree, &mut |node| {
                if let Node::StmtClass(class) = node
                    && let Some(plan) = self.plan_class(context, class, collector)
                {
                    plans.insert(node_address(node), plan);
                }
                true
            });
        }
        if plans.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let Some(plan) = plans.remove(&node_address(node)) else {
                return true;
            };
            for (target, group) in plan.groups {
                match target {
                    Target::Class => append_groups(arena, node, vec![group]),
                    Target::Member(index) => {
                        if let Node::StmtClass(class) = node
                            && let Some(member) = class.stmts.as_mut().and_then(|stmts| stmts.get_mut(index))
                        {
                            append_groups(arena, member, vec![group]);
                        }
                    }
                }
            }
            let Node::StmtClass(class) = node else {
                return true;
            };
            let Some(stmts) = class.stmts.as_mut() else {
                return true;
            };
            if let Some(method_index) = plan.remove_method {
                let mut index = 0;
                remove_statements(arena, stmts, &mut |_| {
                    index += 1;
                    index - 1 == method_index
                });
                return true;
            }
            if let Some(Node::StmtClassMethod(method)) = stmts.get_mut(plan.method)
                && let Some(Node::StmtStmtList(body)) = method.stmt.as_mut()
                && let Some(body_stmts) = body.stmts.as_mut()
            {
                let mut index = 0;
                remove_statements(arena, body_stmts, &mut |_| {
                    index += 1;
                    plan.moved.contains(&(index - 1))
                });
            }
            true
        });
        true
    }
}

impl LoadValidatorMetadataToAttribute {
    fn plan_class<'a>(
        &self,
        context: &FileContext<'a>,
        class: &StmtClass<'a>,
        collector: &Collector,
    ) -> Option<Plan<'a>> {
        let members = class.stmts.as_deref().unwrap_or_default();
        for (method_index, statement) in members.iter().enumerate() {
            let Node::StmtClassMethod(method) = statement else {
                continue;
            };
            if !method
                .name
                .as_ref()
                .is_some_and(|name| token_text(name).eq_ignore_ascii_case("loadValidatorMetadata"))
            {
                continue;
            }
            let Some(Node::StmtStmtList(body)) = method.stmt.as_ref() else {
                return None;
            };
            let body_stmts = body.stmts.as_deref().unwrap_or_default();
            if has_closure_callback(body_stmts) {
                return None;
            }
            let mut moved = HashSet::new();
            let mut added: HashMap<Target, HashSet<String>> = HashMap::new();
            let mut groups = Vec::new();
            for (index, method_statement) in body_stmts.iter().enumerate() {
                let Some(call) = match_constraint_call(method_statement) else {
                    continue;
                };
                if let Some(moved_group) = self.move_constraint(context, class, &call, &mut added, collector) {
                    groups.push(moved_group);
                    moved.insert(index);
                }
            }
            if moved.is_empty() {
                return None;
            }
            let remove_method = (moved.len() == body_stmts.len()).then_some(method_index);
            return Some(Plan {
                groups,
                remove_method,
                method: method_index,
                moved,
            });
        }
        None
    }

    fn move_constraint<'a>(
        &self,
        context: &FileContext<'a>,
        class: &StmtClass<'a>,
        call: &ConstraintCall<'_, 'a>,
        added: &mut HashMap<Target, HashSet<String>>,
        collector: &Collector,
    ) -> Option<(Target, Node<'a>)> {
        let constraint = self.resolve_constraint_class(call.new, collector)?;
        let flags = collector.attribute_flags(&constraint)?;
        let (target, attribute_groups) = match call.kind {
            Kind::Class => {
                if flags & TARGET_CLASS == 0 {
                    return None;
                }
                (Target::Class, class.attr_groups.as_deref())
            }
            Kind::Getter => {
                if flags & TARGET_METHOD == 0 {
                    return None;
                }
                let index = find_getter(class, &call.name)?;
                let Some(Node::StmtClassMethod(method)) = class.stmts.as_deref().and_then(|stmts| stmts.get(index))
                else {
                    return None;
                };
                (Target::Member(index), method.attr_groups.as_deref())
            }
            Kind::Property => {
                if flags & TARGET_PROPERTY == 0 {
                    return None;
                }
                let index = find_property(class, &call.name)?;
                let Some(Node::StmtPropertyList(property_list)) =
                    class.stmts.as_deref().and_then(|stmts| stmts.get(index))
                else {
                    return None;
                };
                (Target::Member(index), property_list.attr_groups.as_deref())
            }
        };
        let key = constraint.to_lowercase();
        let repeated = added.get(&target).is_some_and(|names| names.contains(&key))
            || has_attribute(attribute_groups.unwrap_or_default(), &constraint);
        if flags & REPEATABLE_FLAGS == 0 && repeated {
            return None;
        }
        let arguments = attribute_arguments(call.new)?;
        let mut text = format!("\\{constraint}");
        if !arguments.is_empty() {
            text.push_str(&format!("({})", arguments.join(", ")));
        }
        let group = parse_attribute(context.arena, &text)?;
        added.entry(target).or_default().insert(key);
        Some((target, group))
    }

    /// Names the constraint of a `new` whose arguments an attribute can hold; with arguments, the class must
    /// declare a constructor of its own, as the options of one inheriting Constraint's are no parameters.
    fn resolve_constraint_class(&self, new: &ExprNew<'_>, collector: &Collector) -> Option<String> {
        let arguments = new.args.as_deref().unwrap_or_default();
        for argument in arguments {
            let Node::Argument(argument) = argument else {
                return None;
            };
            if argument.variadic_tkn.is_some()
                || argument.placeholder_tkn.is_some()
                || argument.ampersand_tkn.is_some()
                || !argument.expr.as_ref().is_some_and(|expr| self.is_constant(expr))
            {
                return None;
            }
        }
        let class = new.class.as_ref()?;
        if !matches!(
            class,
            Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)
        ) {
            return None;
        }
        let resolved = resolved_name(class).unwrap_or_default();
        let constraint = resolved.strip_prefix('\\').unwrap_or(resolved);
        if constraint.is_empty() {
            return None;
        }
        if !arguments.is_empty() {
            let declaring = collector.declaring_class(constraint, "__construct")?;
            if declaring.is_empty() || declaring == CONSTRAINT_CLASS {
                return None;
            }
        }
        Some(constraint.to_string())
    }

    /// Whether PHP accepts the expression as an attribute argument.
    fn is_constant(&self, expr: &Node<'_>) -> bool {
        let constant = |node: &Option<Node<'_>>| node.as_ref().is_some_and(|node| self.is_constant(node));
        match expr {
            Node::ScalarString(_)
            | Node::ScalarLnumber(_)
            | Node::ScalarDnumber(_)
            | Node::ScalarMagicConstant(_)
            | Node::ExprConstFetch(_) => true,
            Node::ScalarHeredoc(_) | Node::ExprClassConstFetch(_) => is_constant_expression(expr),
            Node::ExprArray(array) => {
                let items = array.items.as_deref().unwrap_or_default();
                items.iter().enumerate().all(|(index, item)| {
                    let Node::ExprArrayItem(item) = item else {
                        return false;
                    };
                    if item.val.is_none() {
                        // the empty slot after a trailing comma
                        return index == items.len() - 1;
                    }
                    if item.ampersand_tkn.is_some() || item.ellipsis_tkn.is_some() {
                        return false;
                    }
                    (item.key.is_none() || constant(&item.key)) && constant(&item.val)
                })
            }
            Node::ExprNew(new) => {
                // new in an attribute argument needs PHP 8.1
                if self
                    .php_version
                    .is_some_and(|version| version.less(&Version::new(8, 1)))
                {
                    return false;
                }
                if !matches!(
                    new.class,
                    Some(Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_))
                ) {
                    return false;
                }
                new.args.iter().flatten().all(|argument| {
                    matches!(argument, Node::Argument(argument)
                        if argument.variadic_tkn.is_none()
                            && argument.placeholder_tkn.is_none()
                            && constant(&argument.expr))
                })
            }
            Node::ExprBrackets(typed) => constant(&typed.expr),
            Node::ExprUnaryMinus(typed) => constant(&typed.expr),
            Node::ExprUnaryPlus(typed) => constant(&typed.expr),
            Node::ExprBitwiseNot(typed) => constant(&typed.expr),
            Node::ExprBooleanNot(typed) => constant(&typed.expr),
            Node::ExprTernary(typed) => {
                constant(&typed.cond)
                    && constant(&typed.if_false)
                    && (typed.if_true.is_none() || constant(&typed.if_true))
            }
            Node::ExprArrayDimFetch(typed) => typed.dim.is_some() && constant(&typed.var) && constant(&typed.dim),
            _ => binary_operands(expr).is_some_and(|(left, right)| constant(left) && constant(right)),
        }
    }
}

/// Reads `$any->addConstraint(new X(...))`, `->addGetterConstraint('name', new X(...))` or
/// `->addPropertyConstraint('name', new X(...))` as a statement of its own.
fn match_constraint_call<'t, 'a>(statement: &'t Node<'a>) -> Option<ConstraintCall<'t, 'a>> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprMethodCall(call)) = expression.expr.as_ref() else {
        return None;
    };
    let method_name = identifier_name(call.method.as_ref())?;
    let mut arguments = Vec::new();
    for argument in call.args.iter().flatten() {
        let Node::Argument(argument) = argument else {
            return None;
        };
        if argument.variadic_tkn.is_some() || argument.placeholder_tkn.is_some() {
            return None;
        }
        arguments.push(argument);
    }
    match method_name.to_lowercase().as_str() {
        "addconstraint" => {
            let Some(Node::ExprNew(new)) = arguments.first()?.expr.as_ref() else {
                return None;
            };
            Some(ConstraintCall {
                kind: Kind::Class,
                name: String::new(),
                new,
            })
        }
        lower @ ("addgetterconstraint" | "addpropertyconstraint") => {
            if arguments.len() < 2 {
                return None;
            }
            let Some(Node::ScalarString(literal)) = arguments[0].expr.as_ref() else {
                return None;
            };
            let (name, _) = phpstring::decode(literal.value.unwrap_or_default())?;
            let name = String::from_utf8(name).ok()?;
            let Some(Node::ExprNew(new)) = arguments[1].expr.as_ref() else {
                return None;
            };
            let kind = if lower == "addgetterconstraint" {
                Kind::Getter
            } else {
                Kind::Property
            };
            Some(ConstraintCall { kind, name, new })
        }
        _ => None,
    }
}

/// Reports an addConstraint() of a Callback holding a closure, which no attribute can hold; moving the other
/// constraints out would leave the validation split, so the whole method stays.
fn has_closure_callback(statements: &[Node<'_>]) -> bool {
    statements.iter().any(|statement| {
        let Some(call) = match_constraint_call(statement) else {
            return false;
        };
        if call.kind != Kind::Class
            || !is_name(
                call.new.class.as_ref().and_then(resolved_name).unwrap_or_default(),
                CALLBACK_CLASS,
            )
        {
            return false;
        }
        let mut found = false;
        for argument in call.new.args.iter().flatten() {
            inspect(argument, &mut |node| {
                if matches!(node, Node::ExprClosure(_) | Node::ExprArrowFunction(_)) {
                    found = true;
                }
                !found
            });
        }
        found
    })
}

/// Prints the arguments of the attribute: a sole options array keyed by names becomes named arguments, anything
/// else stays as it is.
fn attribute_arguments(new: &ExprNew<'_>) -> Option<Vec<String>> {
    let arguments = new.args.as_deref().unwrap_or_default();
    let printed: Vec<String> = arguments
        .iter()
        .map(|argument| print_node(argument).trim().to_string())
        .collect();
    let [Node::Argument(argument)] = arguments else {
        return Some(printed);
    };
    let Some(Node::ExprArray(options)) = argument.expr.as_ref() else {
        return Some(printed);
    };
    let items = options.items.as_deref().unwrap_or_default();
    if argument.name.is_some() || items.is_empty() {
        return Some(printed);
    }
    let mut named = Vec::new();
    for (index, vertex) in items.iter().enumerate() {
        let item = match vertex {
            Node::ExprArrayItem(item) => item,
            _ => return Some(printed),
        };
        if index == items.len() - 1 && item.val.is_none() {
            continue;
        }
        let Some(key) = item.key.as_ref() else {
            // a list, such as Callback(['validateCity']), is the value itself
            return Some(printed);
        };
        let Node::ScalarString(key) = key else {
            if matches!(key, Node::ScalarLnumber(_)) {
                return Some(printed);
            }
            // a constant key may name an option, which cannot be read
            return None;
        };
        let (name, _) = phpstring::decode(key.value.unwrap_or_default())?;
        let name = String::from_utf8(name).ok()?;
        if !is_identifier(&name) || !comment_text(vertex).is_empty() {
            return None;
        }
        let value = item.val.as_ref().map(print_node).unwrap_or_default();
        named.push(format!("{name}: {}", value.trim()));
    }
    if named.is_empty() {
        return Some(printed);
    }
    Some(named)
}

/// Whether the name matches `^[A-Za-z_][A-Za-z0-9_]*$`.
fn is_identifier(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes
        .first()
        .is_some_and(|first| first.is_ascii_alphabetic() || *first == b'_')
        && bytes.iter().all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
}

/// The index of the get, is or has method of the name, as Symfony's GetterMetadata looks them up.
fn find_getter(class: &StmtClass<'_>, name: &str) -> Option<usize> {
    let mut capitalized = name.as_bytes().to_vec();
    if let Some(first) = capitalized.first_mut() {
        first.make_ascii_uppercase();
    }
    let capitalized = String::from_utf8_lossy(&capitalized);
    let members = class.stmts.as_deref().unwrap_or_default();
    for prefix in ["get", "is", "has"] {
        let expected = format!("{prefix}{capitalized}");
        let found = members.iter().position(|statement| {
            matches!(statement, Node::StmtClassMethod(method)
                if method.name.as_ref().is_some_and(|name| token_text(name).eq_ignore_ascii_case(&expected)))
        });
        if found.is_some() {
            return found;
        }
    }
    None
}

/// The index of the property list declaring the property alone.
fn find_property(class: &StmtClass<'_>, name: &str) -> Option<usize> {
    let expected = format!("${name}");
    for (index, statement) in class.stmts.iter().flatten().enumerate() {
        let Node::StmtPropertyList(property_list) = statement else {
            continue;
        };
        let properties = property_list.props.as_deref().unwrap_or_default();
        for property in properties {
            let Node::StmtProperty(property) = property else {
                continue;
            };
            if !property.var.as_ref().is_some_and(|var| token_text(var) == expected) {
                continue;
            }
            if properties.len() != 1 {
                return None;
            }
            return Some(index);
        }
    }
    None
}

/// Both sides of the binary operators a constant expression commonly holds.
fn binary_operands<'t, 'a>(node: &'t Node<'a>) -> Option<(&'t Option<Node<'a>>, &'t Option<Node<'a>>)> {
    Some(match node {
        Node::ExprBinaryConcat(expr) => (&expr.left, &expr.right),
        Node::ExprBinaryBitwiseOr(expr) => (&expr.left, &expr.right),
        Node::ExprBinaryBitwiseAnd(expr) => (&expr.left, &expr.right),
        Node::ExprBinaryBitwiseXor(expr) => (&expr.left, &expr.right),
        Node::ExprBinaryPlus(expr) => (&expr.left, &expr.right),
        Node::ExprBinaryMinus(expr) => (&expr.left, &expr.right),
        Node::ExprBinaryMul(expr) => (&expr.left, &expr.right),
        Node::ExprBinaryDiv(expr) => (&expr.left, &expr.right),
        Node::ExprBinaryMod(expr) => (&expr.left, &expr.right),
        Node::ExprBinaryPow(expr) => (&expr.left, &expr.right),
        Node::ExprBinaryShiftLeft(expr) => (&expr.left, &expr.right),
        Node::ExprBinaryShiftRight(expr) => (&expr.left, &expr.right),
        Node::ExprBinaryCoalesce(expr) => (&expr.left, &expr.right),
        Node::ExprBinaryBooleanAnd(expr) => (&expr.left, &expr.right),
        Node::ExprBinaryBooleanOr(expr) => (&expr.left, &expr.right),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::LoadValidatorMetadataToAttribute;
    use rustor_base::testing::assert_rule;

    const CONSTRAINTS: &str = r#"
namespace Symfony\Component\Validator\Constraints;

#[\Attribute(\Attribute::TARGET_PROPERTY | \Attribute::TARGET_METHOD | \Attribute::IS_REPEATABLE)]
class NotBlank extends \Symfony\Component\Validator\Constraint
{
    public function __construct(?array $options = null, ?string $message = null) {}
}

#[\Attribute(\Attribute::TARGET_CLASS | \Attribute::TARGET_PROPERTY | \Attribute::TARGET_METHOD | \Attribute::IS_REPEATABLE)]
class Callback extends \Symfony\Component\Validator\Constraint
{
    public function __construct(array|string|callable|null $callback = null) {}
}

#[\Attribute(\Attribute::TARGET_PROPERTY)]
class Single extends \Symfony\Component\Validator\Constraint
{
    public function __construct(?array $options = null) {}
}

#[\Attribute]
class Inherited extends \Symfony\Component\Validator\Constraint
{
}

class Legacy extends \Symfony\Component\Validator\Constraint
{
    public function __construct(?array $options = null) {}
}

namespace Symfony\Component\Validator;

abstract class Constraint
{
    public function __construct($options = null) {}
}
"#;

    fn rule(major: u64, minor: u64) -> LoadValidatorMetadataToAttribute {
        LoadValidatorMetadataToAttribute::with_collector(Some(Version::new(major, minor)), None)
    }

    #[test]
    fn moves_a_property_constraint_and_drops_the_emptied_method() {
        assert_rule(
            &rule(8, 3),
            &format!(
                "{}{CONSTRAINTS}",
                r#"<?php
namespace App;

use Symfony\Component\Validator\Constraints as Assert;
use Symfony\Component\Validator\Mapping\ClassMetadata;

final class SomeClass
{
    private $city;

    public static function loadValidatorMetadata(ClassMetadata $metadata): void
    {
        $metadata->addPropertyConstraint('city', new Assert\NotBlank());
    }
}
"#
            ),
            &format!(
                "{}{CONSTRAINTS}",
                r#"<?php
namespace App;

use Symfony\Component\Validator\Constraints as Assert;
use Symfony\Component\Validator\Mapping\ClassMetadata;

final class SomeClass
{
    #[\Symfony\Component\Validator\Constraints\NotBlank]
    private $city;
}
"#
            ),
        );
    }

    #[test]
    fn reads_symfony_constraints_from_the_vendor_stubs() {
        assert_rule(
            &rule(8, 3),
            r#"<?php
namespace App;

use Symfony\Component\Validator\Constraints as Assert;
use Symfony\Component\Validator\Mapping\ClassMetadata;

final class SomeClass
{
    private $email;

    public static function loadValidatorMetadata(ClassMetadata $metadata): void
    {
        $metadata->addPropertyConstraint('email', new Assert\Email(['message' => 'Invalid']));
    }
}
"#,
            r#"<?php
namespace App;

use Symfony\Component\Validator\Constraints as Assert;
use Symfony\Component\Validator\Mapping\ClassMetadata;

final class SomeClass
{
    #[\Symfony\Component\Validator\Constraints\Email(message: 'Invalid')]
    private $email;
}
"#,
        );
    }

    #[test]
    fn moves_getter_and_class_constraints_the_options_array_becoming_named_arguments() {
        assert_rule(
            &rule(8, 3),
            &format!(
                "{}{CONSTRAINTS}",
                r#"<?php
namespace App;

use Symfony\Component\Validator\Constraints as Assert;
use Symfony\Component\Validator\Mapping\ClassMetadata;

final class SomeClass
{
    public function getEmail()
    {
    }

    public static function loadValidatorMetadata(ClassMetadata $metadata): void
    {
        $metadata->addGetterConstraint('email', new Assert\NotBlank([
            'message' => 'Email can\'t be blank.',
            'groups' => ['basic'],
        ]));
        $metadata->addConstraint(new Assert\Callback(['validateCity']));
    }
}
"#
            ),
            &format!(
                "{}{CONSTRAINTS}",
                r#"<?php
namespace App;

use Symfony\Component\Validator\Constraints as Assert;
use Symfony\Component\Validator\Mapping\ClassMetadata;

#[\Symfony\Component\Validator\Constraints\Callback(['validateCity'])]
final class SomeClass
{
    #[\Symfony\Component\Validator\Constraints\NotBlank(message: 'Email can\'t be blank.', groups: ['basic'])]
    public function getEmail()
    {
    }
}
"#
            ),
        );
    }

    #[test]
    fn keeps_the_method_with_the_constraints_that_cannot_move() {
        assert_rule(
            &rule(8, 3),
            &format!(
                "{}{CONSTRAINTS}",
                r#"<?php
namespace App;

use Symfony\Component\Validator\Constraints as Assert;
use Symfony\Component\Validator\Mapping\ClassMetadata;

final class SomeClass
{
    private $city;

    public static function loadValidatorMetadata(ClassMetadata $metadata): void
    {
        $metadata->addPropertyConstraint('city', new Assert\NotBlank());
        $metadata->addPropertyConstraint('unknown', new Assert\NotBlank());
        $metadata->addConstraint(new Assert\NotBlank());
        $metadata->addPropertyConstraint('city', new Assert\Legacy());
        $metadata->addPropertyConstraint('city', new Assert\Inherited(['field' => 'city']));
        $metadata->addPropertyConstraint('city', new Assert\Missing());
        $metadata->addPropertyConstraint('city', new Assert\NotBlank(['message' => $this->message()]));
    }
}
"#
            ),
            &format!(
                "{}{CONSTRAINTS}",
                r#"<?php
namespace App;

use Symfony\Component\Validator\Constraints as Assert;
use Symfony\Component\Validator\Mapping\ClassMetadata;

final class SomeClass
{
    #[\Symfony\Component\Validator\Constraints\NotBlank]
    private $city;

    public static function loadValidatorMetadata(ClassMetadata $metadata): void
    {
        $metadata->addPropertyConstraint('unknown', new Assert\NotBlank());
        $metadata->addConstraint(new Assert\NotBlank());
        $metadata->addPropertyConstraint('city', new Assert\Legacy());
        $metadata->addPropertyConstraint('city', new Assert\Inherited(['field' => 'city']));
        $metadata->addPropertyConstraint('city', new Assert\Missing());
        $metadata->addPropertyConstraint('city', new Assert\NotBlank(['message' => $this->message()]));
    }
}
"#
            ),
        );
    }

    #[test]
    fn moves_a_constraint_that_is_not_repeatable_only_once() {
        assert_rule(
            &rule(8, 3),
            &format!(
                "{}{CONSTRAINTS}",
                r#"<?php
namespace App;

use Symfony\Component\Validator\Constraints as Assert;
use Symfony\Component\Validator\Mapping\ClassMetadata;

final class SomeClass
{
    private $city;

    public static function loadValidatorMetadata(ClassMetadata $metadata): void
    {
        $metadata->addPropertyConstraint('city', new Assert\Single());
        $metadata->addPropertyConstraint('city', new Assert\Single());
    }
}
"#
            ),
            &format!(
                "{}{CONSTRAINTS}",
                r#"<?php
namespace App;

use Symfony\Component\Validator\Constraints as Assert;
use Symfony\Component\Validator\Mapping\ClassMetadata;

final class SomeClass
{
    #[\Symfony\Component\Validator\Constraints\Single]
    private $city;

    public static function loadValidatorMetadata(ClassMetadata $metadata): void
    {
        $metadata->addPropertyConstraint('city', new Assert\Single());
    }
}
"#
            ),
        );
    }

    #[test]
    fn leaves_the_method_alone_when_a_callback_holds_a_closure() {
        assert_rule(
            &rule(8, 3),
            &format!(
                "{}{CONSTRAINTS}",
                r#"<?php
namespace App;

use Symfony\Component\Validator\Constraints as Assert;
use Symfony\Component\Validator\Mapping\ClassMetadata;

final class SomeClass
{
    private $city;

    public static function loadValidatorMetadata(ClassMetadata $metadata): void
    {
        $metadata->addPropertyConstraint('city', new Assert\NotBlank());
        $metadata->addConstraint(new Assert\Callback(fn () => true));
    }
}
"#
            ),
            &format!(
                "{}{CONSTRAINTS}",
                r#"<?php
namespace App;

use Symfony\Component\Validator\Constraints as Assert;
use Symfony\Component\Validator\Mapping\ClassMetadata;

final class SomeClass
{
    private $city;

    public static function loadValidatorMetadata(ClassMetadata $metadata): void
    {
        $metadata->addPropertyConstraint('city', new Assert\NotBlank());
        $metadata->addConstraint(new Assert\Callback(fn () => true));
    }
}
"#
            ),
        );
    }

    #[test]
    fn leaves_the_class_alone_before_php_8_0() {
        let source = format!(
            "{}{CONSTRAINTS}",
            r#"<?php
namespace App;

use Symfony\Component\Validator\Constraints as Assert;
use Symfony\Component\Validator\Mapping\ClassMetadata;

final class SomeClass
{
    private $city;

    public static function loadValidatorMetadata(ClassMetadata $metadata): void
    {
        $metadata->addPropertyConstraint('city', new Assert\NotBlank());
    }
}
"#
        );
        assert_rule(&rule(7, 4), &source, &source);
    }
}
