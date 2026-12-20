//! Passes form types by class instead of by instance - port of Rector's FormTypeInstanceToClassConstRector.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{ExprMethodCall, ExprNew, Node};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::positional_arguments;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::localcallee::is_this;
use rustor_base::rule::internal::localvalue::assigned_values;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect_mut, token_text};
use rustor_base::rule::internal::scope::{self, Scope};
use rustor_base::rule::internal::snippet::parse_expression;
use rustor_base::rule::internal::symfony::{
    append_argument, array_item_key, class_reference, in_controller, is_collection_type, is_form_add_call,
    options_array, positional_argument, positional_argument_mut,
};

/// Where createForm() and add() take their options array.
const OPTIONS_POSITION: usize = 2;

/// The change decided for the form type argument of a call.
struct Change {
    position: usize,
    class: String,
    /// The options moved out of the constructor call, when they are.
    moved_options: Option<MovedOptions>,
}

/// The constructor arguments of `new FooType($number)` moved into the options array.
struct MovedOptions {
    with_null_data: bool,
    items: std::vec::Vec<String>,
}

/// Replaces `new SomeFormType()` passed to a controller's `$this->createForm()`, to a form `->add()` call, or as the
/// `entry_type` of a collection, with `SomeFormType::class`. A variable counts when its only assignment is such a
/// `new`.
///
/// As Rector does, an instance built with arguments has them moved into the options array by constructor parameter
/// name.
#[derive(Default)]
pub struct FormTypeInstanceToClassConst {
    class_registry: Option<Arc<Registry>>,
}

impl FormTypeInstanceToClassConst {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves controller and form hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        FormTypeInstanceToClassConst {
            class_registry: Some(class_registry),
        }
    }

    fn decide<'t, 'a>(&self, call: &ExprMethodCall<'a>, position: usize, scope: &Scope<'t, 'a>) -> Option<Change> {
        let arguments = call.args.as_deref().unwrap_or_default();
        let argument = positional_argument(arguments, position)?;
        let expr = argument.expr.as_ref()?;
        if let Some(class) = instance_class(expr, scope) {
            return Some(Change {
                position,
                class,
                moved_options: None,
            });
        }
        self.moved_arguments(call, expr, position)
    }

    /// Handles `new FooType($number)` as Rector does: the constructor arguments move into the options array, keyed by
    /// the constructor parameter names, when the call passes no options yet; createForm() gets a null data argument
    /// in between. The class must be known with a constructor taking no more parameters than the arguments given.
    fn moved_arguments(&self, call: &ExprMethodCall<'_>, expr: &Node<'_>, position: usize) -> Option<Change> {
        let Node::ExprNew(instance) = expr else {
            return None;
        };
        let registry = self.class_registry.as_deref()?;
        let instance_arguments = instance.args.as_deref().unwrap_or_default();
        if instance_arguments.is_empty() {
            return None;
        }
        let class = instance_class_name(instance)?;
        let arguments = positional_arguments(instance_arguments)?;
        let parameter_names = registry.lookup_method_parameter_names(&class, "__construct")?;
        if parameter_names.len() > arguments.len() {
            return None;
        }
        let call_argument_count = call.args.as_ref().map_or(0, |arguments| arguments.len());
        let moved_options = (call_argument_count <= OPTIONS_POSITION).then(|| MovedOptions {
            with_null_data: position + 1 != OPTIONS_POSITION && call_argument_count == position + 1,
            items: parameter_names
                .iter()
                .zip(&arguments)
                .map(|(name, argument)| {
                    let value = argument.expr.as_ref().map(token_text).unwrap_or_default();
                    format!("'{}' => {value}", name.strip_prefix('$').unwrap_or(name))
                })
                .collect(),
        });
        Some(Change {
            position,
            class,
            moved_options,
        })
    }
}

impl Rule for FormTypeInstanceToClassConst {
    fn name(&self) -> &'static str {
        "form-type-instance-to-class-const"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changes: HashMap<usize, Change> = HashMap::new();
        let mut entries: HashMap<usize, String> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = context.object_types(tree, self.class_registry.as_deref());
            scope::walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                let name = identifier_name(call.method.as_ref()).unwrap_or_default();
                if name.eq_ignore_ascii_case("createForm")
                    && is_this(call.var.as_ref())
                    && in_controller(&resolver, scope)
                {
                    if let Some(change) = self.decide(call, 0, scope) {
                        changes.insert(node_address(node), change);
                    }
                    return;
                }
                if !is_form_add_call(call, &resolver, scope) {
                    return;
                }
                if is_collection_type(call) {
                    collection_entries(call, &mut entries);
                }
                if let Some(change) = self.decide(call, 1, scope) {
                    changes.insert(node_address(node), change);
                }
            });
        }
        if changes.is_empty() && entries.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let address = node_address(node);
            match node {
                Node::ExprMethodCall(call) => {
                    if let Some(change) = changes.get(&address) {
                        apply_change(arena, call, change);
                    }
                }
                Node::ExprArrayItem(item) => {
                    if let Some(class) = entries.get(&address) {
                        item.val = Some(class_reference(arena, class, item.val.as_ref()));
                    }
                }
                _ => {}
            }
            true
        });
        true
    }
}

