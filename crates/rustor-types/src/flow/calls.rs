//! Types calls and property reads by what the project and PHP itself declare.

use std::rc::Rc;

use php_parser::ast::{ExprFunctionCall, ExprStaticCall, ExprStaticPropertyFetch, Node};
use php_parser::visitor::nsresolver::resolved_name;

use super::held::mapped;
use super::statements::is_null;
use super::{Atom, Env, Flow, Items, Place, Type};
use crate::callarg::{is_first_class_callable, positional_arguments, string_value};
use crate::classsignature::{Method, TemplatedReturn};
use crate::funccall::single_name_part;
use crate::nativeclass;
use crate::nativefunction;
use crate::nodeutil::{identifier_name, node_id, text};

impl<'a> Flow<'a, '_> {
    pub(super) fn function_call(&mut self, expr: &Node<'a>, call: &ExprFunctionCall<'a>) -> Option<Type> {
        let arguments = call.args.as_deref();
        let Some(part) = single_name_part(call.function.as_ref()) else {
            let mut callee = None;
            if !matches!(
                call.function,
                Some(Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_))
            ) {
                callee = self.optional(call.function.as_ref());
            }
            // an object called is its `__invoke()`
            if let Some(callee) = &callee
                && let [atom @ Atom::Class(class)] = callee.atoms()
                && !class.eq_ignore_ascii_case("Closure")
                && let Some(receiver) = self.receiver(&atom.clone().into())
            {
                return self.call(Some(receiver), None, "__invoke", arguments);
            }
            if !self.aside {
                if self.calls_declared_closure(call.function.as_ref()) {
                    self.natively_declared_calls.insert(node_id(expr));
                } else {
                    self.natively_declared_calls.remove(&node_id(expr));
                }
            }
            let returned = self
                .held_name_call(call.function.as_ref())
                .filter(|_| !is_first_class_callable(arguments.unwrap_or_default()));
            match self.called_closure(call.function.as_ref()) {
                Some(parameters) => self.unknown_arguments(arguments, |position, named| {
                    by_reference(parameters.iter().copied(), position, named)
                }),
                None => {
                    let may_be_closure = self.may_hold_closure(call.function.as_ref(), callee.as_ref());
                    self.unknown_arguments(arguments, |_, _| may_be_closure);
                }
            }
            return returned;
        };
        let name = text(part.value);
        let kept = self.kept_array(name, arguments);
        let sorted = kept.and_then(|kept| self.sorted_items(name, kept));
        let pointed = self.pointed_value(name, arguments);
        self.matches_parameter = matches_parameter(call).map(node_id);
        if let Some(parameters) = nativefunction::parameters(name) {
            self.arguments(arguments, |position, named| {
                by_reference(
                    parameters
                        .iter()
                        .map(|known| (known.name, known.by_reference, known.variadic)),
                    position,
                    named,
                )
            });
        } else {
            let declared = call.function.as_ref().and_then(resolved_name);
            let declared = self.signatures.zip(declared).and_then(|(all, name)| all.function(name));
            match declared {
                Some(declared) => self.declared_arguments(declared, arguments),
                None => self.unknown_arguments(arguments, |_, _| true),
            }
            if declared.is_none_or(has_side_effects) {
                self.forget_passed(arguments);
            }
        }
        let documented = self
            .min_max(name, arguments)
            .or_else(|| self.absolute(name, arguments))
            .or_else(|| self.array_keys(name, arguments))
            .or_else(|| self.flipped(name, arguments))
            .or_else(|| self.subset(name, arguments))
            .or_else(|| self.merged(name, arguments))
            .or_else(|| self.iterated_xml(name, arguments))
            .or_else(|| mapped(expr))
            .or_else(|| nativefunction::documented_return_type(name).and_then(Type::parse));
        self.document(expr, documented);
        if let Some(kept) = kept {
            self.write(kept, Some(Atom::ARRAY.into()));
            if let (Some(sorted), Some(env)) = (sorted, &mut self.env) {
                env.documented.insert(kept, sorted);
            }
        }
        if let (Some((variable, value)), Some(env)) = (pointed, &mut self.env) {
            env.values.insert(variable, value);
        }
        if let Some(matches) = preg_matches(call) {
            self.write(matches, Type::parse("array<string>"));
        }
        if is_first_class_callable(arguments.unwrap_or_default()) {
            return Some(Atom::class("Closure").into());
        }
        if self.before_php80 && nativefunction::return_changed_in_php80(name) {
            return None;
        }
        if self.names_class_of_object(name, arguments) {
            return Some(Atom::String.into());
        }
        // a check of the same call does not narrow it
        if let Some(replacing) = nativefunction::replacing_return_type(expr) {
            if self.replaces_in_string(name, arguments) {
                self.replaced_strings.insert(node_id(expr));
            } else {
                self.replaced_strings.remove(&node_id(expr));
            }
            return Type::parse(replacing);
        }
        // in a local or a union PHPStan reads the native signature, whatever the strict flag is
        if name.eq_ignore_ascii_case("base64_decode")
            && !matches!(arguments, Some([Node::Argument(subject), ..]) if subject.expr.as_ref().is_some_and(|subject| string_value(subject).is_some()))
        {
            return self.called(name, Type::parse("string|false")?);
        }
        if let Some(checked) = self.resource_check(name, arguments) {
            return Some(checked);
        }
        let known = nativefunction::return_type(expr)
            .or_else(|| nativefunction::printing_type(expr))
            .or_else(|| nativefunction::union_return_type(expr))
            .or_else(|| nativefunction::call_return_type(expr));
        let Some(known) = known else {
            return self.project_function_call(name, call);
        };
        self.called(name, Type::parse(known)?)
    }

    /// Whether the call is `str_replace()`, `str_ireplace()` or `substr_replace()` on a subject that may be a string
    /// and never an array, as `?string` or `int|string`.
    fn replaces_in_string(&self, name: &str, arguments: Option<&[Node<'a>]>) -> bool {
        let position = match name.to_ascii_lowercase().as_str() {
            "str_replace" | "str_ireplace" => 2,
            "substr_replace" => 0,
            _ => return false,
        };
        let subject = positional_arguments(arguments.unwrap_or_default())
            .and_then(|arguments| arguments.get(position)?.expr.as_ref())
            .and_then(|subject| self.types.get(&node_id(subject)));
        subject.is_some_and(|subject| {
            let atoms = subject.atoms();
            atoms.iter().any(|atom| atom.base() == Atom::String)
                && !atoms
                    .iter()
                    .any(|atom| matches!(atom, Atom::Array(_) | Atom::Iterable(_)))
        })
    }

    /// What `is_resource($value)` gives of a value an earlier `is_resource()` check proved a resource: `true`. PHPStan
    /// reads other type checks of a known value, such as `is_string()`, as `bool` still.
    fn resource_check(&self, name: &str, arguments: Option<&[Node<'a>]>) -> Option<Type> {
        if !name.trim_start_matches('\\').eq_ignore_ascii_case("is_resource") {
            return None;
        }
        let [Node::Argument(argument)] = arguments? else {
            return None;
        };
        if argument.name.is_some() || argument.variadic_tkn.is_some() {
            return None;
        }
        let known = self.types.get(&node_id(argument.expr.as_ref()?))?;
        known.is(&Atom::Resource).then(|| Atom::True.into())
    }

    /// The parameters of the closure or arrow function a call calls, written there or assigned to the variable called.
    fn called_closure(&self, callee: Option<&Node<'a>>) -> Option<Vec<(&'a str, bool, bool)>> {
        let id = match callee? {
            Node::ExprBrackets(brackets) => return self.called_closure(brackets.expr.as_ref()),
            Node::ExprVariable(variable) => *self
                .env
                .as_ref()?
                .values
                .get(identifier_name(variable.name.as_ref())?)?,
            callee => node_id(callee),
        };
        self.closure_parameters.get(&id).cloned()
    }

    /// Whether a callee may be a function whose parameters PHPStan knows, and so takes some arguments by reference: a
    /// `Closure`, a function name assigned, or a variable the pass does not follow. PHPStan takes none of a `callable`,
    /// another string or a mixed.
    fn may_hold_closure(&self, callee: Option<&Node<'a>>, known: Option<&Type>) -> bool {
        let unknown_function = match callee {
            Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()).is_none_or(|name| {
                !self.facts.tracks(name) || self.env.as_ref().is_some_and(|env| env.names.contains_key(name))
            }),
            _ => false,
        };
        unknown_function
            || known.is_some_and(|known| {
                known
                    .atoms()
                    .iter()
                    .any(|atom| matches!(atom, Atom::Class(class) if class.eq_ignore_ascii_case("Closure")))
            })
    }

    /// What a value piped into a native function gives, `$value |> strlen(...)`.
    pub(super) fn piped(&self, callee: &Node<'a>) -> Option<Type> {
        let Node::ExprFunctionCall(call) = callee else {
            return None;
        };
        if !is_first_class_callable(call.args.as_deref().unwrap_or_default()) {
            return None;
        }
        let name = text(single_name_part(call.function.as_ref())?.value);
        let declared = call.function.as_ref().and_then(resolved_name);
        let is_declared = self
            .signatures
            .zip(declared)
            .is_some_and(|(all, name)| all.function(name).is_some());
        if is_declared || (self.before_php80 && nativefunction::return_changed_in_php80(name)) {
            return None;
        }
        if nativefunction::returns_bool(name) {
            return Some(Type::bool());
        }
        Type::parse(nativefunction::named_return_type(name)?)
    }

    /// The native return type a function of the project declares.
    fn project_function_call(&self, name: &str, call: &ExprFunctionCall<'a>) -> Option<Type> {
        let declared = self.signatures?.called_function(call.function.as_ref()?)?;
        let source = declared.return_type.source.as_str();
        if declared.by_reference_return || source.eq_ignore_ascii_case("never") {
            return None;
        }
        self.called(name, Type::parse(source)?)
    }

    /// Whether the call is `get_class()` of what the walk proved an object: a class-string, never `false`.
    fn names_class_of_object(&self, name: &str, arguments: Option<&[Node<'a>]>) -> bool {
        let Some([Node::Argument(argument)]) = arguments else {
            return false;
        };
        let object = argument
            .expr
            .as_ref()
            .filter(|_| argument.name.is_none() && argument.variadic_tkn.is_none())
            .and_then(|object| self.types.get(&node_id(object)));
        name.trim_start_matches('\\').eq_ignore_ascii_case("get_class")
            && object.is_some_and(|known| !known.is_never() && known.atoms().iter().all(Atom::is_object))
    }

    /// A method call on an object, held by the variable when one does.
    pub(super) fn method_call(
        &mut self,
        object: Option<&Type>,
        variable: Option<&'a str>,
        method: Option<&Node<'a>>,
        arguments: Option<&[Node<'a>]>,
    ) -> Option<Type> {
        let Some(name) = identifier_name(method) else {
            self.optional(method);
            // PHPStan knows no method of a name it reads from an expression, so takes no argument by reference
            self.unknown_arguments(arguments, |_, _| false);
            if let Some(variable) = variable {
                self.reset_properties(variable);
            }
            self.forget_passed(arguments);
            return None;
        };
        let receiver = object.and_then(|object| {
            self.method_receiver(object, name)
                .or_else(|| self.union_receiver(object, name))
        });
        self.call(receiver, variable, name, arguments)
    }

    pub(super) fn static_call(&mut self, call: &ExprStaticCall<'a>) -> Option<Type> {
        let class = call.class.as_ref()?;
        let atom = self.class_atom(class);
        if atom.is_none() && !matches!(class, Node::Name(_)) {
            self.expression(class);
        }
        let Some(name) = identifier_name(call.call.as_ref()) else {
            self.optional(call.call.as_ref());
            self.unknown_arguments(call.args.as_deref(), |_, _| false);
            self.forget_properties("$this");
            self.forget_passed(call.args.as_deref());
            return None;
        };
        // `parent::create()` hands `static` through
        let forwards = matches!(class, Node::Name(_) | Node::Identifier(_))
            && (atom == Some(Atom::Static)
                || resolved_name(class)
                    .is_some_and(|name| name.eq_ignore_ascii_case("self") || name.eq_ignore_ascii_case("parent")));
        let receiver = atom.and_then(|atom| {
            Some(Receiver {
                class_name: self.class_name(&atom)?,
                is_static: forwards,
            })
        });
        // PHPStan lets no `parent::` call change `$this`
        let is_parent = resolved_name(class).is_some_and(|name| name.eq_ignore_ascii_case("parent"));
        let variable = (forwards && !is_parent).then_some("$this");
        self.call(receiver, variable, name, call.args.as_deref())
    }

    fn call(
        &mut self,
        receiver: Option<Receiver>,
        variable: Option<&'a str>,
        name: &'a str,
        arguments: Option<&[Node<'a>]>,
    ) -> Option<Type> {
        let declared = receiver
            .as_ref()
            .zip(self.signatures)
            .and_then(|(receiver, signatures)| signatures.declared_method(&receiver.class_name, name));
        if let (Some(receiver), Some(declared)) = (&receiver, declared) {
            self.type_callbacks(receiver, declared, arguments);
        }
        self.method_arguments(declared, name, arguments);
        if is_first_class_callable(arguments.unwrap_or_default()) {
            return Some(Atom::class("Closure").into());
        }
        self.apply_side_effects(receiver.as_ref(), declared, variable, name, arguments);
        self.declared_call = None;
        let receiver = receiver?;
        let declared_type = declared.map(|declared| &declared.return_type);
        if declared_type.is_some_and(|declared| declared.source.eq_ignore_ascii_case("never")) {
            self.die();
            return Some(Type::never());
        }
        // `self` is the class declaring the method, known where no ancestor declares it
        let declaring = format!("\\{}", receiver.class_name.trim_start_matches('\\'));
        let returns_own = declared.is_some_and(|declared| declared.returns_self)
            && self
                .signatures
                .and_then(|signatures| signatures.ancestor_declares_method(&receiver.class_name, name))
                == Some(false);
        let source = match declared_type {
            Some(_) if returns_own => declaring.as_str(),
            Some(declared) => declared.source.as_str(),
            None => {
                let owner = self.signatures?.builtin_method_owner(&receiver.class_name, name)?;
                let source = nativefunction::method_return_type(&owner, name)?;
                // PHPStan reads the items of the array a built-in method returns, as `ReflectionClass::getMethods()`
                if let Some(items) = (source == "array")
                    .then(|| nativefunction::method_array_items(&owner, name).and_then(Type::parse))
                    .flatten()
                {
                    let returned: Type = Atom::Array(Some(Rc::new(Items {
                        key: None,
                        value: Some(items),
                        non_empty: false,
                    })))
                    .into();
                    self.declared_call = Some(returned.clone());
                    return self.called(name, returned);
                }
                source
            }
        };
        let own = Atom::class(&receiver.class_name);
        let returned = Type::parse(source)?
            .atoms()
            .iter()
            .map(|atom| match atom {
                Atom::Static if !receiver.is_static => own.clone(),
                _ => atom.clone(),
            })
            .collect::<Type>();
        self.declared_call = Some(returned.clone());
        self.called(name, returned)
    }

    /// The type PHPStan reads a method call as by the method's `@return`: the classes it names where the method
    /// declares no type, or the array by its items where it declares `array` or nothing, or those of a built-in method.
    pub(super) fn documented_return(
        &self,
        object: Option<&Type>,
        method: Option<&Node<'_>>,
        arguments: Option<&[Node<'a>]>,
    ) -> Option<Type> {
        let name = identifier_name(method)?;
        let receiver = self.method_receiver(object?, name)?;
        let signatures = self.signatures?;
        // the cases of an enum, `list<static>` to PHPStan
        if name.eq_ignore_ascii_case("cases") && signatures.enum_declaration(&receiver.class_name).is_some() {
            return Some(
                Atom::Array(Some(Rc::new(Items {
                    key: Some(Atom::Int.into()),
                    value: Some(Atom::class(&receiver.class_name).into()),
                    non_empty: false,
                })))
                .into(),
            );
        }
        let declared = signatures.declared_method(&receiver.class_name, name);
        if let Some(classes) = declared.and_then(documented_classes) {
            return Some(classes);
        }
        let (key, items, non_empty) = match declared {
            Some(declared) if declared.doc_return_array_items.is_empty() => {
                if let Some(templated) = &declared.doc_return_templated {
                    return self.templated_return(templated, arguments);
                }
                // PHPStan reads the `@return` of the method overridden by one documenting none, as `{@inheritDoc}`
                let source = declared.return_type.source.as_str();
                if !declared.doc_return_type.is_empty() || (!source.is_empty() && !source.eq_ignore_ascii_case("array"))
                {
                    return None;
                }
                let (ancestors, _) = signatures.ancestor_methods(&receiver.class_name, name);
                let inherited = ancestors
                    .iter()
                    .map(|ancestor| ancestor.method)
                    .find(|method| !method.doc_return_type.is_empty() || !method.doc_return_array_items.is_empty())?;
                (
                    Type::parse(&inherited.doc_return_array_keys),
                    Type::parse(&inherited.doc_return_array_items)?,
                    inherited.doc_return_non_empty,
                )
            }
            Some(declared) => (
                Type::parse(&declared.doc_return_array_keys),
                Type::parse(&declared.doc_return_array_items)?,
                declared.doc_return_non_empty,
            ),
            None => {
                let owner = signatures.builtin_method_owner(&receiver.class_name, name)?;
                if let Some(item) = nativefunction::method_array_item_type(&owner, name) {
                    return Some(array_of(Atom::class(item)).union(&Type::parse("false|null")?));
                }
                (
                    None,
                    Type::parse(nativefunction::method_array_items(&owner, name)?)?,
                    false,
                )
            }
        };
        Some(
            Atom::Array(Some(Rc::new(Items {
                key,
                value: Some(items),
                non_empty,
            })))
            .into(),
        )
    }

    /// Types the parameters of the closures passed for a `Closure(static, int): T` parameter by what it documents.
    fn type_callbacks(&mut self, receiver: &Receiver, declared: &Method, arguments: Option<&[Node<'a>]>) {
        let Some((templated, arguments)) = declared
            .doc_return_templated
            .as_ref()
            .filter(|templated| !templated.callbacks.is_empty())
            .zip(positional_arguments(arguments.unwrap_or_default()))
        else {
            return;
        };
        for (_, position, types) in &templated.callbacks {
            let parameters = match arguments.get(*position).and_then(|argument| argument.expr.as_ref()) {
                Some(Node::ExprClosure(closure)) => closure.params.as_deref(),
                Some(Node::ExprArrowFunction(function)) => function.params.as_deref(),
                _ => None,
            };
            for (parameter, known) in parameters.unwrap_or_default().iter().zip(types) {
                let known = match known.as_str() {
                    "static" | "self" | "$this" => Some(Atom::class(&receiver.class_name).into()),
                    known => Type::parse(known),
                };
                if let Some(known) = known {
                    self.callback_parameters.insert(node_id(parameter), known);
                }
            }
        }
    }

    /// The array a method documents in terms of its templates, each read as what the closure passed for a
    /// `Closure(): T` parameter returns, as the class a `Foo::class` argument names
    /// for a `class-string<T>` parameter, else as its bound; a conditional on a parameter by whether it is null.
    fn templated_return(&self, templated: &TemplatedReturn, arguments: Option<&[Node<'a>]>) -> Option<Type> {
        let arguments = positional_arguments(arguments.unwrap_or_default())?;
        let argument = |position: usize| arguments.get(position).and_then(|argument| argument.expr.as_ref());
        let returned = match &templated.when_null {
            Some((position, when_null)) => match argument(*position) {
                None => when_null,
                Some(expr) if is_null(expr) => when_null,
                Some(expr)
                    if self
                        .types
                        .get(&node_id(expr))
                        .is_some_and(|known| !known.atoms().contains(&Atom::Null)) =>
                {
                    &templated.returned
                }
                Some(_) => return None,
            },
            None => &templated.returned,
        };
        let replace = |name: &str| {
            if let Some((_, position, _)) = templated.callbacks.iter().find(|(template, ..)| template == name) {
                return Some(argument(*position).and_then(|closure| self.documented_closure_return(closure)));
            }
            let (_, position, bound) = templated.templates.iter().find(|(template, ..)| template == name)?;
            let passed = position.and_then(argument).and_then(|expr| self.passed_class(expr));
            Some(match passed {
                Some(class) => class,
                None => Type::parse(bound),
            })
        };
        let array = Type::parse(returned)?.replace_classes(&replace)?;
        matches!(array.atoms(), [Atom::Array(Some(_))]).then_some(array)
    }

    /// What PHPStan reads the closure or arrow function walked as returning, its documented parameters followed.
    fn documented_closure_return(&self, closure: &Node<'a>) -> Option<Type> {
        if let Some(returned) = self.closure_returns.get(&node_id(closure)) {
            return Some(returned.known.clone());
        }
        let known = |expr: &Node<'a>| {
            let id = node_id(expr);
            self.documented.get(&id).or_else(|| self.types.get(&id)).cloned()
        };
        match closure {
            Node::ExprArrowFunction(function) => known(function.expr.as_ref()?),
            // a single `return` on every path
            Node::ExprClosure(closure) => match closure.stmts.as_deref()? {
                [Node::StmtReturn(statement)] => known(statement.expr.as_ref()?),
                _ => None,
            },
            _ => None,
        }
    }

    /// The native type the method of a documented object declares, as PHPStan reads a call on it.
    pub(super) fn native_return(&self, object: &Type, method: Option<&Node<'_>>) -> Option<Type> {
        let name = identifier_name(method)?;
        let receiver = self.method_receiver(object, name)?;
        let declared = self.signatures?.declared_method(&receiver.class_name, name)?;
        if declared.returns_template || declared.doc_return_templated.is_some() {
            return None;
        }
        let known = Type::parse(&declared.return_type.source)?;
        let own = Atom::class(&receiver.class_name);
        let atoms = known.atoms().iter();
        Some(
            atoms
                .map(|atom| {
                    if *atom == Atom::Static {
                        own.clone()
                    } else {
                        atom.clone()
                    }
                })
                .collect(),
        )
    }

    /// The class a `class-string<T>` argument names: `Foo::class` or a value known to be one, None inside for a class
    /// not known here, as `static::class`; None where PHPStan reads the bound.
    fn passed_class(&self, expr: &Node<'a>) -> Option<Option<Type>> {
        if let Node::ExprClassConstFetch(fetch) = expr
            && identifier_name(fetch.r#const.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("class"))
        {
            let class = match fetch.class.as_ref()? {
                class @ (Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)) => self.class_atom(class),
                _ => None,
            };
            return Some(class.filter(|class| matches!(class, Atom::Class(_))).map(Type::from));
        }
        self.class_string_class(expr).map(|class| Some(class.into()))
    }

    /// Whether the method a call reaches declares a native return type and returns no template, which PHPStan would
    /// resolve by the generics.
    pub(super) fn declares_return(&self, object: Option<&Type>, method: Option<&Node<'_>>) -> bool {
        let (Some(name), Some(signatures)) = (identifier_name(method), self.signatures) else {
            return false;
        };
        let Some(receiver) = object.and_then(|object| self.method_receiver(object, name)) else {
            return false;
        };
        signatures
            .declared_method(&receiver.class_name, name)
            .is_some_and(|declared| !declared.return_type.source.is_empty() && !declared.returns_template)
    }

    /// Takes back what is known of the properties a method call may change: those of its object and of the objects
    /// passed. PHPStan trusts a method that returns something to change nothing.
    fn apply_side_effects(
        &mut self,
        receiver: Option<&Receiver>,
        declared: Option<&Method>,
        variable: Option<&'a str>,
        name: &str,
        arguments: Option<&[Node<'a>]>,
    ) {
        if let Some(declared) = declared {
            if has_side_effects(declared) {
                for object in variable
                    .filter(|_| !declared.is_static)
                    .into_iter()
                    .chain(passed(arguments))
                {
                    self.reset_properties(object);
                }
            }
            return;
        }
        let returns = receiver.zip(self.signatures).and_then(|(receiver, signatures)| {
            let owner = signatures.builtin_method_owner(&receiver.class_name, name)?;
            nativefunction::method_return_type(&owner, name)
        });
        if returns.is_none_or(|returns| returns == "void") {
            if let Some(variable) = variable {
                self.forget_properties(variable);
            }
            self.forget_passed(arguments);
        }
    }

    fn forget_passed(&mut self, arguments: Option<&[Node<'a>]>) {
        for object in passed(arguments) {
            self.forget_properties(object);
        }
    }

    /// The type of a call, unless a check of the same call elsewhere in the body may narrow it.
    fn called(&self, name: &str, returned: Type) -> Option<Type> {
        (returned.atoms().len() == 1 || !self.facts.repeats_call(name)).then_some(returned)
    }

    /// What a place may hold on a path.
    pub(super) fn known(&self, env: &Env<'a>, place: Place<'a>) -> Option<Type> {
        match place {
            Place::Variable(name) => env.variables.get(name).cloned(),
            Place::Property(object, property) => match env.properties.get(&(object, property)) {
                Some(known) => known.clone(),
                None => self.declared_property(env, object, property),
            },
            Place::Item(variable, key) => env.items.get(&(variable, key)).cloned(),
        }
    }

    fn declared_property(&self, env: &Env<'a>, object: &str, property: &str) -> Option<Type> {
        let object = self.object(env, object)?;
        let receiver = self.property_receiver(&object, property)?;
        self.declared(&object, &receiver, property)
    }

    /// The type PHPStan reads a property as, by its `@var`, where the path left it as declared.
    pub(super) fn documented_property(&self, env: &Env<'a>, object: &str, property: &str) -> Option<Type> {
        if env.properties.contains_key(&(object, property)) {
            return None;
        }
        let object = self.object(env, object)?;
        let receiver = self.property_receiver(&object, property)?;
        self.documented(&object, &receiver, property)
    }

    fn object(&self, env: &Env<'a>, name: &str) -> Option<Type> {
        if name == "$this" {
            return self.this();
        }
        env.variable(name)
    }

    /// Writes a property through the variable holding its object, as PHP coerces the value to the declared type.
    pub(super) fn assign_property(&mut self, object: &'a str, property: &'a str, value: Option<Type>) {
        let holder = self.env.as_ref().and_then(|env| self.object(env, object));
        let receiver = holder
            .as_ref()
            .and_then(|holder| self.property_receiver(holder, property));
        let (Some(holder), Some(receiver)) = (holder, receiver) else {
            return self.forget_property(object, property);
        };
        let is_own = holder.is(&Atom::Static) && self.class.plain_properties.contains(property);
        let is_plain = is_own
            || self
                .signatures
                .is_some_and(|signatures| signatures.is_plain_property(&receiver.class_name, property));
        let value = if is_plain { value } else { None };
        let value = match self.declared(&holder, &receiver, property) {
            Some(declared) => value.and_then(|value| self.coerce(&value, &declared)),
            None => value,
        };
        self.write_property(object, property, value);
    }

    /// What a property of a declared type holds once written; None when any of that type.
    fn coerce(&self, value: &Type, declared: &Type) -> Option<Type> {
        let atoms = declared.atoms();
        let fit = |atom: &Atom| {
            if atoms.iter().any(|declared| self.is_instance(atom, declared)) {
                return Some(atom.clone());
            }
            let is_scalar = matches!(atom.base(), Atom::Int | Atom::Float | Atom::True | Atom::False);
            if atom.base() == Atom::Int && atoms.contains(&Atom::Float) {
                return Some(Atom::Float);
            }
            (is_scalar && atoms.contains(&Atom::String)).then_some(Atom::String)
        };
        value.atoms().iter().map(fit).collect()
    }

    fn declared(&self, object: &Type, receiver: &Receiver, property: &str) -> Option<Type> {
        let own = self.class.properties.get(property).filter(|_| object.is(&Atom::Static));
        if let Some(own) = own {
            return Some(own.clone());
        }
        let signatures = self.signatures?;
        // a case of a backed enum holds its `name` and `value`, a pure one its `name`
        if let Some(declared) = signatures.enum_declaration(&receiver.class_name) {
            return match property {
                "name" => Some(Atom::String.into()),
                "value" => Type::parse(&declared.backing),
                _ => None,
            };
        }
        let declared = signatures.read_property_type(&receiver.class_name, property)?;
        Type::parse(&declared.source)
    }

    /// The `@var` type of a property where it fits the declared type, null added when the declared type takes it,
    /// as PHPStan reads it; None without one.
    fn documented(&self, object: &Type, receiver: &Receiver, property: &str) -> Option<Type> {
        let documented = self.var_type(receiver, property)?;
        Some(match self.declared(object, receiver, property) {
            Some(declared) => fit_declared(documented, declared),
            None => documented,
        })
    }

    fn var_type(&self, receiver: &Receiver, property: &str) -> Option<Type> {
        self.signatures?
            .read_property_var_type(&receiver.class_name, property)
            .and_then(|documented| Type::parse(&documented))
    }

    /// The type PHPStan reads a static property of a named class as: its `@var` where it fits the declared type, the
    /// declared type without one.
    pub(super) fn static_property(&self, fetch: &ExprStaticPropertyFetch<'a>) -> Option<Type> {
        let class = self.class_name(&self.class_atom(fetch.class.as_ref()?)?)?;
        let Some(Node::ExprVariable(variable)) = &fetch.prop else {
            return None;
        };
        let name = identifier_name(variable.name.as_ref())?.trim_start_matches('$');
        if self.facts.narrows_static_property(name) {
            return None;
        }
        let property = format!("::{name}");
        let signatures = self.signatures?;
        let documented = signatures
            .read_property_var_type(&class, &property)
            .and_then(|documented| Type::parse(&documented));
        let declared = signatures
            .property_type(&class, name, true)
            .and_then(|declared| Type::parse(&declared.source));
        match (documented, declared) {
            (Some(documented), Some(declared)) => Some(fit_declared(documented, declared)),
            (documented, declared) => documented.or(declared),
        }
    }

    /// A property read through anything but a variable: its declared type, and the one its `@var` gives.
    pub(super) fn property(&self, object: &Type, property: &str) -> (Option<Type>, Option<Type>) {
        if self.facts.narrows_property(property) {
            return (None, None);
        }
        let Some(receiver) = self.property_receiver(object, property) else {
            return (None, None);
        };
        let declared = self.declared(object, &receiver, property);
        let documented = self.var_type(&receiver, property).map(|documented| match &declared {
            Some(declared) => fit_declared(documented, declared.clone()),
            None => documented,
        });
        // a check may narrow a union, which the pass does not follow here
        let single = |known: &Type| known.atoms().len() == 1;
        (declared.filter(single), documented.filter(single))
    }

    /// The class of an object a method call reaches. Of an intersection, the class declaring the method, the first
    /// one where several declare it alike, as PHPStan then intersects the same type.
    fn method_receiver(&self, object: &Type, method: &str) -> Option<Receiver> {
        let [Atom::Intersection(names)] = object.atoms() else {
            return self.receiver(object);
        };
        let signatures = self.signatures?;
        let declared = |name: &str| match signatures.declared_method(name, method) {
            Some(declared) => Some(declared.return_type.source.clone()),
            None => {
                let owner = signatures.builtin_method_owner(name, method)?;
                nativefunction::method_return_type(&owner, method).map(str::to_string)
            }
        };
        let declaring: Vec<_> = names.iter().filter_map(|name| Some((name, declared(name)?))).collect();
        let (first, returned) = declaring.first()?;
        declaring.iter().all(|(_, other)| other == returned).then(|| Receiver {
            class_name: first.to_string(),
            is_static: false,
        })
    }

    /// The first class of a union of classes none of the others extend, where each declares the method with the same
    /// native return type, as PHPStan then joins the same type. Not for `static`, which names each class.
    fn union_receiver(&self, object: &Type, method: &str) -> Option<Receiver> {
        let signatures = self.signatures?;
        let declared = |name: &str| match signatures.declared_method(name, method) {
            Some(declared) if declared.returns_template || declared.doc_return_templated.is_some() => None,
            Some(declared) => Some(declared.return_type.source.clone()),
            None => {
                let owner = signatures.builtin_method_owner(name, method)?;
                nativefunction::method_return_type(&owner, method).map(str::to_string)
            }
        };
        let mut returned = None;
        for atom in object.atoms() {
            let Atom::Class(name) = atom else {
                return None;
            };
            let source =
                declared(name).filter(|source| !source.is_empty() && !source.eq_ignore_ascii_case("static"))?;
            if returned.as_ref().is_some_and(|returned| *returned != source) {
                return None;
            }
            returned = Some(source);
        }
        let [Atom::Class(first), _, ..] = object.atoms() else {
            return None;
        };
        Some(Receiver {
            class_name: first.to_string(),
            is_static: false,
        })
    }

    /// The class of an object a property read reaches. Of an intersection, the one class declaring the property.
    fn property_receiver(&self, object: &Type, property: &str) -> Option<Receiver> {
        let [Atom::Intersection(names)] = object.atoms() else {
            return self.receiver(object);
        };
        let signatures = self.signatures?;
        let mut declaring = names
            .iter()
            .filter(|name| signatures.read_property_type(name, property).is_some());
        let first = declaring.next()?;
        declaring.next().is_none().then(|| Receiver {
            class_name: first.to_string(),
            is_static: false,
        })
    }

    /// The one class of an object; of a union of classes, as PHPStan normalizes it, the one all others extend.
    fn receiver(&self, object: &Type) -> Option<Receiver> {
        let atoms = object.atoms();
        let atom = match atoms {
            [atom] => atom,
            _ => atoms.iter().find(|&parent| {
                self.class_name(parent).is_some() && atoms.iter().all(|atom| self.is_instance(atom, parent))
            })?,
        };
        Some(Receiver {
            class_name: self.class_name(atom)?,
            is_static: *atom == Atom::Static,
        })
    }

    pub(super) fn class_name(&self, atom: &Atom) -> Option<String> {
        match atom {
            Atom::Class(name) => Some(name.to_string()),
            Atom::Static if !self.class.name.is_empty() => Some(self.class.name.clone()),
            _ => None,
        }
    }

    pub(super) fn constructor_arguments(&mut self, class: Option<&Atom>, arguments: Option<&[Node<'a>]>) {
        let declared = class
            .and_then(|class| self.class_name(class))
            .zip(self.signatures)
            .and_then(|(class_name, signatures)| signatures.declared_method(&class_name, "__construct"));
        // a native class takes by reference what its own constructor does
        let native = class
            .filter(|_| declared.is_none())
            .and_then(|class| self.class_name(class))
            .zip(self.signatures)
            .and_then(|(class_name, signatures)| signatures.builtin_method_owner(&class_name, "__construct"))
            .filter(|owner| nativeclass::has_known_methods(owner));
        if let Some(owner) = native {
            let constructor = nativeclass::lookup_method(&owner, "__construct");
            self.unknown_arguments(arguments, |position, named| {
                constructor.is_some_and(|constructor| {
                    let parameters = constructor.params.iter();
                    by_reference(
                        parameters.map(|param| (param.name, param.by_reference, param.variadic)),
                        position,
                        named,
                    )
                })
            });
            return;
        }
        self.method_arguments(declared, "__construct", arguments);
    }

    fn method_arguments(&mut self, declared: Option<&Method>, name: &str, arguments: Option<&[Node<'a>]>) {
        if let Some(declared) = declared {
            self.declared_arguments(declared, arguments);
            return;
        }
        let signatures = self.signatures;
        self.unknown_arguments(arguments, |position, named| {
            let position = named.is_none().then_some(position);
            signatures.is_none_or(|signatures| signatures.any_method_takes_by_reference(name, position))
                || nativeclass::any_method_takes_by_reference(name, position)
        });
    }

    /// Walks the arguments of a declared function or method. A variable passed by reference holds the native type
    /// of its parameter afterwards, as PHPStan reads it.
    fn declared_arguments(&mut self, declared: &Method, arguments: Option<&[Node<'a>]>) {
        self.arguments(arguments, |position, named| {
            method_by_reference(declared, position, named)
        });
        for (argument, parameter) in arguments.unwrap_or_default().iter().zip(&declared.params) {
            if let Node::Argument(argument) = argument
                && argument.name.is_none()
                && argument.variadic_tkn.is_none()
                && parameter.by_reference
                && !parameter.variadic
                && let Some(Node::ExprVariable(variable)) = &argument.expr
                && let Some(name) = identifier_name(variable.name.as_ref())
                && let Some(known) = Type::parse(&parameter.r#type.source)
            {
                self.write(name, Some(known));
            }
        }
    }

    /// The variable a native function moves the pointer of, with the expression it was assigned: it takes the array
    /// by reference and leaves its items as they are.
    fn pointed_value(&self, name: &str, arguments: Option<&[Node<'a>]>) -> Option<(&'a str, usize)> {
        let name = name.trim_start_matches('\\').to_ascii_lowercase();
        if !["end", "reset", "next", "prev", "current", "key"].contains(&name.as_str()) {
            return None;
        }
        let [Node::Argument(argument)] = arguments? else {
            return None;
        };
        let Some(Node::ExprVariable(variable)) = &argument.expr else {
            return None;
        };
        let variable = identifier_name(variable.name.as_ref())?;
        Some((variable, *self.env.as_ref()?.values.get(variable)?))
    }

    /// The array variable a native function sorts, fills or steps through by reference, which stays an array.
    fn kept_array(&self, name: &str, arguments: Option<&[Node<'a>]>) -> Option<&'a str> {
        let name = name.trim_start_matches('\\').to_ascii_lowercase();
        if !nativefunction::ARRAY_KEEPING_FUNCTIONS.contains(&name.as_str())
            && !["end", "reset", "next", "prev"].contains(&name.as_str())
        {
            return None;
        }
        let Some(Node::Argument(argument)) = arguments?.first() else {
            return None;
        };
        if argument.name.is_some() || argument.variadic_tkn.is_some() {
            return None;
        }
        let Some(Node::ExprVariable(variable)) = &argument.expr else {
            return None;
        };
        let variable = identifier_name(variable.name.as_ref())?;
        // an array known by its items only is not one PHPStan reads as a native array
        let known = self.read(variable).filter(|known| !known.has_items())?;
        (!known.atoms().is_empty() && known.atoms().iter().all(Atom::is_array)).then_some(variable)
    }

    /// Walks the arguments of a call that may take some by reference. PHPStan reads them as passed by value.
    pub(super) fn unknown_arguments(
        &mut self,
        arguments: Option<&[Node<'a>]>,
        takes_reference: impl Fn(usize, Option<&str>) -> bool,
    ) {
        let bounds: Vec<_> = passed(arguments)
            .filter_map(|name| Some((name, self.env.as_ref()?.bound(name)?.clone())))
            .collect();
        let held = self.env.as_ref().map(Env::held);
        self.arguments(arguments, takes_reference);
        if let Some(env) = &mut self.env {
            if let Some(held) = held {
                env.hold(held);
            }
            for (name, bound) in bounds {
                env.set_bound(name, Some(bound));
            }
        }
    }

    /// Walks the arguments. One passed by reference may come back as anything; takes_reference answers by position
    /// and by name.
    pub(super) fn arguments(
        &mut self,
        arguments: Option<&[Node<'a>]>,
        takes_reference: impl Fn(usize, Option<&str>) -> bool,
    ) {
        let arguments = arguments.unwrap_or_default();
        for argument in arguments {
            if let Node::Argument(argument) = argument {
                self.optional(argument.expr.as_ref());
            }
        }
        for (position, argument) in arguments.iter().enumerate() {
            let Node::Argument(argument) = argument else {
                continue;
            };
            let mut target = argument.expr.as_ref();
            while let Some(Node::ExprArrayDimFetch(fetch)) = target {
                target = fetch.var.as_ref();
            }
            let Some(place) = target.and_then(Place::of) else {
                continue;
            };
            let is_known = match place {
                Place::Variable(name) => self.env.as_ref().is_some_and(|env| env.variables.contains_key(name)),
                Place::Property(..) | Place::Item(..) => true,
            };
            // the lookup of the parameter costs more than the two checks
            let is_held = match place {
                Place::Variable(name) => self.env.as_ref().is_some_and(|env| env.holds(name)),
                Place::Property(..) | Place::Item(..) => false,
            };
            if !(is_known || is_held) || !takes_reference(position, identifier_name(argument.name.as_ref())) {
                continue;
            }
            match place {
                // an item passed by reference keeps an array an array
                Place::Variable(name) if is_known => {
                    let is_item = matches!(argument.expr, Some(Node::ExprArrayDimFetch(_)));
                    let kept = is_item
                        .then(|| self.read(name).map(|known| known.base()))
                        .flatten()
                        .filter(|known| known.is(&Atom::ARRAY));
                    self.write(name, kept)
                }
                // of unknown type still, but no longer what it was assigned
                Place::Variable(name) => {
                    if let Some(env) = &mut self.env {
                        env.forget_held(name);
                    }
                }
                Place::Property(object, property) => self.forget_property(object, property),
                Place::Item(..) => {}
            }
        }
    }
}

/// The first parameter of the closure `preg_replace_callback()` passes the matches to, each a string as long as no
/// flag is passed.
fn matches_parameter<'t, 'a>(call: &'t ExprFunctionCall<'a>) -> Option<&'t Node<'a>> {
    let name = text(single_name_part(call.function.as_ref())?.value);
    if !name.eq_ignore_ascii_case("preg_replace_callback") {
        return None;
    }
    let arguments = call.args.as_deref()?;
    let [_, Node::Argument(callback), _, ..] = arguments else {
        return None;
    };
    let positional = arguments.iter().all(|argument| {
        matches!(argument, Node::Argument(argument)
            if argument.name.is_none() && argument.variadic_tkn.is_none() && argument.placeholder_tkn.is_none())
    });
    let parameters = match callback.expr.as_ref()? {
        Node::ExprClosure(closure) => closure.params.as_deref(),
        Node::ExprArrowFunction(function) => function.params.as_deref(),
        _ => None,
    };
    parameters?.first().filter(|_| positional && arguments.len() <= 5)
}

/// The variable `preg_match()` fills with the matches, each a string as long as no flag is passed.
pub(super) fn preg_matches<'a>(call: &ExprFunctionCall<'a>) -> Option<&'a str> {
    let name = text(single_name_part(call.function.as_ref())?.value);
    let [_, _, Node::Argument(matches)] = call.args.as_deref()? else {
        return None;
    };
    let positional = call.args.iter().flatten().all(|argument| {
        matches!(argument, Node::Argument(argument) if argument.name.is_none() && argument.variadic_tkn.is_none())
    });
    if !positional || !name.trim_start_matches('\\').eq_ignore_ascii_case("preg_match") {
        return None;
    }
    match &matches.expr {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()),
        _ => None,
    }
}

/// The class a method is called on.
struct Receiver {
    class_name: String,
    /// Whether a returned `static` is the static of the calling class.
    is_static: bool,
}

/// Whether PHPStan is sure a call changes something.
fn has_side_effects(declared: &Method) -> bool {
    let source = declared.return_type.source.as_str();
    declared.documents_side_effects || source.eq_ignore_ascii_case("void") || source.eq_ignore_ascii_case("never")
}

/// The variables passed as they are.
fn passed<'a>(arguments: Option<&[Node<'a>]>) -> impl Iterator<Item = &'a str> {
    let variables = arguments.unwrap_or_default().iter().filter_map(|argument| {
        let Node::Argument(argument) = argument else {
            return None;
        };
        match &argument.expr {
            Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()),
            _ => None,
        }
    });
    variables.collect::<Vec<_>>().into_iter()
}

fn method_by_reference(declared: &Method, position: usize, named: Option<&str>) -> bool {
    by_reference(
        declared
            .params
            .iter()
            .map(|known| (known.name.as_str(), known.by_reference, known.variadic)),
        position,
        named,
    )
}

fn by_reference<'p>(
    mut parameters: impl Iterator<Item = (&'p str, bool, bool)>,
    position: usize,
    named: Option<&str>,
) -> bool {
    match named {
        Some(named) => parameters.any(|(name, by_reference, _)| by_reference && name.trim_start_matches('$') == named),
        None => parameters.enumerate().any(|(index, (_, by_reference, variadic))| {
            by_reference && (index == position || (variadic && index < position))
        }),
    }
}

/// The classes, and null, a method declaring no return type names in its `@return`; None for any other type.
fn documented_classes(declared: &Method) -> Option<Type> {
    let documented = declared.doc_return_type.as_str();
    // the docblock types PHPStan reads that a name resolved in a namespace hides
    let is_doc_type = |member: &str| {
        let short = member.rsplit('\\').next().unwrap_or(member).to_ascii_lowercase();
        ["list", "scalar", "numeric", "number"].contains(&short.as_str())
    };
    if !declared.return_type.source.is_empty() || declared.returns_template || documented.split('|').any(is_doc_type) {
        return None;
    }
    let parsed = Type::parse(documented)?;
    let atoms = parsed.atoms();
    (atoms.iter().all(|atom| matches!(atom, Atom::Class(_) | Atom::Null))
        && atoms.iter().any(|atom| matches!(atom, Atom::Class(_))))
    .then_some(parsed)
}

/// A `@var` type where it fits the declared one, null added when the declared type takes it; else the declared one.
fn fit_declared(documented: Type, declared: Type) -> Type {
    let documented = if declared.atoms().contains(&Atom::Null) {
        documented.union(&Atom::Null.into())
    } else {
        documented
    };
    if documented.is_subtype_of(&declared) {
        documented
    } else {
        declared
    }
}

/// An array holding items of the type only.
fn array_of(item: Atom) -> Type {
    Atom::Array(Some(Rc::new(Items {
        key: None,
        value: Some(item.into()),
        non_empty: false,
    })))
    .into()
}

impl<'a> Flow<'a, '_> {
    /// Whether PHPStan reads the walked expression as a `SimpleXMLElement`, once null and false are removed.
    pub(super) fn is_xml(&self, expr: &Node<'a>) -> bool {
        self.documented_value(expr)
            .is_some_and(|known| is_xml_type(&known.keep(|atom| !matches!(atom, Atom::Null | Atom::False))))
    }

    /// The `SimpleXMLElement` an item or a property of one is, as is an item of the array `xpath()` returns.
    pub(super) fn xml_child(&self, parent: Option<&Node<'a>>) -> Option<Type> {
        let parent = parent?;
        let is_item = || {
            let known = self.documented_value(parent)?;
            match known.keep(|atom| !matches!(atom, Atom::Null | Atom::False)).atoms() {
                [Atom::Array(Some(items))] => items.value.as_ref().map(is_xml_type),
                _ => None,
            }
        };
        (self.is_xml(parent) || is_item() == Some(true)).then(|| Atom::class("SimpleXMLElement").into())
    }

    /// What PHPStan reads `iterator_to_array()` of a `SimpleXMLElement` as: an array of them.
    fn iterated_xml(&self, name: &str, arguments: Option<&[Node<'a>]>) -> Option<Type> {
        if !name.trim_start_matches('\\').eq_ignore_ascii_case("iterator_to_array") {
            return None;
        }
        let arguments = positional_arguments(arguments?)?;
        self.is_xml(arguments.first()?.expr.as_ref()?)
            .then(|| array_of(Atom::class("SimpleXMLElement")))
    }
}

fn is_xml_type(known: &Type) -> bool {
    matches!(known.atoms(), [Atom::Class(name)] if name.eq_ignore_ascii_case("SimpleXMLElement"))
}
