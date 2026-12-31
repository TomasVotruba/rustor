//! Reads a rector.php once, for the config calls, skips and configured rules. The config is not run: string
//! literals, `__DIR__`, concatenation, `X::class`, constants, `PhpVersion::X - 1`, arrays, `new`,
//! `array_fill_keys()`, `realpath()` and variables holding them are evaluated, appends and a `foreach` over such a
//! variable included.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use php_parser::ast::{Arena, Argument, ExprMethodCall, Node};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::{resolve_names, resolved_name};
use php_parser::visitor::walk::for_each_child;
use php_parser::{Config, parse};

use rustor_base::rule::internal::callarg::string_value;
use rustor_base::rule::internal::literalvalue;
use rustor_base::rule::internal::nodeutil::{identifier_name, name_text, text};
use rustor_base::rule::internal::nodewalk::{inspect, leading_token};

use crate::rectorconfig::{WITHOUT_EFFECT, set_constant_of_file};
use crate::rectorskip::{Skips, short_name};

/// A value the config computes.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Value {
    String(String),
    /// A number, bool or null.
    Scalar(serde_json::Value),
    Array(Vec<(Option<Value>, Value)>),
    /// `Class::NAME`.
    Constant(String, String),
    /// `new Class(...)` with the arguments, named or not.
    Object(String, Vec<(Option<String>, Value)>),
    Other,
}

impl Value {
    /// The strings of an array, its other items left out.
    pub fn strings(&self) -> Vec<String> {
        let Value::Array(items) = self else {
            return Vec::new();
        };
        items
            .iter()
            .filter_map(|(_, item)| match item {
                Value::String(item) => Some(item.clone()),
                _ => None,
            })
            .collect()
    }
}

/// The id of `PhpVersion::PHP_82`: 80200.
pub(crate) fn php_version_id(class_name: &str, name: &str) -> Option<u64> {
    if short_name(class_name) != "PhpVersion" {
        return None;
    }
    let version = name.strip_prefix("PHP_")?;
    if version == "10" {
        return Some(100_000);
    }
    let (major, minor) = version.split_at_checked(1)?;
    Some(major.parse::<u64>().ok()? * 10000 + minor.parse::<u64>().ok()? * 100)
}

/// A method call on the config, arguments evaluated, `Other` when a variable may hold another value.
#[derive(Debug, PartialEq)]
pub(crate) struct Call {
    pub name: String,
    pub arguments: Vec<(Option<String>, Value)>,
}

impl Call {
    /// The argument at the position or with the name.
    pub fn argument(&self, position: usize, name: &str) -> Option<&Value> {
        self.arguments
            .iter()
            .enumerate()
            .find(|(index, (argument_name, _))| match argument_name {
                Some(argument_name) => argument_name == name,
                None => *index == position,
            })
            .map(|(_, (_, value))| value)
    }
}

/// A call that registers a rule with configuration.
#[derive(Clone, Debug)]
pub(crate) struct ConfiguredCall {
    /// The Rector class, None when it is not static.
    pub class: Option<String>,
    /// The configuration, or why it is not known.
    pub configuration: Result<Value, &'static str>,
    /// The package and the version constraint of `withComposerBasedRule()`.
    pub package: Option<(String, String)>,
    /// The PHP version id of `ruleWithConfigurationPhpVersionBound()`, the lowest the rule is registered for.
    pub php_version: Option<u64>,
    pub line: i32,
}

/// What a rector.php holds.
#[derive(Debug, Default)]
pub(crate) struct RectorPhp {
    pub file: PathBuf,
    /// The calls on the config that surely run, in run order.
    pub calls: Vec<Call>,
    pub skips: Skips,
    /// The configured rules in the order Rector registers them.
    pub configured: Vec<ConfiguredCall>,
    /// The lines loading other config files, which are not read.
    pub loading_lines: Vec<i32>,
    /// Config calls in code that may not run.
    pub warnings: Vec<String>,
    pub has_errors: bool,
}