fn apply_change<'a>(arena: &'a php_parser::ast::Arena, call: &mut ExprMethodCall<'a>, change: &Change) {
    if let Some(moved) = &change.moved_options {
        if moved.with_null_data {
            let Some(null) = parse_expression(arena, "null") else {
                return;
            };
            if !append_argument(arena, &mut call.args, &mut call.separator_tkns, null) {
                return;
            }
        }
        let Some(options) = parse_expression(arena, &format!("[{}]", moved.items.join(", "))) else {
            return;
        };
        let call_argument_count = call.args.as_ref().map_or(0, |arguments| arguments.len());
        if call_argument_count != OPTIONS_POSITION
            || !append_argument(arena, &mut call.args, &mut call.separator_tkns, options)
        {
            return;
        }
    }
    if let Some(argument) = positional_argument_mut(call.args.as_deref_mut().unwrap_or_default(), change.position) {
        argument.expr = Some(class_reference(arena, &change.class, argument.expr.as_ref()));
    }
}

/// Collects the `entry` and `entry_type` options of a collection built as `new Foo()`.
fn collection_entries(call: &ExprMethodCall<'_>, entries: &mut HashMap<usize, String>) {
    let Some(options) = options_array(call) else {
        return;
    };
    for item in options.items.iter().flatten() {
        let Some((array_item, key)) = array_item_key(item) else {
            continue;
        };
        if key != "entry" && key != "entry_type" {
            continue;
        }
        if let Some(class) = array_item.val.as_ref().and_then(new_class) {
            entries.insert(node_address(item), class);
        }
    }
}

/// Resolves `new Foo()`, or a local variable assigned only that.
fn instance_class(expr: &Node<'_>, scope: &Scope<'_, '_>) -> Option<String> {
    let Node::ExprVariable(variable) = expr else {
        return new_class(expr);
    };
    let name = variable
        .name
        .as_ref()
        .filter(|name| matches!(name, Node::Identifier(_)))?;
    let name = identifier_name(Some(name))?;
    let function = scope.function?;
    let (values, written_otherwise) = assigned_values(function, name);
    if written_otherwise || values.len() != 1 {
        return None;
    }
    new_class(values[0])
}

/// Resolves `new Foo()` built without arguments.
fn new_class(expr: &Node<'_>) -> Option<String> {
    let Node::ExprNew(instance) = expr else {
        return None;
    };
    if !instance.args.as_deref().unwrap_or_default().is_empty() {
        return None;
    }
    instance_class_name(instance)
}

fn instance_class_name(instance: &ExprNew<'_>) -> Option<String> {
    let class = instance.class.as_ref()?;
    if !matches!(
        class,
        Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)
    ) {
        return None;
    }
    let class = resolved_name(class)?;
    let class = class.strip_prefix('\\').unwrap_or(class);
    if matches!(class.to_lowercase().as_str(), "self" | "static" | "parent") {
        return None;
    }
    Some(class.to_string())
}

#[cfg(test)]
mod tests {
    use super::FormTypeInstanceToClassConst;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&FormTypeInstanceToClassConst::new(), source, expected);
    }

    #[test]
    fn passes_a_form_type_to_create_form_by_class() {
        check(
            "<?php
use App\\Form\\SomeFormType;
use Symfony\\Bundle\\FrameworkBundle\\Controller\\Controller;
final class SomeController extends Controller
{
    public function action()
    {
        $form = $this->createForm(new SomeFormType());
        $someType = new SomeFormType();
        $other = $this->createForm($someType);
    }
}",
            "<?php
use App\\Form\\SomeFormType;
use Symfony\\Bundle\\FrameworkBundle\\Controller\\Controller;
final class SomeController extends Controller
{
    public function action()
    {
        $form = $this->createForm(\\App\\Form\\SomeFormType::class);
        $someType = new SomeFormType();
        $other = $this->createForm(\\App\\Form\\SomeFormType::class);
    }
}",
        );
    }

    #[test]
    fn passes_form_add_and_collection_entry_types_by_class() {
        check(
            "<?php
use App\\Form\\TagType;
use Symfony\\Component\\Form\\FormBuilderInterface;
function build(FormBuilderInterface $builder) {
    $builder->add('tag', new TagType());
    $builder->add('tags', 'collection', ['entry_type' => new TagType()]);
}",
            "<?php
use App\\Form\\TagType;
use Symfony\\Component\\Form\\FormBuilderInterface;
function build(FormBuilderInterface $builder) {
    $builder->add('tag', \\App\\Form\\TagType::class);
    $builder->add('tags', 'collection', ['entry_type' => \\App\\Form\\TagType::class]);
}",
        );
    }

    #[test]
    fn skips_an_instance_built_with_arguments() {
        check(
            "<?php
use App\\Form\\TagType;
use Symfony\\Component\\Form\\FormBuilderInterface;
function build(FormBuilderInterface $builder, $agent) {
    $builder->add('tag', new TagType($agent));
    $type = new TagType($agent);
    $builder->add('other', $type);
}",
            "<?php
use App\\Form\\TagType;
use Symfony\\Component\\Form\\FormBuilderInterface;
function build(FormBuilderInterface $builder, $agent) {
    $builder->add('tag', new TagType($agent));
    $type = new TagType($agent);
    $builder->add('other', $type);
}",
        );
    }

    #[test]
    fn skips_create_form_outside_a_controller() {
        check(
            "<?php
use App\\Form\\SomeFormType;
final class SomeService
{
    public function action()
    {
        return $this->createForm(new SomeFormType());
    }
}",
            "<?php
use App\\Form\\SomeFormType;
final class SomeService
{
    public function action()
    {
        return $this->createForm(new SomeFormType());
    }
}",
        );
    }
}