impl RectorPhp {
    /// One line on the other config files rector.php loads, as rules may be configured there.
    pub fn loading_warning(&self) -> Option<String> {
        if self.loading_lines.is_empty() {
            return None;
        }
        let lines: Vec<String> = self.loading_lines.iter().map(i32::to_string).collect();
        Some(format!(
            "loads other config files with import() or sets on line {}, rules configured there are not read",
            lines.join(", ")
        ))
    }

    /// The classes of the last `withTypeGuardedClasses()` or `typeGuardedClasses()`, those written as plain strings.
    pub fn type_guarded_classes(&self) -> Vec<String> {
        let classes = self.calls.iter().rev().find_map(|call| match call.name.as_str() {
            "withTypeGuardedClasses" => call.argument(0, "typeGuardedClasses"),
            "typeGuardedClasses" => call.argument(0, "classes"),
            _ => None,
        });
        classes.map(Value::strings).unwrap_or_default()
    }
}

/// Reads the file, None when it is missing or cannot be read.
pub(crate) fn read(file: &Path) -> Option<RectorPhp> {
    let source = fs::read(file).ok()?;
    let root = file.parent().unwrap_or(file);
    let mut rector_php = parse_source(&source, root);
    rector_php.file = file.to_path_buf();
    Some(rector_php)
}

/// Reads a rector.php in the root directory, `has_errors` when it does not parse.
pub(crate) fn parse_source(source: &[u8], root: &Path) -> RectorPhp {
    let arena = Arena::new();
    // the PHP 8 grammar, so named arguments like withPreparedSets(deadCode: true) parse
    let config = Config {
        version: Some(Version::new(8, 4)),
    };
    let parsed = parse(&arena, source, config).ok();
    let has_errors = parsed.as_ref().is_none_or(|result| !result.errors.is_empty());
    let mut reader = Reader {
        dir: root.to_string_lossy().into_owned(),
        ..Reader::default()
    };
    if let Some(mut root_node) = parsed.and_then(|result| result.root) {
        resolve_names(&arena, &mut root_node);
        reader.visit(&root_node);
    } else {
        reader.read.has_errors = true;
    }
    reader.read.has_errors |= has_errors;
    reader.read
}

#[derive(Default)]
struct Reader {
    dir: String,
    variables: HashMap<String, Value>,
    /// Variables whose value may differ from the one in `variables`.
    uncertain: HashSet<String>,
    /// Variables holding the config.
    config_variables: HashSet<String>,
    /// Where the visited code may not run, or run an unknown number of times.
    place: Option<&'static str>,
    read: RectorPhp,
}

impl Reader {
    fn visit(&mut self, node: &Node<'_>) {
        inspect(node, &mut |node| match node {
            Node::ExprAssign(assign) => {
                let Some(expr) = &assign.expr else {
                    return true;
                };
                if self.is_config(expr) {
                    if let Some(name) = variable_name(assign.var.as_ref()) {
                        self.config_variables.insert(name.to_string());
                    }
                    self.visit(expr);
                    return false;
                }
                match assign.var.as_ref() {
                    Some(var @ Node::ExprVariable(_)) => {
                        if let Some(name) = variable_name(Some(var)) {
                            let value = self.evaluate(expr);
                            let certain = self.place.is_none() && self.is_certain(expr);
                            self.assign(name, value, certain);
                        }
                    }
                    // $items[] = ...
                    Some(Node::ExprArrayDimFetch(fetch)) if fetch.dim.is_none() => match &fetch.var {
                        Some(var) => self.append(var, &[expr]),
                        None => self.distrust(node),
                    },
                    Some(var) => self.distrust(var),
                    None => {}
                }
                true
            }
            Node::ExprAssignReference(_)
            | Node::ExprAssignBitwiseAnd(_)
            | Node::ExprAssignBitwiseOr(_)
            | Node::ExprAssignBitwiseXor(_)
            | Node::ExprAssignCoalesce(_)
            | Node::ExprAssignConcat(_)
            | Node::ExprAssignDiv(_)
            | Node::ExprAssignMinus(_)
            | Node::ExprAssignMod(_)
            | Node::ExprAssignMul(_)
            | Node::ExprAssignPlus(_)
            | Node::ExprAssignPow(_)
            | Node::ExprAssignShiftLeft(_)
            | Node::ExprAssignShiftRight(_)
            | Node::StmtUnset(_) => {
                self.distrust(node);
                true
            }
            Node::ExprFunctionCall(call) if call.function.as_ref().is_some_and(is_array_push) => {
                let arguments: Option<Vec<&Node<'_>>> = call
                    .args
                    .iter()
                    .flatten()
                    .map(|argument| match argument {
                        Node::Argument(argument) if argument.variadic_tkn.is_none() && argument.name.is_none() => {
                            argument.expr.as_ref()
                        }
                        _ => None,
                    })
                    .collect();
                match arguments.as_deref() {
                    Some([array, values @ ..]) => self.append(array, values),
                    _ => self.distrust(node),
                }
                true
            }
            Node::ExprFunctionCall(call) if call.function.as_ref().is_some_and(changes_array) => {
                self.distrust(node);
                true
            }
            Node::StmtIf(_) => {
                self.visit_conditional(node, "if");
                false
            }
            Node::StmtSwitch(_) | Node::StmtWhile(_) | Node::StmtDo(_) | Node::StmtFor(_) => {
                self.visit_conditional(node, "a loop or switch");
                false
            }
            Node::StmtCatch(_) => {
                self.visit_conditional(node, "catch");
                false
            }
            Node::ExprTernary(_) | Node::ExprMatch(_) => {
                self.visit_conditional(node, "a condition");
                false
            }
            Node::StmtForeach(foreach) => {
                let items = match foreach.expr.as_ref().map(|expr| self.evaluate(expr)) {
                    Some(Value::Array(items)) => Some(items),
                    _ => None,
                };
                let outer = self.place;
                let certain = outer.is_none()
                    && items.is_some()
                    && foreach.ampersand_tkn.is_none()
                    && foreach.expr.as_ref().is_some_and(|expr| self.is_certain(expr));
                if !certain {
                    self.place = Some(outer.unwrap_or("foreach"));
                }
                match (items, &foreach.stmt) {
                    (Some(items), body) => {
                        for (index, (key, item)) in items.into_iter().enumerate() {
                            match variable_name(foreach.var.as_ref()) {
                                Some(name) => self.assign(name, item, certain),
                                None => foreach.var.iter().for_each(|var| self.distrust(var)),
                            }
                            if let Some(name) = variable_name(foreach.key.as_ref()) {
                                let key = key.unwrap_or_else(|| Value::Scalar(index.into()));
                                self.assign(name, key, certain);
                            }
                            if let Some(body) = body {
                                self.visit(body);
                            }
                        }
                    }
                    (None, Some(body)) => self.skip_unknown_loop(body),
                    (None, None) => {}
                }
                self.place = outer;
                false
            }
            Node::Parameter(parameter) => {
                if let (Some(class_name), Some(name)) = (
                    parameter.r#type.as_ref().and_then(resolved_name),
                    variable_name(parameter.var.as_ref()),
                ) && class_name == r"Rector\Config\RectorConfig"
                {
                    self.config_variables.insert(name.to_string());
                }
                true
            }
            Node::ExprMethodCall(call) => {
                // the calls before this one in the chain run first
                if let Some(var) = &call.var {
                    self.visit(var);
                }
                self.add_configured(call);
                self.add_skips(call);
                if self.is_config(node) {
                    self.add_call(call);
                }
                for argument in call.args.iter().flatten() {
                    self.visit(argument);
                }
                false
            }
            _ => true,
        });
    }

    /// Visits code that may not run, or run an unknown number of times.
    fn visit_conditional(&mut self, node: &Node<'_>, place: &'static str) {
        let outer = self.place;
        self.place = Some(outer.unwrap_or(place));
        for_each_child(node, &mut |child| self.visit(child));
        self.place = outer;
    }

    /// The body of a foreach over unknown items: the variables it sets are not known, nor the calls it makes.
    fn skip_unknown_loop(&mut self, body: &Node<'_>) {
        self.distrust(body);
        inspect(body, &mut |node| {
            if let Node::ExprMethodCall(call) = node {
                self.add_configured(call);
                if self.is_config(node) {
                    self.warn_unread(call, "is not read");
                }
            }
            true
        });
    }

    fn assign(&mut self, name: &str, value: Value, certain: bool) {
        self.variables.insert(name.to_string(), value);
        if certain {
            self.uncertain.remove(name);
        } else {
            self.uncertain.insert(name.to_string());
        }
    }

    /// Appends the values to the array in the variable, as `$items[] = ...` and `array_push()` do.
    fn append(&mut self, variable: &Node<'_>, values: &[&Node<'_>]) {
        let Some(name) = variable_name(Some(variable)) else {
            return self.distrust(variable);
        };
        let certain =
            self.place.is_none() && self.is_certain(variable) && values.iter().all(|value| self.is_certain(value));
        let evaluated: Vec<Value> = values.iter().map(|value| self.evaluate(value)).collect();
        match self.variables.get_mut(name) {
            // a number key is not known to rustor, so neither is the next one
            Some(Value::Array(items)) if !items.iter().any(|(key, _)| matches!(key, Some(Value::Scalar(_)))) => {
                items.extend(evaluated.into_iter().map(|value| (None, value)));
                if !certain {
                    self.uncertain.insert(name.to_string());
                }
            }
            _ => self.distrust(variable),
        }
    }

    /// Marks every variable the code names as uncertain.
    fn distrust(&mut self, node: &Node<'_>) {
        inspect(node, &mut |node| {
            if let Some(name) = variable_name(Some(node)) {
                self.uncertain.insert(name.to_string());
            }
            true
        });
    }

    fn is_certain(&self, expr: &Node<'_>) -> bool {
        let mut certain = true;
        inspect(expr, &mut |node| {
            certain &= !variable_name(Some(node)).is_some_and(|name| self.uncertain.contains(name));
            certain
        });
        certain
    }

    /// Whether the expression is the config: `RectorConfig::configure()`, a variable holding it or a call on it.
    fn is_config(&self, expr: &Node<'_>) -> bool {
        match expr {
            Node::ExprMethodCall(call) => call.var.as_ref().is_some_and(|var| self.is_config(var)),
            Node::ExprVariable(_) => variable_name(Some(expr)).is_some_and(|name| self.config_variables.contains(name)),
            Node::ExprStaticCall(call) => {
                call.class.as_ref().and_then(resolved_name) == Some(r"Rector\Config\RectorConfig")
                    && identifier_name(call.call.as_ref()) == Some("configure")
            }
            _ => false,
        }
    }

    /// Takes a call on the config, or warns about it when it may not run.
    fn add_call(&mut self, call: &ExprMethodCall<'_>) {
        let name = identifier_name(call.method.as_ref()).unwrap_or("?");
        if self.place.is_some() {
            if is_skip(name) {
                self.warn_unread(call, "is read as if it always runs");
            } else {
                self.warn_unread(call, "is not read");
            }
            return;
        }
        let arguments = call
            .args
            .iter()
            .flatten()
            .filter_map(|argument| match argument {
                Node::Argument(argument) => {
                    let value = match &argument.expr {
                        Some(expr) if argument.variadic_tkn.is_none() && self.is_certain(expr) => self.evaluate(expr),
                        _ => Value::Other,
                    };
                    Some((identifier_name(argument.name.as_ref()).map(str::to_string), value))
                }
                _ => None,
            })
            .collect();
        self.read.calls.push(Call {
            name: name.to_string(),
            arguments,
        });
    }

    /// Warns about a config call in code that may not run. Configured rules give their own warning.
    fn warn_unread(&mut self, call: &ExprMethodCall<'_>, what: &str) {
        let name = identifier_name(call.method.as_ref()).unwrap_or("?");
        if WITHOUT_EFFECT.contains(&name) || configured_kind(name).is_some() {
            return;
        }
        let warning = format!("{name}() inside {} {what}", self.place.unwrap_or("foreach"));
        if !self.read.warnings.contains(&warning) {
            self.read.warnings.push(warning);
        }
    }

    /// Takes the skips of `withSkip()`, `skip()` and `withSkipPath()`, also in code that may not run.
    fn add_skips(&mut self, call: &ExprMethodCall<'_>) {
        let argument = |position: usize, name: &str| {
            let expr = argument_of(call, position, name)?.expr.as_ref()?;
            Some(self.evaluate(expr))
        };
        let strings = |value: Option<Value>| value.map(|value| value.strings()).unwrap_or_default();
        match identifier_name(call.method.as_ref()) {
            Some("withSkip") => {
                let (skip, imports, attributes) =
                    (argument(0, "skip"), argument(1, "imports"), argument(2, "attributes"));
                if let Some(Value::Array(items)) = skip {
                    self.read.skips.add(items);
                }
                self.read.skips.imports.extend(strings(imports));
                self.read.skips.attributes.extend(
                    strings(attributes)
                        .iter()
                        .map(|attribute| attribute.trim_start_matches('\\').to_string()),
                );
            }
            Some("skip") => {
                if let Some(Value::Array(items)) = argument(0, "skip") {
                    self.read.skips.add(items);
                }
            }
            Some("withSkipPath") => {
                if let Some(Value::String(path)) = argument(0, "skipPath") {
                    self.read.skips.paths.push(path);
                }
            }
            _ => {}
        }
    }

    /// Takes the rule class and configuration of a call that registers a configured rule.
    fn add_configured(&mut self, call: &ExprMethodCall<'_>) {
        let method = identifier_name(call.method.as_ref()).unwrap_or_default();
        let Some(version_bound) = configured_kind(method) else {
            if matches!(method, "import" | "sets" | "withSets")
                && self.loads_other_files(call)
                && !self.read.loading_lines.contains(&line(call))
            {
                self.read.loading_lines.push(line(call));
            }
            return;
        };
        let argument = |position: usize, name: &str| {
            let argument = argument_of(call, position, name)?;
            let expr = argument.expr.as_ref().filter(|_| argument.variadic_tkn.is_none())?;
            self.is_certain(expr).then(|| self.evaluate(expr))
        };
        let class = match argument(0, "rectorClass") {
            Some(Value::String(class)) => Some(class.trim_start_matches('\\').to_string()),
            _ => None,
        };
        let package = match (argument(2, "packageName"), argument(3, "versionConstraint")) {
            (Some(Value::String(package)), Some(Value::String(constraint))) if is_composer_bound(method) => {
                Some((package, constraint))
            }
            _ => None,
        };
        let php_version = match argument(2, "phpVersion") {
            Some(Value::Constant(class, name)) if method == "ruleWithConfigurationPhpVersionBound" => {
                php_version_id(&class, &name)
            }
            _ => None,
        };
        let configuration = if version_bound && package.is_none() && php_version.is_none() {
            Err("it is bound to a PHP or package version")
        } else if self.place.is_some() {
            Err("it is registered in a condition or a loop of unknown length")
        } else {
            argument(1, "configuration").ok_or("it uses a variable of unknown value")
        };
        self.read.configured.push(ConfiguredCall {
            class,
            configuration,
            package,
            php_version,
            line: line(call),
        });
    }

    /// Whether the call loads a file other than the constants of Rector's own set lists.
    fn loads_other_files(&self, call: &ExprMethodCall<'_>) -> bool {
        let is_rector_set = |value: &Value| match value {
            Value::Constant(class, _) => class.starts_with("Rector\\"),
            Value::String(path) => set_constant_of_file(path).is_some(),
            _ => false,
        };
        call.args.iter().flatten().any(|argument| {
            let Node::Argument(argument) = argument else {
                return true;
            };
            let Some(expr) = argument.expr.as_ref().filter(|expr| self.is_certain(expr)) else {
                return true;
            };
            match self.evaluate(expr) {
                Value::Array(sets) => !sets.iter().all(|(_, set)| is_rector_set(set)),
                file => !is_rector_set(&file),
            }
        })
    }

    fn evaluate(&self, expr: &Node<'_>) -> Value {
        match expr {
            Node::ScalarString(_) => string_value(expr)
                .map(|value| Value::String(String::from_utf8_lossy(&value).into_owned()))
                .unwrap_or(Value::Other),
            Node::ScalarMagicConstant(constant) if text(constant.value).eq_ignore_ascii_case("__DIR__") => {
                Value::String(self.dir.clone())
            }
            Node::ExprBinaryConcat(concat) => {
                match (
                    concat.left.as_ref().map(|left| self.evaluate(left)),
                    concat.right.as_ref().map(|right| self.evaluate(right)),
                ) {
                    (Some(Value::String(left)), Some(Value::String(right))) => Value::String(left + &right),
                    _ => Value::Other,
                }
            }
            Node::ExprBinaryMinus(minus) => {
                match (
                    minus.left.as_ref().map(|left| self.evaluate(left)),
                    minus.right.as_ref().map(|right| self.evaluate(right)),
                ) {
                    (Some(Value::Constant(class_name, name)), Some(Value::Scalar(number))) => {
                        php_version_id(&class_name, &name)
                            .zip(number.as_u64())
                            .and_then(|(id, number)| id.checked_sub(number))
                            .map_or(Value::Other, |id| Value::Scalar(id.into()))
                    }
                    _ => Value::Other,
                }
            }
            Node::ExprClassConstFetch(fetch)
                if identifier_name(fetch.r#const.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("class")) =>
            {
                fetch
                    .class
                    .as_ref()
                    .and_then(resolved_name)
                    .map(|name| Value::String(name.to_string()))
                    .unwrap_or(Value::Other)
            }
            Node::ExprClassConstFetch(fetch) => {
                match (
                    fetch.class.as_ref().and_then(resolved_name),
                    identifier_name(fetch.r#const.as_ref()),
                ) {
                    (Some(class), Some(name)) => Value::Constant(class.to_string(), name.to_string()),
                    _ => Value::Other,
                }
            }
            Node::ScalarLnumber(_) | Node::ScalarDnumber(_) | Node::ExprUnaryMinus(_) | Node::ExprConstFetch(_) => {
                literalvalue::from_expr(expr)
                    .and_then(|value| serde_json::from_slice(&value.code).ok())
                    .map_or(Value::Other, Value::Scalar)
            }
            Node::ExprNew(new) => {
                let Some(class) = new.class.as_ref().and_then(resolved_name) else {
                    return Value::Other;
                };
                let arguments = new.args.iter().flatten().map(|argument| match argument {
                    Node::Argument(argument) if argument.variadic_tkn.is_none() => (
                        identifier_name(argument.name.as_ref()).map(str::to_string),
                        argument.expr.as_ref().map_or(Value::Other, |expr| self.evaluate(expr)),
                    ),
                    _ => (None, Value::Other),
                });
                Value::Object(class.to_string(), arguments.collect())
            }
            Node::ExprArray(array) => {
                let mut items = Vec::new();
                for item in array.items.iter().flatten() {
                    let Node::ExprArrayItem(item) = item else {
                        continue;
                    };
                    let Some(value) = item.val.as_ref().map(|value| self.evaluate(value)) else {
                        continue;
                    };
                    if item.ellipsis_tkn.is_some() {
                        match value {
                            // a number key is renumbered, as in PHP
                            Value::Array(spread) => items.extend(
                                spread
                                    .into_iter()
                                    .map(|(key, value)| (key.filter(|key| !matches!(key, Value::Scalar(_))), value)),
                            ),
                            _ => items.push((None, Value::Other)),
                        }
                        continue;
                    }
                    items.push((item.key.as_ref().map(|key| self.evaluate(key)), value));
                }
                Value::Array(items)
            }
            Node::ExprFunctionCall(call)
                if call
                    .function
                    .as_ref()
                    .is_some_and(|function| name_text(function).eq_ignore_ascii_case("array_fill_keys")) =>
            {
                let mut arguments = call.args.iter().flatten().filter_map(|argument| match argument {
                    Node::Argument(argument) => argument.expr.as_ref().map(|expr| self.evaluate(expr)),
                    _ => None,
                });
                match (arguments.next(), arguments.next()) {
                    (Some(Value::Array(keys)), Some(value)) => {
                        Value::Array(keys.into_iter().map(|(_, key)| (Some(key), value.clone())).collect())
                    }
                    _ => Value::Other,
                }
            }
            Node::ExprFunctionCall(call)
                if call
                    .function
                    .as_ref()
                    .is_some_and(|function| name_text(function).eq_ignore_ascii_case("realpath")) =>
            {
                let path = match call.args.as_deref() {
                    Some([Node::Argument(argument)]) => argument.expr.as_ref().map(|expr| self.evaluate(expr)),
                    _ => None,
                };
                match path {
                    Some(Value::String(path)) => fs::canonicalize(path)
                        .map_or(Value::Other, |real| Value::String(real.to_string_lossy().into_owned())),
                    _ => Value::Other,
                }
            }
            Node::ExprVariable(_) => variable_name(Some(expr))
                .and_then(|name| self.variables.get(name).cloned())
                .unwrap_or(Value::Other),
            _ => Value::Other,
        }
    }
}

/// Whether a configured rule call is bound to a version, None when the method registers no configured rule.
fn configured_kind(method: &str) -> Option<bool> {
    match method {
        "withConfiguredRule" | "ruleWithConfiguration" => Some(false),
        "withComposerBasedRule"
        | "ruleWithConfigurationComposerVersionBound"
        | "ruleWithConfigurationPhpVersionBound" => Some(true),
        _ => None,
    }
}

fn is_composer_bound(method: &str) -> bool {
    matches!(
        method,
        "withComposerBasedRule" | "ruleWithConfigurationComposerVersionBound"
    )
}

/// The argument of the call with the name, else the unnamed one at the position.
fn argument_of<'n, 'a>(call: &'n ExprMethodCall<'a>, position: usize, name: &str) -> Option<&'n Argument<'a>> {
    let arguments = call.args.as_deref().unwrap_or_default();
    let named = arguments.iter().find_map(|argument| match argument {
        Node::Argument(argument) if identifier_name(argument.name.as_ref()) == Some(name) => Some(&**argument),
        _ => None,
    });
    named.or_else(|| match arguments.get(position) {
        Some(Node::Argument(argument)) if argument.name.is_none() => Some(&**argument),
        _ => None,
    })
}

fn is_skip(method: &str) -> bool {
    matches!(method, "withSkip" | "skip" | "withSkipPath")
}

fn line(call: &ExprMethodCall<'_>) -> i32 {
    call.method
        .as_ref()
        .and_then(leading_token)
        .and_then(|token| token.position.as_ref())
        .map_or(0, |position| position.start_line)
}

fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    match node {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()),
        _ => None,
    }
}

fn is_array_push(function: &Node<'_>) -> bool {
    name_text(function).eq_ignore_ascii_case("array_push")
}

/// Whether the function changes the array passed to it.
fn changes_array(function: &Node<'_>) -> bool {
    matches!(
        name_text(function).to_ascii_lowercase().as_str(),
        "array_unshift" | "array_pop" | "array_shift" | "array_splice" | "array_walk"
    )
}
